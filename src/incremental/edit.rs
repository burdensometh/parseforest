use crate::lexicon::Span;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

impl Edit {
    pub fn new(start: usize, end: usize, replacement: impl Into<String>) -> Self {
        Self {
            start,
            end,
            replacement: replacement.into(),
        }
    }

    pub const fn old_span(&self) -> Span {
        Span::new(self.start, self.end)
    }

    pub fn new_span(&self) -> Span {
        Span::new(self.start, self.start + self.replacement.len())
    }

    pub fn delta(&self) -> isize {
        self.replacement.len() as isize - self.end.saturating_sub(self.start) as isize
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditError {
    ReversedRange {
        start: usize,
        end: usize,
    },
    OutOfBounds {
        end: usize,
        source_len: usize,
    },
    NotCharBoundary {
        offset: usize,
    },
    OverlappingBatch {
        previous_end: usize,
        next_start: usize,
    },
    StaleRevision {
        expected: u64,
        actual: u64,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReversedRange { start, end } => {
                write!(f, "edit range {start}..{end} is reversed")
            }
            Self::OutOfBounds { end, source_len } => {
                write!(f, "edit end {end} exceeds source length {source_len}")
            }
            Self::NotCharBoundary { offset } => {
                write!(f, "edit offset {offset} splits a UTF-8 code point")
            }
            Self::OverlappingBatch {
                previous_end,
                next_start,
            } => write!(f, "batch edits overlap at {previous_end} and {next_start}"),
            Self::StaleRevision { expected, actual } => write!(
                f,
                "edit expected revision {expected}, current revision is {actual}"
            ),
        }
    }
}

impl std::error::Error for EditError {}

pub fn apply_to_source(source: &str, edit: &Edit) -> Result<String, EditError> {
    validate(source, edit)?;
    let mut output = String::with_capacity(source.len().saturating_add_signed(edit.delta()));
    output.push_str(&source[..edit.start]);
    output.push_str(&edit.replacement);
    output.push_str(&source[edit.end..]);
    Ok(output)
}

pub fn apply_batch_to_source(source: &str, edits: &[Edit]) -> Result<String, EditError> {
    let mut ordered = edits.to_vec();
    ordered.sort_by_key(|edit| (edit.start, edit.end));
    let mut previous_end = 0;
    for edit in &ordered {
        validate(source, edit)?;
        if edit.start < previous_end {
            return Err(EditError::OverlappingBatch {
                previous_end,
                next_start: edit.start,
            });
        }
        previous_end = edit.end;
    }
    let mut output = String::new();
    let mut cursor = 0;
    for edit in &ordered {
        output.push_str(&source[cursor..edit.start]);
        output.push_str(&edit.replacement);
        cursor = edit.end;
    }
    output.push_str(&source[cursor..]);
    Ok(output)
}

fn validate(source: &str, edit: &Edit) -> Result<(), EditError> {
    if edit.start > edit.end {
        return Err(EditError::ReversedRange {
            start: edit.start,
            end: edit.end,
        });
    }
    if edit.end > source.len() {
        return Err(EditError::OutOfBounds {
            end: edit.end,
            source_len: source.len(),
        });
    }
    if !source.is_char_boundary(edit.start) {
        return Err(EditError::NotCharBoundary { offset: edit.start });
    }
    if !source.is_char_boundary(edit.end) {
        return Err(EditError::NotCharBoundary { offset: edit.end });
    }
    Ok(())
}
