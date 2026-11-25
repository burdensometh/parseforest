use super::Span;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinePosition {
    pub line: usize,
    pub utf8_column: usize,
    pub utf16_column: usize,
    pub byte: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LineRange {
    pub start: LinePosition,
    pub end: LinePosition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineIndex {
    source_len: usize,
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(source: &str) -> Self {
        let mut starts = vec![0];
        for (byte, ch) in source.char_indices() {
            if ch == '\n' {
                starts.push(byte + 1);
            }
        }
        Self {
            source_len: source.len(),
            starts,
        }
    }

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }
    pub fn source_len(&self) -> usize {
        self.source_len
    }

    pub fn line_start(&self, line: usize) -> Option<usize> {
        self.starts.get(line).copied()
    }

    pub fn line_end(&self, source: &str, line: usize) -> Option<usize> {
        if source.len() != self.source_len || line >= self.starts.len() {
            return None;
        }
        let raw_end = self
            .starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.source_len);
        let mut end = raw_end;
        if end > self.starts[line] && source.as_bytes().get(end - 1) == Some(&b'\n') {
            end -= 1;
            if end > self.starts[line] && source.as_bytes().get(end - 1) == Some(&b'\r') {
                end -= 1;
            }
        }
        Some(end)
    }

    pub fn position(&self, source: &str, byte: usize) -> Option<LinePosition> {
        if source.len() != self.source_len
            || byte > self.source_len
            || !source.is_char_boundary(byte)
        {
            return None;
        }
        let line = self
            .starts
            .partition_point(|start| *start <= byte)
            .saturating_sub(1);
        let line_start = self.starts[line];
        let prefix = &source[line_start..byte];
        Some(LinePosition {
            line,
            utf8_column: prefix.chars().count(),
            utf16_column: prefix.encode_utf16().count(),
            byte,
        })
    }

    pub fn range(&self, source: &str, span: Span) -> Option<LineRange> {
        if span.start > span.end {
            return None;
        }
        Some(LineRange {
            start: self.position(source, span.start)?,
            end: self.position(source, span.end)?,
        })
    }

    pub fn byte_at_utf16(&self, source: &str, line: usize, utf16_column: usize) -> Option<usize> {
        let start = self.line_start(line)?;
        let end = self.line_end(source, line)?;
        let mut units = 0;
        for (relative, ch) in source[start..end].char_indices() {
            if units == utf16_column {
                return Some(start + relative);
            }
            let width = ch.len_utf16();
            if units + width > utf16_column {
                return None;
            }
            units += width;
        }
        if units == utf16_column {
            Some(end)
        } else {
            None
        }
    }

    pub fn lines_for_span(&self, span: Span) -> std::ops::RangeInclusive<usize> {
        let start = self
            .starts
            .partition_point(|value| *value <= span.start)
            .saturating_sub(1);
        let end = self
            .starts
            .partition_point(|value| *value <= span.end)
            .saturating_sub(1);
        start..=end
    }
}
