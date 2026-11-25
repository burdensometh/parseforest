use super::{Forest, Node, NodeId, NodeKind, PackedFamily};
use crate::grammar::Rule;
use crate::lexicon::{Span, Token};
use std::collections::BTreeMap;

pub struct ForestBuilder {
    forest: Forest,
    branch_index: BTreeMap<(NodeKind, usize, usize), NodeId>,
    leaf_index: BTreeMap<(usize, usize, String), NodeId>,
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
        }
    }

    pub fn leaf(&mut self, token: &Token) -> NodeId {
        let key = (token.span.start, token.span.end, token.signature());
        if let Some(id) = self.leaf_index.get(&key) {
            return *id;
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
        let key = (kind.clone(), span.start, span.end);
        let family = PackedFamily::new(
            rule.key,
            children,
            split,
            rule.precedence,
            recovery_cost,
            rule.name.clone(),
        );
        if let Some(existing_id) = self.branch_index.get(&key).copied() {
            let node = self
                .forest
                .nodes
                .get_mut(&existing_id)
                .expect("branch index points to a node");
            if !node.families.iter().any(|item| item.id == family.id) {
                node.families.push(family);
                node.families.sort_by_key(|item| item.id);
                node.recovered |= recovery_cost > 0;
            }
            return self.branch_index[&key];
        }
        let node = Node::branch(kind, span, vec![family], recovery_cost > 0);
        let id = node.id;
        self.forest.nodes.insert(id, node);
        self.branch_index.insert(key, id);
        id
    }

    pub fn add_root(&mut self, id: NodeId, partial: bool) {
        let roots = if partial {
            &mut self.forest.partial_roots
        } else {
            &mut self.forest.roots
        };
        if !roots.contains(&id) {
            roots.push(id);
        }
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.forest.nodes.get(&id)
    }

    pub fn finish(mut self) -> Forest {
        self.forest.roots.sort_unstable();
        self.forest.partial_roots.sort_unstable();
        self.forest.prune_unreachable();
        self.forest
    }
}
