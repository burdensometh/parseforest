use super::{Nonterminal, Symbol};
use crate::{stable_hash, TokenKind};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type RuleKey = u64;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Associativity {
    Left,
    Right,
    None,
}

impl Associativity {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    pub key: RuleKey,
    pub name: String,
    pub left: Nonterminal,
    pub right: Vec<Symbol>,
    pub precedence: u16,
    pub associativity: Associativity,
}

impl Rule {
    pub fn new(
        name: impl Into<String>,
        left: Nonterminal,
        right: Vec<Symbol>,
        precedence: u16,
        associativity: Associativity,
    ) -> Self {
        let name = name.into();
        let signature = format!(
            "{}:{}:{}:{}:{}",
            name,
            left.name(),
            right
                .iter()
                .map(|symbol| symbol.name())
                .collect::<Vec<_>>()
                .join(" "),
            precedence,
            associativity.name()
        );
        let key = stable_hash(&[signature.as_bytes()]);
        Self {
            key,
            name,
            left,
            right,
            precedence,
            associativity,
        }
    }

    pub fn signature(&self) -> String {
        format!(
            "{} -> {} [{} {}]",
            self.left.name(),
            self.right
                .iter()
                .map(|symbol| symbol.name())
                .collect::<Vec<_>>()
                .join(" "),
            self.precedence,
            self.associativity.name()
        )
    }
}

#[derive(Clone, Debug)]
pub struct Grammar {
    pub name: String,
    pub version: u32,
    pub rules: Vec<Rule>,
    pub start: Nonterminal,
    pub sync_tokens: BTreeSet<TokenKind>,
    pub display_names: BTreeMap<TokenKind, String>,
    index: BTreeMap<RuleKey, usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GrammarError {
    DuplicateRuleKey(RuleKey),
    MissingStartRule,
    UnknownRule(RuleKey),
    AmbiguousLegacyRule { index: usize, signature: String },
    MalformedSnapshot(String),
}

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateRuleKey(key) => write!(f, "duplicate rule key {key:016x}"),
            Self::MissingStartRule => f.write_str("grammar has no rule for its start symbol"),
            Self::UnknownRule(key) => write!(f, "unknown rule key {key:016x}"),
            Self::AmbiguousLegacyRule { index, signature } => {
                write!(
                    f,
                    "legacy rule {index} with signature {signature:?} has no unique mapping"
                )
            }
            Self::MalformedSnapshot(message) => write!(f, "malformed grammar snapshot: {message}"),
        }
    }
}

impl std::error::Error for GrammarError {}

impl Grammar {
    pub fn new(
        name: impl Into<String>,
        version: u32,
        start: Nonterminal,
        rules: Vec<Rule>,
        sync_tokens: BTreeSet<TokenKind>,
    ) -> Result<Self, GrammarError> {
        let mut index = BTreeMap::new();
        for (position, rule) in rules.iter().enumerate() {
            if index.insert(rule.key, position).is_some() {
                return Err(GrammarError::DuplicateRuleKey(rule.key));
            }
        }
        if !rules.iter().any(|rule| rule.left == start) {
            return Err(GrammarError::MissingStartRule);
        }
        let display_names = [
            TokenKind::Let,
            TokenKind::Identifier,
            TokenKind::Number,
            TokenKind::Equals,
            TokenKind::Plus,
            TokenKind::Minus,
            TokenKind::Star,
            TokenKind::Slash,
            TokenKind::LeftParen,
            TokenKind::RightParen,
            TokenKind::Comma,
            TokenKind::Semicolon,
            TokenKind::Eof,
        ]
        .into_iter()
        .map(|kind| (kind, kind.name().to_string()))
        .collect();
        Ok(Self {
            name: name.into(),
            version,
            rules,
            start,
            sync_tokens,
            display_names,
            index,
        })
    }

    pub fn rule(&self, key: RuleKey) -> Result<&Rule, GrammarError> {
        let position = self
            .index
            .get(&key)
            .copied()
            .ok_or(GrammarError::UnknownRule(key))?;
        Ok(&self.rules[position])
    }

    pub fn rule_named(&self, name: &str) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.name == name)
    }

    pub fn rules_for(&self, left: Nonterminal) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(move |rule| rule.left == left)
    }

    pub fn display_name(&self, kind: TokenKind) -> &str {
        self.display_names
            .get(&kind)
            .map(String::as_str)
            .unwrap_or_else(|| kind.name())
    }

    pub fn identity(&self) -> u64 {
        let mut encoded = format!("{}:{}:{}", self.name, self.version, self.start.name());
        for rule in &self.rules {
            encoded.push('|');
            encoded.push_str(&format!("{:016x}:{}", rule.key, rule.signature()));
        }
        stable_hash(&[encoded.as_bytes()])
    }

    pub fn operator_policy(&self, kind: TokenKind) -> Option<(u16, Associativity, RuleKey)> {
        let name = match kind {
            TokenKind::Plus => "expr.add",
            TokenKind::Minus => "expr.subtract",
            TokenKind::Star => "expr.multiply",
            TokenKind::Slash => "expr.divide",
            _ => return None,
        };
        let rule = self.rule_named(name)?;
        Some((rule.precedence, rule.associativity, rule.key))
    }
}
