//! ParseForest is a small, dependency-free parsing engine used to exercise
//! incremental syntax, ambiguity preservation, recovery, and stable queries.

pub mod diagnostics;
pub mod forest;
pub mod grammar;
pub mod incremental;
pub mod lexicon;
pub mod parser;
pub mod protocol;
pub mod version;

pub use diagnostics::{
    audit_diagnostic_lifecycle, build_diagnostic_ledger, compute_diagnostic_lifecycle,
    diagnostic_identity, identity_registry, lifecycle_semantic_key, reconcile_diagnostic_lifecycle,
    span_touches_edit, Diagnostic, DiagnosticAssociation, DiagnosticCode, DiagnosticId,
    DiagnosticLedger, DiagnosticLedgerArchive, DiagnosticLedgerCursor, DiagnosticLedgerError,
    DiagnosticLedgerPage, DiagnosticLifecycleCursor, DiagnosticLifecycleError,
    DiagnosticLifecycleLedger, DiagnosticLifecyclePage, DiagnosticLifecycleRow,
    DiagnosticOccurrence, LifecycleAudit, LifecycleCounts, LifecycleKind, LifecycleViolation,
    RecoveryAction, Severity,
};
pub use forest::{ChoicePolicy, Forest, Node, NodeId, NodeKind, PackedFamily};
pub use grammar::{Associativity, Grammar, GrammarError, Rule, RuleKey, Symbol};
pub use incremental::{Edit, EditError, Engine, Revision, RevisionStats};
pub use lexicon::{LexError, Token, TokenKind, TokenStream};
pub use parser::{ParseOutcome, ParseStatus};

/// A stable, deterministic 64-bit hash. It is deliberately not a security
/// primitive; it is used for content identities that must agree across runs.
pub fn stable_hash(parts: &[&[u8]]) -> u64 {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET;
    for part in parts {
        for byte in *part {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(TABLE[(byte >> 4) as usize] as char);
        out.push(TABLE[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    if text.len() % 2 != 0 {
        return Err("hex input has an odd length".into());
    }
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks_exact(2) {
        let high = digit(pair[0]).ok_or_else(|| "invalid hex digit".to_string())?;
        let low = digit(pair[1]).ok_or_else(|| "invalid hex digit".to_string())?;
        out.push((high << 4) | low);
    }
    Ok(out)
}
