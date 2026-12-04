//! Content-addressed rebinding.
//!
//! A node id is the hash of its normalized intrinsic content *and* the
//! canonical identities of every family in its normalized family set. When a
//! write appends an equivalent split to a node whose `(kind, span)` slot is
//! already occupied, the node's content identity changes: it must be stored
//! under the new id, the old id must stop resolving, and every reference to
//! the old id has to move with the rebinding:
//!
//! * child slots inside every packed family (parent references),
//! * [`Forest::roots`] and [`Forest::partial_roots`],
//! * [`crate::Diagnostic::related_root`] associations,
//! * [`crate::incremental::ReuseLedger`] id columns.
//!
//! [`IdRemap`] is the single translation table produced by a canonicalization
//! pass; the diagnostic and ledger helpers in their own modules apply it.

use super::node::{compute_node_id, normalize_families};
use super::{Forest, Node, NodeId, NodeKind, PackedFamily};
use crate::lexicon::Span;
use std::collections::{BTreeMap, BTreeSet};

/// Maps ids that a forest used to carry to the canonical ids they were
/// rebound to. Resolution follows chains, so a value handed out by an early
/// write still resolves after several later family appends.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IdRemap {
    map: BTreeMap<NodeId, NodeId>,
}

impl IdRemap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Resolve a historical id to the id currently live in the canonical
    /// forest. An id with no alias entry is already canonical and is returned
    /// unchanged.
    pub fn resolve(&self, id: NodeId) -> NodeId {
        let mut current = id;
        // Chains are bounded by the number of recorded aliases; the guard is
        // only defensive against a malformed table.
        for _ in 0..self.map.len().saturating_add(1) {
            match self.map.get(&current) {
                Some(&next) if next != current => current = next,
                _ => return current,
            }
        }
        current
    }

    /// Record `old -> new`, collapsing any aliases that already pointed at
    /// `old` so every historical id reaches the newest identity in one hop.
    pub fn insert_alias(&mut self, old: NodeId, new: NodeId) {
        if old == new {
            return;
        }
        for target in self.map.values_mut() {
            if *target == old {
                *target = new;
            }
        }
        self.map.insert(old, new);
    }

    /// Absorb a remap produced by one canonicalization pass whose source ids
    /// are the keys of the forest before that pass.
    pub fn absorb_pass(&mut self, pass: &IdRemap) {
        for (old, new) in pass.iter() {
            self.insert_alias(old, new);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (NodeId, NodeId)> + '_ {
        self.map.iter().map(|(old, new)| (*old, *new))
    }

    /// Rewrite a list of ids in place (root lists, ledger columns, ...).
    pub fn remap_slice(&self, ids: &mut [NodeId]) {
        for id in ids.iter_mut() {
            *id = self.resolve(*id);
        }
    }
}

impl IntoIterator for IdRemap {
    type Item = (NodeId, NodeId);
    type IntoIter = std::collections::btree_map::IntoIter<NodeId, NodeId>;

    fn into_iter(self) -> Self::IntoIter {
        self.map.into_iter()
    }
}

struct CanonicalNode {
    id: NodeId,
    kind: NodeKind,
    span: Span,
    token_text: Option<String>,
    recovered: bool,
    families: Vec<PackedFamily>,
}

