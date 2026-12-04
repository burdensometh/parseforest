use crate::forest::{IdRemap, NodeId};
use crate::lexicon::{Span, TokenKind};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

impl Severity {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticCode {
    InvalidCharacter,
    MissingExpression,
    MissingIdentifier,
    MissingEquals,
    MissingRightParen,
    MissingSemicolon,
    UnexpectedToken,
    EmptyArgument,
    UnclosedCall,
    SnapshotRejected,
}

impl DiagnosticCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidCharacter => "PF1001",
            Self::MissingExpression => "PF2001",
            Self::MissingIdentifier => "PF2002",
            Self::MissingEquals => "PF2003",
            Self::MissingRightParen => "PF2004",
            Self::MissingSemicolon => "PF2005",
            Self::UnexpectedToken => "PF2006",
            Self::EmptyArgument => "PF2007",
            Self::UnclosedCall => "PF2008",
            Self::SnapshotRejected => "PF3001",
        }
    }
}

impl fmt::Display for DiagnosticCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecoveryAction {
    None,
    Insert { kind: TokenKind, at: usize },
    Skip { span: Span },
    ResumeAt { token_index: usize },
}

impl RecoveryAction {
    pub fn describe(&self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Insert { kind, at } => format!("insert:{}@{}", kind.name(), at),
            Self::Skip { span } => format!("skip:{span}"),
            Self::ResumeAt { token_index } => format!("resume-token:{token_index}"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub code: DiagnosticCode,
    pub severity: Severity,
    pub span: Span,
    pub message: String,
    pub expected: Vec<TokenKind>,
    pub action: RecoveryAction,
    pub related_root: Option<NodeId>,
    pub revision: u64,
}

impl Diagnostic {
    pub fn error(
        code: DiagnosticCode,
        span: Span,
        message: impl Into<String>,
        revision: u64,
    ) -> Self {
        Self {
            code,
            severity: Severity::Error,
            span,
            message: message.into(),
            expected: Vec::new(),
            action: RecoveryAction::None,
            related_root: None,
            revision,
        }
    }

    pub fn with_expected(mut self, mut expected: Vec<TokenKind>) -> Self {
        expected.sort();
        expected.dedup();
        self.expected = expected;
        self
    }

    pub fn with_action(mut self, action: RecoveryAction) -> Self {
        self.action = action;
        self
    }

    pub fn with_root(mut self, root: NodeId) -> Self {
        self.related_root = Some(root);
        self
    }

    /// Move the associated forest root through a rebind remap so a diagnostic
    /// never keeps pointing at a superseded node id.
    pub fn rebind_root(&mut self, remap: &IdRemap) {
        if let Some(root) = self.related_root {
            self.related_root = Some(remap.resolve(root));
        }
    }

    pub fn semantic_key(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.code.as_str(),
            self.span.start,
            self.span.end,
            self.expected
                .iter()
                .map(|kind| kind.name())
                .collect::<Vec<_>>()
                .join(","),
            self.action.describe()
        )
    }
}

/// Rewrite every `related_root` association in place through a rebind remap.
/// Diagnostic semantic keys (code/span/expectation/action) are unaffected by
/// node identity rebinding.
pub fn remap_diagnostics(diagnostics: &mut [Diagnostic], remap: &IdRemap) {
    for diagnostic in diagnostics {
        diagnostic.rebind_root(remap);
    }
}
