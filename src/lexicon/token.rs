use std::fmt;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn empty(at: usize) -> Self {
        Self { start: at, end: at }
    }

    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub const fn contains(self, offset: usize) -> bool {
        self.start <= offset && offset < self.end
    }

    pub const fn intersects(self, other: Span) -> bool {
        self.start < other.end && other.start < self.end
    }

    pub const fn covers(self, other: Span) -> bool {
        self.start <= other.start && self.end >= other.end
    }

    pub fn shifted(self, delta: isize) -> Option<Self> {
        let start = self.start.checked_add_signed(delta)?;
        let end = self.end.checked_add_signed(delta)?;
        Some(Self::new(start, end))
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TokenKind {
    Let,
    Identifier,
    Number,
    Equals,
    Plus,
    Minus,
    Star,
    Slash,
    LeftParen,
    RightParen,
    Comma,
    Semicolon,
    Invalid,
    Eof,
}

impl TokenKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Let => "let",
            Self::Identifier => "identifier",
            Self::Number => "number",
            Self::Equals => "=",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Star => "*",
            Self::Slash => "/",
            Self::LeftParen => "(",
            Self::RightParen => ")",
            Self::Comma => ",",
            Self::Semicolon => ";",
            Self::Invalid => "invalid character",
            Self::Eof => "end of input",
        }
    }

    pub const fn is_operator(self) -> bool {
        matches!(self, Self::Plus | Self::Minus | Self::Star | Self::Slash)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "let" => Some(Self::Let),
            "identifier" => Some(Self::Identifier),
            "number" => Some(Self::Number),
            "=" => Some(Self::Equals),
            "+" => Some(Self::Plus),
            "-" => Some(Self::Minus),
            "*" => Some(Self::Star),
            "/" => Some(Self::Slash),
            "(" => Some(Self::LeftParen),
            ")" => Some(Self::RightParen),
            "," => Some(Self::Comma),
            ";" => Some(Self::Semicolon),
            "invalid character" => Some(Self::Invalid),
            "end of input" => Some(Self::Eof),
            _ => None,
        }
    }

    pub const fn is_trivia_boundary(self) -> bool {
        matches!(
            self,
            Self::Semicolon | Self::LeftParen | Self::RightParen | Self::Comma
        )
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
    pub span: Span,
    pub generation: u64,
    pub synthetic: bool,
}

impl Token {
    pub fn new(kind: TokenKind, text: impl Into<String>, span: Span, generation: u64) -> Self {
        Self {
            kind,
            text: text.into(),
            span,
            generation,
            synthetic: false,
        }
    }

    pub fn synthetic(kind: TokenKind, at: usize, generation: u64) -> Self {
        Self {
            kind,
            text: String::new(),
            span: Span::empty(at),
            generation,
            synthetic: true,
        }
    }

    pub fn signature(&self) -> String {
        format!("{}:{}:{}", self.kind.name(), self.text, self.synthetic)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenStream {
    pub source_len: usize,
    pub generation: u64,
    pub tokens: Vec<Token>,
}

impl TokenStream {
    pub fn new(source_len: usize, generation: u64, tokens: Vec<Token>) -> Self {
        Self {
            source_len,
            generation,
            tokens,
        }
    }

    pub fn len_without_eof(&self) -> usize {
        self.tokens
            .iter()
            .take_while(|token| token.kind != TokenKind::Eof)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.len_without_eof() == 0
    }

    pub fn eof(&self) -> &Token {
        self.tokens
            .last()
            .expect("a token stream always ends with EOF")
    }

    pub fn token_index_at_or_after(&self, byte: usize) -> usize {
        self.tokens
            .partition_point(|token| token.kind != TokenKind::Eof && token.span.end <= byte)
    }

    pub fn token_index_covering(&self, byte: usize) -> Option<usize> {
        let index = self.token_index_at_or_after(byte);
        self.tokens
            .get(index)
            .filter(|token| token.span.contains(byte))
            .map(|_| index)
    }

    pub fn validate_coverage(&self, source: &str) -> Result<(), String> {
        if self.source_len != source.len() {
            return Err(format!(
                "stream length {} differs from source length {}",
                self.source_len,
                source.len()
            ));
        }
        if self.tokens.last().map(|token| token.kind) != Some(TokenKind::Eof) {
            return Err("stream is missing EOF".into());
        }
        let mut previous_end = 0;
        for token in &self.tokens {
            if token.span.start > token.span.end || token.span.end > source.len() {
                return Err(format!("invalid token span {}", token.span));
            }
            if token.kind != TokenKind::Eof && token.span.start < previous_end {
                return Err(format!("overlapping token at {}", token.span));
            }
            if !source.is_char_boundary(token.span.start)
                || !source.is_char_boundary(token.span.end)
            {
                return Err(format!("token {} is not on UTF-8 boundaries", token.span));
            }
            previous_end = previous_end.max(token.span.end);
        }
        Ok(())
    }
}
