mod aggregate;
mod diagnostic;
pub mod ledger;
pub mod lifecycle;
mod reconcile;
mod recovery;
mod render;

/// Path alias: `parseforest::diagnostics::lifecycle_ledger::*`.
pub mod lifecycle_ledger {
    pub use super::lifecycle::*;
}

/// Path alias: `parseforest::diagnostics::diagnostic_ledger::*`.
pub mod diagnostic_ledger {
    pub use super::lifecycle::*;
}

pub use diagnostic::{Diagnostic, DiagnosticCode, RecoveryAction, Severity};
pub use ledger::*;
pub use lifecycle::{
    audit_diagnostic_lifecycle, build_diagnostic_ledger, canonical_occurrence_key,
    compute_diagnostic_lifecycle, diagnostic_identity, identity_registry, lifecycle_semantic_key,
    reconcile_diagnostic_lifecycle, render_row_wire, span_touches_edit, DiagnosticAssociation,
    DiagnosticId, DiagnosticLedger, DiagnosticLedgerArchive, DiagnosticLedgerCursor,
    DiagnosticLedgerEntry, DiagnosticLedgerError, DiagnosticLedgerPage, DiagnosticLedgerRecord,
    DiagnosticLifecycleBook, DiagnosticLifecycleCursor, DiagnosticLifecycleDisposition,
    DiagnosticLifecycleError, DiagnosticLifecycleLedger, DiagnosticLifecyclePage,
    DiagnosticLifecycleRow, LifecycleAudit, LifecycleCounts, LifecycleEntry, LifecycleKind,
    LifecycleViolation,
};
pub use reconcile::{reconcile_diagnostics, DiagnosticDisposition};
pub use recovery::{expected_at, recover_statement_boundary, RecoveryPlan};
pub use render::{render_diagnostic, DiagnosticFrame, RenderedDiagnostic};

pub use aggregate::{DiagnosticGroup, DiagnosticSummary};
