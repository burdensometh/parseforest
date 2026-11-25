use super::{Forest, NodeId, NodeKind};
use crate::lexicon::{Span, TokenKind, TokenStream};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageGap {
    pub token_index: usize,
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageOverlap {
    pub token_index: usize,
    pub token_span: Span,
    pub leaves: Vec<NodeId>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CoverageReport {
    pub covered_tokens: usize,
    pub synthetic_leaves: usize,
    pub gaps: Vec<CoverageGap>,
    pub overlaps: Vec<CoverageOverlap>,
    pub orphan_leaves: Vec<NodeId>,
}

impl CoverageReport {
    pub fn exact(&self) -> bool {
        self.gaps.is_empty() && self.overlaps.is_empty() && self.orphan_leaves.is_empty()
    }

    pub fn compact(&self) -> String {
        format!(
            "covered={} synthetic={} gaps={} overlaps={} orphan_leaves={}",
            self.covered_tokens,
            self.synthetic_leaves,
            self.gaps.len(),
            self.overlaps.len(),
            self.orphan_leaves.len()
        )
    }
}

pub fn analyze_coverage(forest: &Forest, tokens: &TokenStream) -> CoverageReport {
    let reachable = forest.reachable();
    let mut leaves_by_span: BTreeMap<(usize, usize, TokenKind), Vec<NodeId>> = BTreeMap::new();
    let mut orphan_leaves = Vec::new();
    let mut synthetic_leaves = 0;
    for node in forest.nodes.values() {
        let NodeKind::Token(kind) = &node.kind else {
            continue;
        };
        if !reachable.contains(&node.id) {
            orphan_leaves.push(node.id);
            continue;
        }
        if node.span.is_empty() {
            synthetic_leaves += 1;
        }
        leaves_by_span
            .entry((node.span.start, node.span.end, *kind))
            .or_default()
            .push(node.id);
    }
    let mut report = CoverageReport {
        synthetic_leaves,
        orphan_leaves,
        ..CoverageReport::default()
    };
    for (index, token) in tokens.tokens.iter().enumerate() {
        if token.kind == TokenKind::Eof || token.synthetic {
            continue;
        }
        let leaves = leaves_by_span
            .get(&(token.span.start, token.span.end, token.kind))
            .cloned()
            .unwrap_or_default();
        match leaves.len() {
            0 => report.gaps.push(CoverageGap {
                token_index: index,
                kind: token.kind,
                span: token.span,
            }),
            1 => report.covered_tokens += 1,
            _ => {
                report.covered_tokens += 1;
                report.overlaps.push(CoverageOverlap {
                    token_index: index,
                    token_span: token.span,
                    leaves,
                });
            }
        }
    }
    report.orphan_leaves.sort_unstable();
    report
}
