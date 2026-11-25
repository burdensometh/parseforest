use super::{Span, TokenKind, TokenStream};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelexWindow {
    pub old_span: Span,
    pub first_token: usize,
    pub past_last_token: usize,
}

pub fn safe_relex_window(stream: &TokenStream, edit: Span) -> RelexWindow {
    let count = stream.len_without_eof();
    if count == 0 {
        return RelexWindow {
            old_span: Span::new(0, stream.source_len),
            first_token: 0,
            past_last_token: 0,
        };
    }
    let mut first = stream.token_index_at_or_after(edit.start).min(count);
    if first > 0 {
        first -= 1;
    }
    while first > 0 {
        let previous = &stream.tokens[first - 1];
        if previous.kind.is_trivia_boundary() || previous.kind == TokenKind::Let {
            break;
        }
        first -= 1;
    }
    let mut last = stream.token_index_at_or_after(edit.end).min(count);
    if last < count {
        last += 1;
    }
    while last < count {
        let token = &stream.tokens[last];
        last += 1;
        if token.kind.is_trivia_boundary() || token.kind == TokenKind::Let {
            break;
        }
    }
    let start = stream
        .tokens
        .get(first)
        .map(|token| token.span.start)
        .unwrap_or(edit.start);
    let end = if last == 0 {
        start
    } else {
        stream
            .tokens
            .get(last - 1)
            .map(|token| token.span.end)
            .unwrap_or(stream.source_len)
    };
    RelexWindow {
        old_span: Span::new(start, end),
        first_token: first,
        past_last_token: last,
    }
}
