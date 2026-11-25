use crate::grammar::Grammar;
use crate::lexicon::{Span, TokenKind, TokenStream};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryPlan {
    pub failed_at: usize,
    pub resume_at: usize,
    pub skipped: Span,
    pub inserted: Option<TokenKind>,
    pub preserves_next_statement: bool,
}

pub fn recover_statement_boundary(
    stream: &TokenStream,
    grammar: &Grammar,
    failed_at: usize,
    nesting_depth: usize,
) -> RecoveryPlan {
    let count = stream.len_without_eof();
    let mut cursor = failed_at.min(count);
    let start = stream
        .tokens
        .get(cursor)
        .map(|token| token.span.start)
        .unwrap_or(stream.source_len);
    let mut depth = nesting_depth;
    while cursor < count {
        let token = &stream.tokens[cursor];
        match token.kind {
            TokenKind::LeftParen => depth += 1,
            TokenKind::RightParen => depth = depth.saturating_sub(1),
            TokenKind::Semicolon if depth == 0 => {
                return RecoveryPlan {
                    failed_at,
                    resume_at: cursor + 1,
                    skipped: Span::new(start, token.span.start),
                    inserted: None,
                    preserves_next_statement: true,
                };
            }
            TokenKind::Let
                if cursor > failed_at
                    && depth <= 1
                    && grammar.sync_tokens.contains(&TokenKind::Let) =>
            {
                return RecoveryPlan {
                    failed_at,
                    resume_at: cursor,
                    skipped: Span::new(start, token.span.start),
                    inserted: Some(if depth > 0 {
                        TokenKind::RightParen
                    } else {
                        TokenKind::Semicolon
                    }),
                    preserves_next_statement: true,
                };
            }
            _ => {}
        }
        cursor += 1;
    }
    RecoveryPlan {
        failed_at,
        resume_at: count,
        skipped: Span::new(start, stream.source_len),
        inserted: if depth > 0 {
            Some(TokenKind::RightParen)
        } else {
            None
        },
        preserves_next_statement: false,
    }
}

pub fn expected_at(previous: Option<TokenKind>, depth: usize) -> Vec<TokenKind> {
    let mut expected = BTreeSet::new();
    match previous {
        None
        | Some(TokenKind::Equals)
        | Some(TokenKind::Plus)
        | Some(TokenKind::Minus)
        | Some(TokenKind::Star)
        | Some(TokenKind::Slash)
        | Some(TokenKind::Comma)
        | Some(TokenKind::LeftParen) => {
            expected.insert(TokenKind::Identifier);
            expected.insert(TokenKind::Number);
            expected.insert(TokenKind::LeftParen);
        }
        Some(TokenKind::Let) => {
            expected.insert(TokenKind::Identifier);
        }
        Some(TokenKind::Identifier) | Some(TokenKind::Number) | Some(TokenKind::RightParen) => {
            expected.extend([
                TokenKind::Plus,
                TokenKind::Minus,
                TokenKind::Star,
                TokenKind::Slash,
                TokenKind::Semicolon,
            ]);
            if depth > 0 {
                expected.extend([TokenKind::Comma, TokenKind::RightParen]);
            }
        }
        _ => {
            expected.insert(TokenKind::Semicolon);
        }
    }
    expected.into_iter().collect()
}
