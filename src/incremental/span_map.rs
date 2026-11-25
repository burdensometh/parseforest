use crate::lexicon::Span;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanMap {
    pub old_span: Span,
    pub new_span: Span,
    pub delta: isize,
}

impl SpanMap {
    pub fn new(old_span: Span, replacement_len: usize) -> Self {
        let new_span = Span::new(old_span.start, old_span.start + replacement_len);
        let delta = replacement_len as isize - old_span.len() as isize;
        Self {
            old_span,
            new_span,
            delta,
        }
    }

    pub fn map_offset(&self, old: usize, bias_right: bool) -> Option<usize> {
        if old < self.old_span.start {
            Some(old)
        } else if old > self.old_span.end || old == self.old_span.end {
            old.checked_add_signed(self.delta)
        } else if old == self.old_span.start {
            Some(if bias_right {
                self.new_span.end
            } else {
                self.new_span.start
            })
        } else {
            None
        }
    }

    pub fn map_span(&self, old: Span) -> Option<Span> {
        if old.intersects(self.old_span) && !old.is_empty() {
            return None;
        }
        let start = self.map_offset(old.start, false)?;
        let end = self.map_offset(old.end, true)?;
        Some(Span::new(start, end))
    }

    pub fn unchanged(&self, old: Span) -> bool {
        !old.intersects(self.old_span) && !self.old_span.covers(old)
    }
}
