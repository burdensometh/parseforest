use super::Diagnostic;
use crate::incremental::SpanMap;
use crate::lexicon::Span;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticDisposition {
    Preserved,
    Shifted,
    Invalidated,
}

impl DiagnosticDisposition {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Preserved => "preserved",
            Self::Shifted => "shifted",
            Self::Invalidated => "invalidated",
        }
    }
}

impl std::fmt::Display for DiagnosticDisposition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

pub fn reconcile_diagnostics(
    previous: &[Diagnostic],
    map: &SpanMap,
    new_revision: u64,
) -> Vec<(DiagnosticDisposition, Diagnostic)> {
    let mut rows = Vec::new();
    for diagnostic in previous {
        if diagnostic.span.intersects(map.old_span) || map.old_span.covers(diagnostic.span) {
            rows.push((DiagnosticDisposition::Invalidated, diagnostic.clone()));
            continue;
        }
        let mapped = map.map_span(diagnostic.span);
        match mapped {
            Some(span) => {
                let disposition = if span == diagnostic.span {
                    DiagnosticDisposition::Preserved
                } else {
                    DiagnosticDisposition::Shifted
                };
                let mut updated = diagnostic.clone();
                updated.span = span;
                updated.revision = new_revision;
                rows.push((disposition, updated));
            }
            None => rows.push((DiagnosticDisposition::Invalidated, diagnostic.clone())),
        }
    }
    rows
}

#[allow(dead_code)]
fn _empty_span() -> Span {
    Span::empty(0)
}
