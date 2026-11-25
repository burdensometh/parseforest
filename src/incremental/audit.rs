use super::{ReuseLedger, SpanMap};
use crate::forest::{Forest, NodeId};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReuseViolation {
    MissingOldNode(NodeId),
    MissingNewNode(NodeId),
    DuplicateOldNode(NodeId),
    DuplicateNewNode(NodeId),
    ReusedIntersectingNode(NodeId),
    SpanMappingMismatch { old: NodeId, new: NodeId },
    ExactFlagMismatch { old: NodeId, new: NodeId },
    ShiftFlagMismatch { old: NodeId, new: NodeId },
    InvalidatedNodeAlsoReused(NodeId),
    CreatedNodeAlsoReused(NodeId),
    OldNodeUnclassified(NodeId),
    NewNodeUnclassified(NodeId),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReuseAudit {
    pub violations: Vec<ReuseViolation>,
    pub classified_old: usize,
    pub classified_new: usize,
}

impl ReuseAudit {
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }
}

pub fn audit_reuse(
    previous: &Forest,
    current: &Forest,
    map: &SpanMap,
    ledger: &ReuseLedger,
) -> ReuseAudit {
    let mut audit = ReuseAudit::default();
    let mut old_seen = BTreeSet::new();
    let mut new_seen = BTreeSet::new();
    for record in &ledger.records {
        let Some(old) = previous.node(record.old) else {
            audit
                .violations
                .push(ReuseViolation::MissingOldNode(record.old));
            continue;
        };
        let Some(new) = current.node(record.new) else {
            audit
                .violations
                .push(ReuseViolation::MissingNewNode(record.new));
            continue;
        };
        if !old_seen.insert(record.old) {
            audit
                .violations
                .push(ReuseViolation::DuplicateOldNode(record.old));
        }
        if !new_seen.insert(record.new) {
            audit
                .violations
                .push(ReuseViolation::DuplicateNewNode(record.new));
        }
        if !map.unchanged(old.span) {
            audit
                .violations
                .push(ReuseViolation::ReusedIntersectingNode(record.old));
        }
        if map.map_span(old.span) != Some(new.span) {
            audit.violations.push(ReuseViolation::SpanMappingMismatch {
                old: record.old,
                new: record.new,
            });
        }
        if record.exact_identity != (record.old == record.new) {
            audit.violations.push(ReuseViolation::ExactFlagMismatch {
                old: record.old,
                new: record.new,
            });
        }
        if record.shifted != (old.span != new.span) {
            audit.violations.push(ReuseViolation::ShiftFlagMismatch {
                old: record.old,
                new: record.new,
            });
        }
    }
    for id in &ledger.invalidated {
        if old_seen.contains(id) {
            audit
                .violations
                .push(ReuseViolation::InvalidatedNodeAlsoReused(*id));
        }
        old_seen.insert(*id);
    }
    for id in &ledger.created {
        if new_seen.contains(id) {
            audit
                .violations
                .push(ReuseViolation::CreatedNodeAlsoReused(*id));
        }
        new_seen.insert(*id);
    }
    for id in previous.nodes.keys() {
        if !old_seen.contains(id) {
            audit
                .violations
                .push(ReuseViolation::OldNodeUnclassified(*id));
        }
    }
    for id in current.nodes.keys() {
        if !new_seen.contains(id) {
            audit
                .violations
                .push(ReuseViolation::NewNodeUnclassified(*id));
        }
    }
    audit.classified_old = old_seen.len();
    audit.classified_new = new_seen.len();
    audit
}
