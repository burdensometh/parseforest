use super::{Diagnostic, DiagnosticCode, Severity};
use crate::forest::NodeId;
use crate::lexicon::Span;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticGroup {
    pub code: DiagnosticCode,
    pub severity: Severity,
    pub count: usize,
    pub covering_span: Span,
    pub revisions: Vec<u64>,
    pub related_roots: Vec<NodeId>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiagnosticSummary {
    pub total: usize,
    pub errors: usize,
    pub warnings: usize,
    pub notes: usize,
    pub groups: Vec<DiagnosticGroup>,
}

impl DiagnosticSummary {
    pub fn from_diagnostics(diagnostics: &[Diagnostic]) -> Self {
        let mut summary = Self {
            total: diagnostics.len(),
            ..Self::default()
        };
        let mut groups: BTreeMap<(DiagnosticCode, Severity), Vec<&Diagnostic>> = BTreeMap::new();
        for diagnostic in diagnostics {
            match diagnostic.severity {
                Severity::Error => summary.errors += 1,
                Severity::Warning => summary.warnings += 1,
                Severity::Note => summary.notes += 1,
            }
            groups
                .entry((diagnostic.code, diagnostic.severity))
                .or_default()
                .push(diagnostic);
        }
        for ((code, severity), rows) in groups {
            let start = rows.iter().map(|row| row.span.start).min().unwrap_or(0);
            let end = rows.iter().map(|row| row.span.end).max().unwrap_or(start);
            let mut revisions: Vec<_> = rows.iter().map(|row| row.revision).collect();
            revisions.sort_unstable();
            revisions.dedup();
            let mut related_roots: Vec<_> =
                rows.iter().filter_map(|row| row.related_root).collect();
            related_roots.sort_unstable();
            related_roots.dedup();
            summary.groups.push(DiagnosticGroup {
                code,
                severity,
                count: rows.len(),
                covering_span: Span::new(start, end),
                revisions,
                related_roots,
            });
        }
        summary
            .groups
            .sort_by_key(|group| (group.severity, group.code));
        summary
    }

    pub fn compact(&self) -> String {
        let detail = self
            .groups
            .iter()
            .map(|group| format!("{}={}", group.code, group.count))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "total={} errors={} warnings={} notes={} [{}]",
            self.total, self.errors, self.warnings, self.notes, detail
        )
    }
}
