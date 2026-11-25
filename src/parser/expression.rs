use crate::diagnostics::{Diagnostic, DiagnosticCode, RecoveryAction};
use crate::forest::{ForestBuilder, NodeId, NodeKind};
use crate::grammar::Grammar;
use crate::lexicon::{Span, Token, TokenKind};
use std::collections::BTreeMap;

pub struct ExpressionParser<'a, 'b> {
    tokens: &'a [Token],
    grammar: &'a Grammar,
    revision: u64,
    builder: &'b mut ForestBuilder,
    memo: BTreeMap<(usize, usize), Option<NodeId>>,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a, 'b> ExpressionParser<'a, 'b> {
    pub fn new(
        tokens: &'a [Token],
        grammar: &'a Grammar,
        revision: u64,
        builder: &'b mut ForestBuilder,
    ) -> Self {
        Self {
            tokens,
            grammar,
            revision,
            builder,
            memo: BTreeMap::new(),
            diagnostics: Vec::new(),
        }
    }

    pub fn parse(&mut self, start: usize, end: usize) -> Option<NodeId> {
        if let Some(cached) = self.memo.get(&(start, end)) {
            return *cached;
        }
        self.memo.insert((start, end), None);
        let result = self.parse_uncached(start, end);
        self.memo.insert((start, end), result);
        result
    }

    fn parse_uncached(&mut self, start: usize, end: usize) -> Option<NodeId> {
        if start >= end || end > self.tokens.len() {
            return None;
        }
        let span = Span::new(self.tokens[start].span.start, self.tokens[end - 1].span.end);
        if end - start == 1 {
            let token = &self.tokens[start];
            let rule_name = match token.kind {
                TokenKind::Identifier => "expr.identifier",
                TokenKind::Number => "expr.number",
                _ => return None,
            };
            let leaf = self.builder.leaf(token);
            let rule = self
                .grammar
                .rule_named(rule_name)
                .expect("minilang grammar has primary rules");
            return Some(self.builder.branch(
                NodeKind::Expression,
                span,
                rule,
                vec![leaf],
                None,
                0,
            ));
        }

        let mut result = None;
        if self.tokens[start].kind == TokenKind::LeftParen
            && self.tokens[end - 1].kind == TokenKind::RightParen
        {
            if matching_right(self.tokens, start, end) == Some(end - 1) {
                if let Some(inner) = self.parse(start + 1, end - 1) {
                    let left = self.builder.leaf(&self.tokens[start]);
                    let right = self.builder.leaf(&self.tokens[end - 1]);
                    let rule = self.grammar.rule_named("expr.group").unwrap();
                    result = Some(self.builder.branch(
                        NodeKind::Expression,
                        span,
                        rule,
                        vec![left, inner, right],
                        Some(start + 1),
                        0,
                    ));
                }
            }
        }

        if self.tokens[start].kind == TokenKind::Identifier
            && start + 1 < end
            && self.tokens[start + 1].kind == TokenKind::LeftParen
            && self.tokens[end - 1].kind == TokenKind::RightParen
            && matching_right(self.tokens, start + 1, end) == Some(end - 1)
        {
            if let Some(args) = self.parse_arguments(start + 2, end - 1) {
                let callee = self.builder.leaf(&self.tokens[start]);
                let left = self.builder.leaf(&self.tokens[start + 1]);
                let right = self.builder.leaf(&self.tokens[end - 1]);
                let rule = self.grammar.rule_named("expr.call").unwrap();
                result = Some(self.builder.branch(
                    NodeKind::Expression,
                    span,
                    rule,
                    vec![callee, left, args, right],
                    Some(start + 2),
                    0,
                ));
            }
        }

        for operator in top_level_operators(self.tokens, start, end) {
            let Some(left) = self.parse(start, operator) else {
                continue;
            };
            let Some(right) = self.parse(operator + 1, end) else {
                continue;
            };
            let op = self.builder.leaf(&self.tokens[operator]);
            let (_, _, rule_key) = self
                .grammar
                .operator_policy(self.tokens[operator].kind)
                .unwrap();
            let rule = self.grammar.rule(rule_key).unwrap();
            result = Some(self.builder.branch(
                NodeKind::Expression,
                span,
                rule,
                vec![left, op, right],
                Some(operator),
                0,
            ));
        }
        result
    }

