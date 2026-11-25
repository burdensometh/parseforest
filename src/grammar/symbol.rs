use crate::lexicon::TokenKind;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Nonterminal {
    Document,
    Statement,
    LetStatement,
    ExpressionStatement,
    Expression,
    Primary,
    ArgumentList,
}

impl Nonterminal {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Statement => "Statement",
            Self::LetStatement => "LetStatement",
            Self::ExpressionStatement => "ExpressionStatement",
            Self::Expression => "Expression",
            Self::Primary => "Primary",
            Self::ArgumentList => "ArgumentList",
        }
    }
}

impl fmt::Display for Nonterminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Symbol {
    Terminal(TokenKind),
    Nonterminal(Nonterminal),
}

impl Symbol {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Terminal(kind) => kind.name(),
            Self::Nonterminal(kind) => kind.name(),
        }
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
