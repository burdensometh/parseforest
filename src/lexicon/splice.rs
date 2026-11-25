use super::{lex_from, safe_relex_window, Span, Token, TokenKind, TokenStream};
use crate::incremental::Edit;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SpliceError {
    SourceLength { stream: usize, source: usize },
    EditBounds,
    EditBoundary(usize),
    NewSourceMismatch,
    ShiftOverflow,
    Coverage(String),
}

impl fmt::Display for SpliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceLength { stream, source } => write!(
                f,
                "token stream length {stream} differs from source length {source}"
            ),
            Self::EditBounds => f.write_str("edit is outside the old source"),
            Self::EditBoundary(offset) => write!(f, "edit offset {offset} is not a UTF-8 boundary"),
            Self::NewSourceMismatch => {
                f.write_str("new source is not the result of the supplied edit")
            }
            Self::ShiftOverflow => f.write_str("a suffix token span cannot be shifted"),
            Self::Coverage(message) => write!(f, "spliced stream is invalid: {message}"),
        }
    }
}

impl std::error::Error for SpliceError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpliceResult {
    pub stream: TokenStream,
    pub old_window: Span,
    pub new_window: Span,
    pub reused_prefix: usize,
    pub reused_suffix: usize,
    pub rescanned: usize,
    pub lexical_errors: Vec<super::LexError>,
}

pub fn splice_relex(
    old_stream: &TokenStream,
    old_source: &str,
    new_source: &str,
    edit: &Edit,
    generation: u64,
) -> Result<SpliceResult, SpliceError> {
    if old_stream.source_len != old_source.len() {
        return Err(SpliceError::SourceLength {
            stream: old_stream.source_len,
            source: old_source.len(),
        });
    }
    if edit.start > edit.end || edit.end > old_source.len() {
        return Err(SpliceError::EditBounds);
    }
    for offset in [edit.start, edit.end] {
        if !old_source.is_char_boundary(offset) {
            return Err(SpliceError::EditBoundary(offset));
        }
    }
    let mut expected = String::with_capacity(old_source.len().saturating_add_signed(edit.delta()));
    expected.push_str(&old_source[..edit.start]);
    expected.push_str(&edit.replacement);
    expected.push_str(&old_source[edit.end..]);
    if expected != new_source {
        return Err(SpliceError::NewSourceMismatch);
    }

    let window = safe_relex_window(old_stream, edit.old_span());
    let new_window_end = window
        .old_span
        .end
        .checked_add_signed(edit.delta())
        .ok_or(SpliceError::ShiftOverflow)?;
    let new_window = Span::new(window.old_span.start, new_window_end);
    if !new_source.is_char_boundary(new_window.start)
        || !new_source.is_char_boundary(new_window.end)
    {
        return Err(SpliceError::EditBoundary(
            if !new_source.is_char_boundary(new_window.start) {
                new_window.start
            } else {
                new_window.end
            },
        ));
    }

    let old_count = old_stream.len_without_eof();
    let mut tokens = Vec::new();
    for token in old_stream.tokens[..window.first_token].iter().cloned() {
        tokens.push(Token {
            generation,
            ..token
        });
    }
    let (rescanned_tokens, lexical_errors) = lex_from(
        &new_source[new_window.start..new_window.end],
        new_window.start,
        generation,
    );
    let rescanned = rescanned_tokens.len();
    tokens.extend(rescanned_tokens);
    let mut reused_suffix = 0;
    for token in old_stream.tokens[window.past_last_token..old_count]
        .iter()
        .cloned()
    {
        let span = token
            .span
            .shifted(edit.delta())
            .ok_or(SpliceError::ShiftOverflow)?;
        tokens.push(Token {
            span,
            generation,
            ..token
        });
        reused_suffix += 1;
    }
    tokens.push(Token::new(
        TokenKind::Eof,
        "",
        Span::empty(new_source.len()),
        generation,
    ));
    let stream = TokenStream::new(new_source.len(), generation, tokens);
    stream
        .validate_coverage(new_source)
        .map_err(SpliceError::Coverage)?;
    Ok(SpliceResult {
        stream,
        old_window: window.old_span,
        new_window,
        reused_prefix: window.first_token,
        reused_suffix,
        rescanned,
        lexical_errors,
    })
}
