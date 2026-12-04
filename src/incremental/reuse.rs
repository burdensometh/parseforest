use super::SpanMap;
use crate::forest::{Forest, IdRemap, Node, NodeId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReuseRecord {
    pub old: NodeId,
    pub new: NodeId,
    pub exact_identity: bool,
    pub shifted: bool,
    pub structural_key: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReuseLedger {
    pub records: Vec<ReuseRecord>,
    pub invalidated: Vec<NodeId>,
    pub created: Vec<NodeId>,
}

impl ReuseLedger {
    pub fn reused_count(&self) -> usize {
        self.records.len()
    }
    pub fn exact_count(&self) -> usize {
        self.records
            .iter()
            .filter(|record| record.exact_identity)
            .count()
    }
    pub fn shifted_count(&self) -> usize {
        self.records.iter().filter(|record| record.shifted).count()
    }

    /// Produce a copy of the ledger whose node id columns follow a forest
    /// rebind remap. The `exact_identity` flag is recomputed from the
    /// translated endpoints so the ledger stays consistent with
    /// [`crate::incremental::audit_reuse`], which checks the flag against
    /// `old == new`. Span-derived `shifted` facts and structural keys are
    /// unchanged by identity rebinding.
    pub fn remap_ids(&self, remap: &IdRemap) -> ReuseLedger {
        let records = self
            .records
            .iter()
            .map(|record| {
                let old = remap.resolve(record.old);
                let new = remap.resolve(record.new);
                ReuseRecord {
                    old,
                    new,
                    exact_identity: old == new,
                    shifted: record.shifted,
                    structural_key: record.structural_key.clone(),
                }
            })
            .collect();
        let mut invalidated: Vec<NodeId> = self
            .invalidated
            .iter()
            .map(|id| remap.resolve(*id))
            .collect();
        let mut created: Vec<NodeId> = self.created.iter().map(|id| remap.resolve(*id)).collect();
        invalidated.sort_unstable();
        invalidated.dedup();
        created.sort_unstable();
        created.dedup();
        ReuseLedger {
            records,
            invalidated,
            created,
        }
    }
}

pub fn compute_reuse(previous: &Forest, current: &Forest, map: &SpanMap) -> ReuseLedger {
    let mut by_key: BTreeMap<String, Vec<&Node>> = BTreeMap::new();
    for node in current.nodes.values() {
        by_key.entry(content_key(node)).or_default().push(node);
    }
    for nodes in by_key.values_mut() {
        nodes.sort_by_key(|node| (node.span.start, node.span.end, node.id));
    }
    let mut consumed = BTreeSet::new();
    let mut records = Vec::new();
    let mut invalidated = Vec::new();
    for old in previous.nodes.values() {
        if !map.unchanged(old.span) {
            invalidated.push(old.id);
            continue;
        }
        let Some(mapped) = map.map_span(old.span) else {
            invalidated.push(old.id);
            continue;
        };
        let key = content_key(old);
        let candidate = by_key.get(&key).and_then(|nodes| {
            nodes
                .iter()
                .copied()
                .find(|node| node.span == mapped && !consumed.contains(&node.id))
        });
        if let Some(new) = candidate {
            consumed.insert(new.id);
            records.push(ReuseRecord {
                old: old.id,
                new: new.id,
                exact_identity: old.id == new.id,
                shifted: old.span != new.span,
                structural_key: key,
            });
        } else {
            invalidated.push(old.id);
        }
    }
    let created = current
        .nodes
        .keys()
        .filter(|id| !consumed.contains(id))
        .copied()
        .collect();
    records.sort_by_key(|record| (record.old, record.new));
    invalidated.sort_unstable();
    ReuseLedger {
        records,
        invalidated,
        created,
    }
}

fn content_key(node: &Node) -> String {
    let mut families: Vec<_> = node
        .families
        .iter()
        .map(|family| {
            format!(
                "{}:{}:{}",
                family.label, family.precedence, family.recovery_cost
            )
        })
        .collect();
    families.sort();
    format!(
        "{}:{}:{}:{}",
        node.kind.name(),
        node.token_text.as_deref().unwrap_or(""),
        node.recovered,
        families.join("|")
    )
}