    fn parse_arguments(&mut self, start: usize, end: usize) -> Option<NodeId> {
        if start >= end {
            let at = self
                .tokens
                .get(start)
                .map(|token| token.span.start)
                .unwrap_or_else(|| self.tokens.last().map(|token| token.span.end).unwrap_or(0));
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::EmptyArgument,
                    Span::empty(at),
                    "a call needs at least one argument",
                    self.revision,
                )
                .with_expected(vec![
                    TokenKind::Identifier,
                    TokenKind::Number,
                    TokenKind::LeftParen,
                ]),
            );
            return None;
        }
        let commas = top_level_commas(self.tokens, start, end);
        let mut ranges = Vec::new();
        let mut cursor = start;
        for comma in commas.iter().copied() {
            ranges.push((cursor, comma));
            cursor = comma + 1;
        }
        ranges.push((cursor, end));
        if ranges.iter().any(|(left, right)| left >= right) {
            let bad = ranges
                .iter()
                .find(|(left, right)| left >= right)
                .map(|(left, _)| *left)
                .unwrap_or(start);
            let at = self
                .tokens
                .get(bad)
                .map(|token| token.span.start)
                .unwrap_or(self.tokens[end - 1].span.end);
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::EmptyArgument,
                    Span::empty(at),
                    "an argument is missing between separators",
                    self.revision,
                )
                .with_expected(vec![
                    TokenKind::Identifier,
                    TokenKind::Number,
                    TokenKind::LeftParen,
                ]),
            );
            return None;
        }
        let mut expressions = Vec::new();
        for (left, right) in ranges {
            expressions.push(self.parse(left, right)?);
        }
        let first_span = self.builder.node(expressions[0]).unwrap().span;
        let one = self.grammar.rule_named("args.one").unwrap();
        let mut list = self.builder.branch(
            NodeKind::ArgumentList,
            first_span,
            one,
            vec![expressions[0]],
            None,
            0,
        );
        for (index, expression) in expressions.into_iter().enumerate().skip(1) {
            let comma_index = commas[index - 1];
            let comma = self.builder.leaf(&self.tokens[comma_index]);
            let end_span = self.builder.node(expression).unwrap().span.end;
            let span = Span::new(first_span.start, end_span);
            let append = self.grammar.rule_named("args.append").unwrap();
            list = self.builder.branch(
                NodeKind::ArgumentList,
                span,
                append,
                vec![list, comma, expression],
                Some(comma_index),
                0,
            );
        }
        Some(list)
    }

    pub fn diagnose_unclosed_group(&mut self, start: usize, end: usize) {
        let mut depth = 0usize;
        for token in &self.tokens[start..end] {
            match token.kind {
                TokenKind::LeftParen => depth += 1,
                TokenKind::RightParen => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth > 0 {
            let at = self
                .tokens
                .get(end.saturating_sub(1))
                .map(|token| token.span.end)
                .unwrap_or(0);
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::MissingRightParen,
                    Span::empty(at),
                    "a closing parenthesis is missing",
                    self.revision,
                )
                .with_expected(vec![TokenKind::RightParen])
                .with_action(RecoveryAction::Insert {
                    kind: TokenKind::RightParen,
                    at,
                }),
            );
        }
    }
}

fn matching_right(tokens: &[Token], left: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().take(end).skip(left) {
        match token.kind {
            TokenKind::LeftParen => depth += 1,
            TokenKind::RightParen => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn top_level_operators(tokens: &[Token], start: usize, end: usize) -> Vec<usize> {
    let mut depth = 0usize;
    let mut rows = Vec::new();
    for (index, token) in tokens.iter().enumerate().take(end).skip(start) {
        match token.kind {
            TokenKind::LeftParen => depth += 1,
            TokenKind::RightParen => depth = depth.saturating_sub(1),
            kind if kind.is_operator() && depth == 0 && index > start && index + 1 < end => {
                rows.push(index)
            }
            _ => {}
        }
    }
    rows
}

fn top_level_commas(tokens: &[Token], start: usize, end: usize) -> Vec<usize> {
    let mut depth = 0usize;
    let mut rows = Vec::new();
    for (index, token) in tokens.iter().enumerate().take(end).skip(start) {
        match token.kind {
            TokenKind::LeftParen => depth += 1,
            TokenKind::RightParen => depth = depth.saturating_sub(1),
            TokenKind::Comma if depth == 0 => rows.push(index),
            _ => {}
        }
    }
    rows
}
