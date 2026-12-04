use super::node::normalize_families;
use super::{Forest, IdRemap, Node, NodeId, NodeKind, PackedFamily};
use crate::grammar::Rule;
use crate::lexicon::{Span, Token};
use std::collections::BTreeMap;

type BranchKey = (NodeKind, usize, usize);
type LeafKey = (usize, usize, String);

/// Builds a [`Forest`] through the only supported write path.
///
/// Every branch write goes through canonical identity normalization. When a
/// write appends a family to a `(kind, span)` slot that already exists, the
/// node is rebound to the id covering its complete normalized family set;
/// [`Forest::recanonicalize`] rewrites parent child slots, roots and the node
/// map, and this builder keeps a cumulative [`IdRemap`] so ids handed out by
/// earlier calls (and ids held by parser memo tables) keep resolving to the
/// live node via [`ForestBuilder::resolve`] / [`ForestBuilder::node`].
pub struct ForestBuilder {
    forest: Forest,
    branch_index: BTreeMap<BranchKey, NodeId>,
    leaf_index: BTreeMap<LeafKey, NodeId>,
    remap: IdRemap,
}

impl ForestBuilder {
    pub fn new(revision: u64, source_len: usize, grammar_identity: u64) -> Self {
        Self {
            forest: Forest {
                revision,
                source_len,
                grammar_identity,
                nodes: BTreeMap::new(),
                roots: Vec::new(),
                partial_roots: Vec::new(),
            },
            branch_index: BTreeMap::new(),
            leaf_index: BTreeMap::new(),
            remap: IdRemap::new(),
        }
    }

    /// Resolve an id returned by an earlier write to the id of the node that
    /// is live in the current forest.
    pub fn resolve(&self, id: NodeId) -> NodeId {
        self.remap.resolve(id)
    }

    /// The cumulative rebind table for everything built so far. Exposed so
    /// callers can move external associations (diagnostics, reuse ledgers)
    /// through the same rebinding.
    pub fn remap(&self) -> &IdRemap {
        &self.remap
    }

    pub fn leaf(&mut self, token: &Token) -> NodeId {
        let key = (token.span.start, token.span.end, token.signature());
        if let Some(id) = self.leaf_index.get(&key).copied() {
            return self.remap.resolve(id);
        }
        let node = Node::leaf(token.kind, token.span, token.text.clone());
        let id = node.id;
        self.forest.nodes.insert(id, node);
        self.leaf_index.insert(key, id);
        id
    }

    pub fn branch(
        &mut self,
        kind: NodeKind,
        span: Span,
        rule: &Rule,
        children: Vec<NodeId>,
        split: Option<usize>,
        recovery_cost: u16,
    ) -> NodeId {
        // Every incoming handle is translated through the rebind table so a
        // caller holding a superseded id still links to the live child.
        let children = children
            .into_iter()
            .map(|id| self.remap.resolve(id))
            .collect();
        let family = PackedFamily::new(
            rule.key,
            children,
            split,
            rule.precedence,
            recovery_cost,
            rule.name.clone(),
        );
        let key = (kind.clone(), span.start, span.end);

        if let Some(indexed) = self.branch_index.get(&key).copied() {
            let current_key = self.remap.resolve(indexed);
            let added = {
                let node = self
                    .forest
                    .nodes
                    .get_mut(&current_key)
                    .expect("branch index points to a node");
                let encoding = family.content_encoding();
                let is_new = !node
                    .families
                    .iter()
                    .any(|item| item.content_encoding() == encoding);
                if is_new {
                    node.families.push(family);
                    normalize_families(&mut node.families);
                    node.recovered |= recovery_cost > 0;
                }
                is_new
            };
            if !added {
                return current_key;
            }
            return self.commit_canonical(current_key);
        }

        let node = Node::branch(kind, span, vec![family], recovery_cost > 0);
        let id = node.id;
        self.forest.nodes.insert(id, node);
        self.branch_index.insert(key, id);
        self.commit_canonical(id)
    }

    pub fn add_root(&mut self, id: NodeId, partial: bool) {
        let id = self.remap.resolve(id);
        let roots = if partial {
            &mut self.forest.partial_roots
        } else {
            &mut self.forest.roots
        };
        if !roots.contains(&id) {
            roots.push(id);
        }
    }

    /// Look up a node by its current id. Superseded ids are not translated
    /// here: use [`ForestBuilder::resolve`] (or the cumulative
    /// [`IdRemap`]) to move a historical handle to the live identity, and
    /// [`Forest::recanonicalize`] to rebind a finished forest.
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.forest.nodes.get(&id)
    }

    /// Canonicalize the whole forest after a mutating write, absorb the pass
    /// remap into the cumulative table and refresh every index handle
    /// (rebinding can cascade to ancestor slots/indexed nodes).
    fn commit_canonical(&mut self, touched: NodeId) -> NodeId {
        let pass = self.forest.recanonicalize();
        self.remap.absorb_pass(&pass);
        for id in self.branch_index.values_mut() {
            *id = self.remap.resolve(*id);
        }
        for id in self.leaf_index.values_mut() {
            *id = self.remap.resolve(*id);
        }
        self.remap.resolve(touched)
    }

    fn finalize_roots(&mut self) {
        self.forest.roots.sort_unstable();
        self.forest.partial_roots.sort_unstable();
    }

    pub fn finish(mut self) -> Forest {
        self.finalize_roots();
        self.forest.prune_unreachable();
        self.forest
    }

    /// Finish and return the cumulative id remap so external id-bearing
    /// structures can be rebound to the final identities.
    pub fn finish_with_remap(mut self) -> (Forest, IdRemap) {
        self.finalize_roots();
        self.forest.prune_unreachable();
        (self.forest, self.remap)
    }
}