impl Forest {
    /// Recompute every node and family identity from normalized canonical
    /// content, rebind the node map and root lists, and return the remap from
    /// pre-pass ids to post-pass canonical ids.
    ///
    /// After this call every `Node::id` equals its map key, every family id
    /// commits to its canonical children, every child slot and root points at
    /// a live node, and the old ids are absent from `nodes`. The engine and
    /// builder only construct acyclic forests; a cyclic graph (which
    /// [`Forest::validate`] reports as a violation) terminates recursion at
    /// back edges instead of looping.
    pub fn recanonicalize(&mut self) -> IdRemap {
        let mut canonical: BTreeMap<NodeId, CanonicalNode> = BTreeMap::new();
        let mut visiting: BTreeSet<NodeId> = BTreeSet::new();
        let old_keys: Vec<NodeId> = self.nodes.keys().copied().collect();
        for key in old_keys {
            build_canonical(&self.nodes, key, &mut canonical, &mut visiting);
        }

        let mut remap = IdRemap::new();
        let mut new_nodes: BTreeMap<NodeId, Node> = BTreeMap::new();
        for (old, node) in canonical {
            if old != node.id {
                remap.insert_alias(old, node.id);
            }
            let rebound = Node {
                id: node.id,
                kind: node.kind,
                span: node.span,
                token_text: node.token_text,
                families: node.families,
                recovered: node.recovered,
            };
            // Content addresses are unique by construction; a collision means
            // two old nodes normalized to identical content and therefore
            // share the canonical entry.
            new_nodes.insert(node.id, rebound);
        }
        self.nodes = new_nodes;

        remap.remap_slice(&mut self.roots);
        remap.remap_slice(&mut self.partial_roots);
        dedup_preserve(&mut self.roots);
        dedup_preserve(&mut self.partial_roots);

        // Best-effort reference fixup for graphs that contained cyclic back
        // edges pinned to their pre-pass ids. Valid (acyclic) forests already
        // carry canonical child ids from the recursion above and are unaffected.
        let mut stale = false;
        for node in self.nodes.values_mut() {
            for family in &mut node.families {
                for child in &mut family.children {
                    let resolved = remap.resolve(*child);
                    if resolved != *child {
                        *child = resolved;
                        stale = true;
                    }
                }
            }
        }
        if stale {
            // Rebuild family/node ids once more so the stored hashes agree
            // with the rewritten slots, then re-key the map.
            let mut rekeyed: BTreeMap<NodeId, Node> = BTreeMap::new();
            let mut extra = IdRemap::new();
            for (old_key, node) in std::mem::take(&mut self.nodes) {
                let mut families = node.families;
                normalize_families(&mut families);
                let family_ids: Vec<NodeId> = families.iter().map(|f| f.id).collect();
                let new_id = compute_node_id(
                    &node.kind,
                    node.span,
                    node.token_text.as_deref(),
                    &family_ids,
                );
                if old_key != new_id {
                    extra.insert_alias(old_key, new_id);
                }
                rekeyed.insert(
                    new_id,
                    Node {
                        id: new_id,
                        families,
                        ..node
                    },
                );
            }
            self.nodes = rekeyed;
            remap.absorb_pass(&extra);
            remap.remap_slice(&mut self.roots);
            remap.remap_slice(&mut self.partial_roots);
            dedup_preserve(&mut self.roots);
            dedup_preserve(&mut self.partial_roots);
        }
        remap
    }

    /// Rebind every node to the identity of its normalized complete content.
    /// Semantic alias of [`Forest::recanonicalize`] for callers that think in
    /// terms of identity rebinding.
    pub fn rebind(&mut self) -> IdRemap {
        self.recanonicalize()
    }
}

fn build_canonical(
    nodes: &BTreeMap<NodeId, Node>,
    old: NodeId,
    canonical: &mut BTreeMap<NodeId, CanonicalNode>,
    visiting: &mut BTreeSet<NodeId>,
) -> Option<NodeId> {
    if let Some(existing) = canonical.get(&old) {
        return Some(existing.id);
    }
    let node = nodes.get(&old)?;
    if !visiting.insert(old) {
        // Cyclic back edge: keep the storage id as the edge handle; the outer
        // key sweep still canonicalizes every node.
        return Some(old);
    }

    let mut families = Vec::with_capacity(node.families.len());
    for family in &node.families {
        let mut children = Vec::with_capacity(family.children.len());
        for child in &family.children {
            match build_canonical(nodes, *child, canonical, visiting) {
                Some(canonical_child) => children.push(canonical_child),
                None => children.push(*child),
            }
        }
        // Re-derive the family content id from canonical children so a rebind
        // of a descendant is committed by every parent family.
        families.push(PackedFamily::new(
            family.rule,
            children,
            family.split,
            family.precedence,
            family.recovery_cost,
            family.label.clone(),
        ));
    }
    normalize_families(&mut families);
    let family_ids: Vec<NodeId> = families.iter().map(|family| family.id).collect();
    let id = compute_node_id(
        &node.kind,
        node.span,
        node.token_text.as_deref(),
        &family_ids,
    );

    visiting.remove(&old);
    canonical.insert(
        old,
        CanonicalNode {
            id,
            kind: node.kind.clone(),
            span: node.span,
            token_text: node.token_text.clone(),
            recovered: node.recovered,
            families,
        },
    );
    Some(id)
}

fn dedup_preserve(ids: &mut Vec<NodeId>) {
    let mut seen = BTreeSet::new();
    ids.retain(|id| seen.insert(*id));
}
