use super::{Associativity, Grammar, GrammarError};
use crate::lexicon::TokenKind;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperatorCatalogEntry {
    pub token: TokenKind,
    pub precedence: u16,
    pub associativity: Associativity,
    pub display_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogError {
    MalformedLine { line: usize, message: String },
    DuplicateToken(TokenKind),
    UnknownOperator(String),
    InvalidPrecedence(String),
    InvalidAssociativity(String),
    Grammar(GrammarError),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedLine { line, message } => write!(f, "catalog line {line}: {message}"),
            Self::DuplicateToken(token) => {
                write!(f, "operator {} is defined more than once", token.name())
            }
            Self::UnknownOperator(value) => write!(f, "unknown operator {value:?}"),
            Self::InvalidPrecedence(value) => write!(f, "invalid precedence {value:?}"),
            Self::InvalidAssociativity(value) => write!(f, "invalid associativity {value:?}"),
            Self::Grammar(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<GrammarError> for CatalogError {
    fn from(value: GrammarError) -> Self {
        Self::Grammar(value)
    }
}

pub fn parse_operator_catalog(text: &str) -> Result<Vec<OperatorCatalogEntry>, CatalogError> {
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for (zero_line, raw) in text.lines().enumerate() {
        let line = zero_line + 1;
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let fields =
            split_fields(raw).map_err(|message| CatalogError::MalformedLine { line, message })?;
        if fields.len() != 4 || fields[0] != "operator" {
            return Err(CatalogError::MalformedLine {
                line,
                message: "expected: operator <symbol> <precedence> <left|right|none> [display]"
                    .into(),
            });
        }
        let (symbol, display) = fields[1]
            .split_once('=')
            .unwrap_or((&fields[1], &fields[1]));
        let token =
            operator_token(symbol).ok_or_else(|| CatalogError::UnknownOperator(symbol.into()))?;
        if !seen.insert(token) {
            return Err(CatalogError::DuplicateToken(token));
        }
        let precedence = fields[2]
            .parse::<u16>()
            .map_err(|_| CatalogError::InvalidPrecedence(fields[2].clone()))?;
        let associativity = match fields[3].as_str() {
            "left" => Associativity::Left,
            "right" => Associativity::Right,
            "none" => Associativity::None,
            value => return Err(CatalogError::InvalidAssociativity(value.into())),
        };
        rows.push(OperatorCatalogEntry {
            token,
            precedence,
            associativity,
            display_name: display.to_string(),
        });
    }
    rows.sort_by_key(|entry| entry.token);
    Ok(rows)
}

impl Grammar {
    pub fn apply_operator_catalog(
        &self,
        entries: &[OperatorCatalogEntry],
        next_version: u32,
    ) -> Result<Self, CatalogError> {
        let mut updated = self.clone();
        updated.version = next_version;
        let by_token: BTreeMap<_, _> = entries.iter().map(|entry| (entry.token, entry)).collect();
        for rule in &mut updated.rules {
            let token = match rule.name.as_str() {
                "expr.add" => Some(TokenKind::Plus),
                "expr.subtract" => Some(TokenKind::Minus),
                "expr.multiply" => Some(TokenKind::Star),
                "expr.divide" => Some(TokenKind::Slash),
                _ => None,
            };
            if let Some(entry) = token.and_then(|token| by_token.get(&token)) {
                rule.precedence = entry.precedence;
                rule.associativity = entry.associativity;
                updated
                    .display_names
                    .insert(entry.token, entry.display_name.clone());
            }
        }
        Grammar::new(
            updated.name,
            updated.version,
            updated.start,
            updated.rules,
            updated.sync_tokens,
        )
        .map_err(CatalogError::Grammar)
    }
}

fn operator_token(text: &str) -> Option<TokenKind> {
    match text {
        "+" => Some(TokenKind::Plus),
        "-" => Some(TokenKind::Minus),
        "*" => Some(TokenKind::Star),
        "/" => Some(TokenKind::Slash),
        _ => None,
    }
}

fn split_fields(text: &str) -> Result<Vec<String>, String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ch if ch.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    fields.push(std::mem::take(&mut current));
                }
            }
            ch => current.push(ch),
        }
    }
    if quoted {
        return Err("unterminated quoted field".into());
    }
    if escaped {
        return Err("trailing escape".into());
    }
    if !current.is_empty() {
        fields.push(current);
    }
    Ok(fields)
}
