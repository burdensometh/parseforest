use super::{Span, Token, TokenKind, TokenStream};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LexError {
    pub span: Span,
    pub message: String,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}", self.message, self.span)
    }
}

impl std::error::Error for LexError {}

pub fn lex(source: &str, generation: u64) -> (TokenStream, Vec<LexError>) {
    let (mut tokens, errors) = lex_from(source, 0, generation);
    tokens.push(Token::new(
        TokenKind::Eof,
        "",
        Span::empty(source.len()),
        generation,
    ));
    (TokenStream::new(source.len(), generation, tokens), errors)
}

pub fn lex_from(source: &str, base: usize, generation: u64) -> (Vec<Token>, Vec<LexError>) {
    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    let mut cursor = 0;
    while cursor < source.len() {
        let ch = source[cursor..]
            .chars()
            .next()
            .expect("cursor is a character boundary");
        let width = ch.len_utf8();
        if ch.is_whitespace() {
            cursor += width;
            continue;
        }
        if ch == '/' && source[cursor + width..].starts_with('/') {
            cursor += width + 1;
            while cursor < source.len() {
                let next = source[cursor..].chars().next().unwrap();
                cursor += next.len_utf8();
                if next == '\n' {
                    break;
                }
            }
            continue;
        }
        let start = cursor;
        let kind = if is_ident_start(ch) {
            cursor += width;
            while cursor < source.len() {
                let next = source[cursor..].chars().next().unwrap();
                if !is_ident_continue(next) {
                    break;
                }
                cursor += next.len_utf8();
            }
            if &source[start..cursor] == "let" {
                TokenKind::Let
            } else {
                TokenKind::Identifier
            }
        } else if ch.is_ascii_digit() {
            cursor += width;
            while cursor < source.len() {
                let next = source.as_bytes()[cursor];
                if !next.is_ascii_digit() {
                    break;
                }
                cursor += 1;
            }
            TokenKind::Number
        } else {
            cursor += width;
            match ch {
                '=' => TokenKind::Equals,
                '+' => TokenKind::Plus,
                '-' => TokenKind::Minus,
                '*' => TokenKind::Star,
                '/' => TokenKind::Slash,
                '(' => TokenKind::LeftParen,
                ')' => TokenKind::RightParen,
                ',' => TokenKind::Comma,
                ';' => TokenKind::Semicolon,
                _ => TokenKind::Invalid,
            }
        };
        let span = Span::new(base + start, base + cursor);
        let text = source[start..cursor].to_string();
        if kind == TokenKind::Invalid {
            errors.push(LexError {
                span,
                message: format!("unrecognized character {text:?}"),
            });
        }
        tokens.push(Token::new(kind, text, span, generation));
    }
    (tokens, errors)
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_spans_are_bytes() {
        let (stream, errors) = lex("let 变量 = 12;", 7);
        assert!(errors.is_empty());
        assert_eq!(stream.tokens[1].text, "变量");
        assert_eq!(stream.tokens[1].span, Span::new(4, 10));
        stream.validate_coverage("let 变量 = 12;").unwrap();
    }

    #[test]
    fn comments_are_not_tokens() {
        let (stream, _) = lex("a // x\n + b", 1);
        let kinds: Vec<_> = stream.tokens.iter().map(|token| token.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Identifier,
                TokenKind::Plus,
                TokenKind::Identifier,
                TokenKind::Eof
            ]
        );
    }
}
