use super::Diagnostic;
use crate::lexicon::{LineIndex, Span};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticFrame {
    pub line_number: usize,
    pub source: String,
    pub marker_start: usize,
    pub marker_width: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderedDiagnostic {
    pub heading: String,
    pub frames: Vec<DiagnosticFrame>,
    pub expected: String,
    pub recovery: String,
}

impl RenderedDiagnostic {
    pub fn plain_text(&self) -> String {
        let mut output = String::new();
        output.push_str(&self.heading);
        output.push('\n');
        for frame in &self.frames {
            output.push_str(&format!(
                "{:>4} | {}\n",
                frame.line_number + 1,
                frame.source
            ));
            output.push_str("     | ");
            output.push_str(&" ".repeat(frame.marker_start));
            output.push_str(&"^".repeat(frame.marker_width.max(1)));
            output.push('\n');
        }
        if !self.expected.is_empty() {
            output.push_str("expected: ");
            output.push_str(&self.expected);
            output.push('\n');
        }
        if self.recovery != "none" {
            output.push_str("recovery: ");
            output.push_str(&self.recovery);
            output.push('\n');
        }
        output
    }
}

pub fn render_diagnostic(
    source: &str,
    diagnostic: &Diagnostic,
    context_lines: usize,
) -> RenderedDiagnostic {
    let index = LineIndex::new(source);
    let start =
        index
            .position(source, diagnostic.span.start)
            .unwrap_or(crate::lexicon::LinePosition {
                line: 0,
                utf8_column: 0,
                utf16_column: 0,
                byte: 0,
            });
    let end = index.position(source, diagnostic.span.end).unwrap_or(start);
    let first_line = start.line.saturating_sub(context_lines);
    let last_line = (end.line + context_lines).min(index.line_count().saturating_sub(1));
    let mut frames = Vec::new();
    for line in first_line..=last_line {
        let byte_start = index.line_start(line).unwrap_or(0);
        let byte_end = index.line_end(source, line).unwrap_or(source.len());
        let line_source = source.get(byte_start..byte_end).unwrap_or("").to_string();
        let highlight = line_highlight(Span::new(byte_start, byte_end), diagnostic.span);
        let prefix_end = highlight
            .start
            .saturating_sub(byte_start)
            .min(line_source.len());
        let marked_end = highlight
            .end
            .saturating_sub(byte_start)
            .min(line_source.len());
        let marker_start = line_source[..prefix_end].chars().count();
        let empty_width = if diagnostic.span.is_empty() && line == start.line {
            1
        } else {
            0
        };
        let marker_width = line_source[prefix_end..marked_end]
            .chars()
            .count()
            .max(empty_width);
        frames.push(DiagnosticFrame {
            line_number: line,
            source: line_source,
            marker_start,
            marker_width,
        });
    }
    RenderedDiagnostic {
        heading: format!(
            "{}[{}] {} at {}",
            diagnostic.severity.name(),
            diagnostic.code,
            diagnostic.message,
            diagnostic.span
        ),
        frames,
        expected: diagnostic
            .expected
            .iter()
            .map(|kind| kind.name())
            .collect::<Vec<_>>()
            .join(", "),
        recovery: diagnostic.action.describe(),
    }
}

fn line_highlight(line: Span, diagnostic: Span) -> Span {
    if diagnostic.is_empty() {
        let at = diagnostic.start.clamp(line.start, line.end);
        return Span::empty(at);
    }
    Span::new(
        diagnostic.start.max(line.start),
        diagnostic
            .end
            .min(line.end)
            .max(diagnostic.start.max(line.start)),
    )
}
