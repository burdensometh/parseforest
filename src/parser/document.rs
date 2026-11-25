use super::expression::ExpressionParser;
use super::{Chart, ChartItem, ItemOrigin};
use crate::diagnostics::{Diagnostic, DiagnosticCode, RecoveryAction};
use crate::forest::{Forest, ForestBuilder, NodeId, NodeKind};
use crate::grammar::Grammar;
use crate::lexicon::{lex, Span, Token, TokenKind, TokenStream};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseStatus {
    Complete,
    Recovered,
    Failed,
}

#[derive(Clone, Debug)]
pub struct ParseOutcome {
    pub revision: u64,
    pub status: ParseStatus,
    pub tokens: TokenStream,
    pub chart: Chart,
    pub forest: Forest,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(source: &str, grammar: &Grammar, revision: u64) -> ParseOutcome {
    let (tokens, lex_errors) = lex(source, revision);
    let boundaries = tokens
        .tokens
        .iter()
        .map(|token| token.span.start)
        .chain(std::iter::once(source.len()));
    let mut chart = Chart::with_boundaries(boundaries);
    let mut builder = ForestBuilder::new(revision, source.len(), grammar.identity());
    let mut diagnostics = lex_errors
        .into_iter()
        .map(|error| {
            Diagnostic::error(
                DiagnosticCode::InvalidCharacter,
                error.span,
                error.message,
                revision,
            )
            .with_action(RecoveryAction::Skip { span: error.span })
        })
        .collect::<Vec<_>>();
    let count = tokens.len_without_eof();
    let segments = statement_segments(&tokens.tokens[..count]);
    let mut statements = Vec::new();
    let mut recovered_any = !diagnostics.is_empty();
    for segment in segments {
        if segment.start >= segment.end {
            continue;
        }
        let result = parse_statement(
            &tokens.tokens,
            grammar,
            revision,
            segment,
            &mut builder,
            &mut chart,
        );
        diagnostics.extend(result.diagnostics);
        recovered_any |= result.recovered;
        if let Some(root) = result.root {
            statements.push(root);
            builder.add_root(root, result.recovered);
        }
    }

    let document = build_document(&mut builder, grammar, statements, source.len());
    if let Some(root) = document {
        builder.add_root(root, false);
    }
    let forest = builder.finish();
    for diagnostic in &mut diagnostics {
        if diagnostic.related_root.is_none() {
            diagnostic.related_root = forest.partial_roots.iter().copied().find(|id| {
                forest
                    .node(*id)
                    .map(|node| {
                        node.span.intersects(diagnostic.span)
                            || node.span.end == diagnostic.span.start
                    })
                    .unwrap_or(false)
            });
        }
    }
    let status = if forest.roots.is_empty() && forest.partial_roots.is_empty() && count > 0 {
        ParseStatus::Failed
    } else if recovered_any || !diagnostics.is_empty() {
        ParseStatus::Recovered
    } else {
        ParseStatus::Complete
    };
    ParseOutcome {
        revision,
        status,
        tokens,
        chart,
        forest,
        diagnostics,
    }
}

#[derive(Clone, Copy)]
struct Segment {
    start: usize,
    end: usize,
    has_semicolon: bool,
}

fn statement_segments(tokens: &[Token]) -> Vec<Segment> {
    let mut rows = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut cursor = 0usize;
    while cursor < tokens.len() {
        let token = &tokens[cursor];
        match token.kind {
            TokenKind::LeftParen => depth += 1,
            TokenKind::RightParen => depth = depth.saturating_sub(1),
            TokenKind::Semicolon if depth == 0 => {
                rows.push(Segment {
                    start,
                    end: cursor + 1,
                    has_semicolon: true,
                });
                start = cursor + 1;
            }
            TokenKind::Let if depth > 0 && cursor > start => {
                rows.push(Segment {
                    start,
                    end: cursor,
                    has_semicolon: false,
                });
                start = cursor;
                depth = 0;
            }
            TokenKind::Let if depth == 0 && cursor > start => {
                rows.push(Segment {
                    start,
                    end: cursor,
                    has_semicolon: false,
                });
                start = cursor;
            }
            _ => {}
        }
        cursor += 1;
    }
    if start < tokens.len() {
        rows.push(Segment {
            start,
            end: tokens.len(),
            has_semicolon: false,
        });
    }
    rows
}

struct StatementResult {
    root: Option<NodeId>,
    diagnostics: Vec<Diagnostic>,
    recovered: bool,
}

fn parse_statement(
    tokens: &[Token],
    grammar: &Grammar,
    revision: u64,
    segment: Segment,
    builder: &mut ForestBuilder,
    chart: &mut Chart,
) -> StatementResult {
    let start = segment.start;
    let content_end = if segment.has_semicolon {
        segment.end - 1
    } else {
        segment.end
    };
    let mut diagnostics = Vec::new();
    let mut recovered = !segment.has_semicolon;
    let span_end = tokens
        .get(segment.end.saturating_sub(1))
        .map(|token| token.span.end)
        .unwrap_or(0);
    let span = Span::new(tokens[start].span.start, span_end);

    let (expr_start, wrapper_rule, branch_kind, prefix) = if tokens[start].kind == TokenKind::Let {
        if start + 1 >= content_end || tokens[start + 1].kind != TokenKind::Identifier {
            let at = tokens
                .get(start + 1)
                .map(|token| token.span.start)
                .unwrap_or(tokens[start].span.end);
            diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::MissingIdentifier,
                    Span::empty(at),
                    "a let declaration needs an identifier",
                    revision,
                )
                .with_expected(vec![TokenKind::Identifier]),
            );
            return StatementResult {
                root: None,
                diagnostics,
                recovered: true,
            };
        }
        if start + 2 >= content_end || tokens[start + 2].kind != TokenKind::Equals {
            let at = tokens
                .get(start + 2)
                .map(|token| token.span.start)
                .unwrap_or(tokens[start + 1].span.end);
            diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::MissingEquals,
                    Span::empty(at),
                    "a let declaration needs '=' before its expression",
                    revision,
                )
                .with_expected(vec![TokenKind::Equals]),
            );
            return StatementResult {
                root: None,
                diagnostics,
                recovered: true,
            };
        }
        let let_leaf = builder.leaf(&tokens[start]);
        let name_leaf = builder.leaf(&tokens[start + 1]);
        let equals_leaf = builder.leaf(&tokens[start + 2]);
        (
            start + 3,
            "statement.let",
            NodeKind::LetStatement,
            vec![let_leaf, name_leaf, equals_leaf],
        )
    } else {
        (
            start,
            "statement.expr",
            NodeKind::ExpressionStatement,
            Vec::new(),
        )
    };

    let mut expression_parser = ExpressionParser::new(tokens, grammar, revision, builder);
    let expression = expression_parser.parse(expr_start, content_end);
    if expression.is_none() {
        expression_parser.diagnose_unclosed_group(expr_start, content_end);
        if expression_parser.diagnostics.is_empty() {
            let at = tokens
                .get(expr_start)
                .map(|token| token.span.start)
                .unwrap_or(span.end);
            expression_parser.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::MissingExpression,
                    Span::empty(at),
                    "a complete expression is required",
                    revision,
                )
                .with_expected(vec![
                    TokenKind::Identifier,
                    TokenKind::Number,
                    TokenKind::LeftParen,
                ]),
            );
        }
    }
    diagnostics.extend(expression_parser.diagnostics);
    let Some(expression) = expression else {
        return StatementResult {
            root: None,
            diagnostics,
            recovered: true,
        };
    };
    let mut children = prefix;
    children.push(expression);
    if segment.has_semicolon {
        children.push(builder.leaf(&tokens[segment.end - 1]));
    } else {
        let at = tokens
            .get(content_end.saturating_sub(1))
            .map(|token| token.span.end)
            .unwrap_or(span.end);
        diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::MissingSemicolon,
                Span::empty(at),
                "the statement is missing a semicolon",
                revision,
            )
            .with_expected(vec![TokenKind::Semicolon])
            .with_action(RecoveryAction::Insert {
                kind: TokenKind::Semicolon,
                at,
            }),
        );
    }
    recovered |= !diagnostics.is_empty();
    let concrete_rule = if branch_kind == NodeKind::LetStatement {
        "let.complete"
    } else {
        "expr.statement"
    };
    let rule = grammar.rule_named(concrete_rule).unwrap();
    let concrete = builder.branch(
        branch_kind,
        span,
        rule,
        children,
        None,
        u16::from(recovered),
    );
    let wrapper = grammar.rule_named(wrapper_rule).unwrap();
    let root = builder.branch(
        NodeKind::Statement,
        span,
        wrapper,
        vec![concrete],
        None,
        u16::from(recovered),
    );
    if let Some(column) = chart.column_mut(segment.end.min(chart.columns.len().saturating_sub(1))) {
        column.insert(ChartItem {
            rule: wrapper.key,
            dot: wrapper.right.len(),
            start,
            end: segment.end,
            origin: if recovered {
                ItemOrigin::Recovered
            } else {
                ItemOrigin::Completed
            },
            node: Some(root),
        });
    }
    StatementResult {
        root: Some(root),
        diagnostics,
        recovered,
    }
}

fn build_document(
    builder: &mut ForestBuilder,
    grammar: &Grammar,
    statements: Vec<NodeId>,
    source_len: usize,
) -> Option<NodeId> {
    if statements.is_empty() {
        if source_len == 0 {
            let rule = grammar.rule_named("document.empty").unwrap();
            return Some(builder.branch(NodeKind::Document, Span::empty(0), rule, vec![], None, 0));
        }
        return None;
    }
    let rule = grammar.rule_named("document.append").unwrap();
    let first = statements[0];
    let first_span = builder.node(first).unwrap().span;
    let mut document = builder.branch(NodeKind::Document, first_span, rule, vec![first], None, 0);
    for statement in statements.into_iter().skip(1) {
        let span = Span::new(
            builder.node(document).unwrap().span.start,
            builder.node(statement).unwrap().span.end,
        );
        document = builder.branch(
            NodeKind::Document,
            span,
            rule,
            vec![document, statement],
            None,
            0,
        );
    }
    Some(document)
}
