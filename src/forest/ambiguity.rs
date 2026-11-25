use super::{Forest, NodeId, NodeKind};
use crate::lexicon::Span;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AmbiguityHotspot {
    pub node: NodeId,
    pub kind: NodeKind,
    pub span: Span,
    pub families: usize,
    pub distinct_splits: usize,
    pub distinct_rules: usize,
    pub recovered_families: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AmbiguityReport {
    pub hotspots: Vec<AmbiguityHotspot>,
    pub total_extra_families: usize,
    pub maximum_families: usize,
    pub recovery_ambiguities: usize,
}

impl Forest {
    pub fn ambiguity_report(&self) -> AmbiguityReport {
        let mut report = AmbiguityReport::default();
        for node in self.nodes.values().filter(|node| node.families.len() > 1) {
            let mut splits: Vec<_> = node
                .families
                .iter()
                .filter_map(|family| family.split)
                .collect();
            splits.sort_unstable();
            splits.dedup();
            let mut rules: Vec<_> = node.families.iter().map(|family| family.rule).collect();
            rules.sort_unstable();
            rules.dedup();
            let recovered_families = node
                .families
                .iter()
                .filter(|family| family.recovery_cost > 0)
                .count();
            report.total_extra_families += node.families.len() - 1;
            report.maximum_families = report.maximum_families.max(node.families.len());
            report.recovery_ambiguities += usize::from(recovered_families > 0);
            report.hotspots.push(AmbiguityHotspot {
                node: node.id,
                kind: node.kind.clone(),
                span: node.span,
                families: node.families.len(),
                distinct_splits: splits.len(),
                distinct_rules: rules.len(),
                recovered_families,
            });
        }
        report.hotspots.sort_by_key(|hotspot| {
            (
                std::cmp::Reverse(hotspot.families),
                hotspot.span.len(),
                hotspot.node,
            )
        });
        report
    }
}
