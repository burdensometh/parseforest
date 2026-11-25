use super::{ParseOutcome, ParseStatus};
use crate::forest::NodeKind;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SpanHistogram {
    pub zero: usize,
    pub one_to_four: usize,
    pub five_to_sixteen: usize,
    pub seventeen_to_sixty_four: usize,
    pub larger: usize,
}

impl SpanHistogram {
    pub fn observe(&mut self, bytes: usize) {
        match bytes {
            0 => self.zero += 1,
            1..=4 => self.one_to_four += 1,
            5..=16 => self.five_to_sixteen += 1,
            17..=64 => self.seventeen_to_sixty_four += 1,
            _ => self.larger += 1,
        }
    }

    pub fn total(&self) -> usize {
        self.zero
            + self.one_to_four
            + self.five_to_sixteen
            + self.seventeen_to_sixty_four
            + self.larger
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseMetrics {
    pub status: ParseStatus,
    pub source_bytes: usize,
    pub tokens: usize,
    pub chart_columns: usize,
    pub chart_items: usize,
    pub nodes: usize,
    pub families: usize,
    pub maximum_families: usize,
    pub maximum_depth: usize,
    pub node_kinds: BTreeMap<String, usize>,
    pub span_histogram: SpanHistogram,
    pub diagnostics: usize,
    pub errors: usize,
}

impl ParseMetrics {
    pub fn ambiguity_ratio_per_mille(&self) -> usize {
        if self.nodes == 0 {
            return 0;
        }
        self.families
            .saturating_sub(self.nodes)
            .saturating_mul(1000)
            / self.nodes
    }

    pub fn compact(&self) -> String {
        format!(
            "status={:?} bytes={} tokens={} chart={}/{} forest={}/{} max_families={} depth={} diagnostics={}",
            self.status,
            self.source_bytes,
            self.tokens,
            self.chart_columns,
            self.chart_items,
            self.nodes,
            self.families,
            self.maximum_families,
            self.maximum_depth,
            self.diagnostics
        )
    }
}

pub fn analyze_parse(outcome: &ParseOutcome) -> ParseMetrics {
    let mut node_kinds = BTreeMap::new();
    let mut span_histogram = SpanHistogram::default();
    let mut maximum_families = 0;
    for node in outcome.forest.nodes.values() {
        *node_kinds.entry(node.kind.name().to_string()).or_insert(0) += 1;
        span_histogram.observe(node.span.len());
        maximum_families = maximum_families.max(node.families.len());
    }
    let maximum_depth = outcome
        .forest
        .roots
        .iter()
        .chain(outcome.forest.partial_roots.iter())
        .map(|root| depth(&outcome.forest, *root, &mut Vec::new()))
        .max()
        .unwrap_or(0);
    ParseMetrics {
        status: outcome.status,
        source_bytes: outcome.tokens.source_len,
        tokens: outcome.tokens.len_without_eof(),
        chart_columns: outcome.chart.columns.len(),
        chart_items: outcome.chart.item_count(),
        nodes: outcome.forest.nodes.len(),
        families: outcome
            .forest
            .nodes
            .values()
            .map(|node| node.families.len())
            .sum(),
        maximum_families,
        maximum_depth,
        node_kinds,
        span_histogram,
        diagnostics: outcome.diagnostics.len(),
        errors: outcome
            .diagnostics
            .iter()
            .filter(|item| item.severity == crate::diagnostics::Severity::Error)
            .count(),
    }
}

fn depth(forest: &crate::forest::Forest, id: u64, visiting: &mut Vec<u64>) -> usize {
    if visiting.contains(&id) {
        return 0;
    }
    let Some(node) = forest.node(id) else {
        return 0;
    };
    visiting.push(id);
    let child_depth = node
        .families
        .iter()
        .flat_map(|family| family.children.iter())
        .map(|child| depth(forest, *child, visiting))
        .max()
        .unwrap_or(0);
    visiting.pop();
    1 + child_depth
}

#[allow(dead_code)]
fn _kind_name(kind: &NodeKind) -> &'static str {
    kind.name()
}
