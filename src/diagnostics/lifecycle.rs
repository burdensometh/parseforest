//! Diagnostic lifecycle ledger.
//!
//! Every edit replaces the engine's diagnostic set wholesale.  This module
//! turns that replacement into an immutable *lifecycle account book*: each
//! diagnostic thread carries a stable [`DiagnosticId`], and one
//! [`DiagnosticLifecycleLedger`] records how the threads of one revision pair
//! with the threads of the next revision.
//!
//! The rules implemented here are the contract of the ledger:
//!
//! 1. A previous diagnostic whose byte span touches the edited region
//!    (`Span::intersects` plus boundary-covering point spans) is forcibly
//!    [`LifecycleKind::Invalidated`]; its identity never continues.
//! 2. Diagnostics outside the edited region are mapped through the edit's
//!    [`SpanMap`].  An unchanged mapped span continues as
//!    [`LifecycleKind::Preserved`]; a moved span continues as
//!    [`LifecycleKind::Shifted`] with the *same* identity.
//! 3. A same-code positional counterpart whose span-independent semantics
//!    changed (message, expected tokens, or recovery shape) is linked as
//!    [`LifecycleKind::Reidentified`]: the old thread closes and the new
//!    manifestation receives a fresh identity.
//! 4. Old threads without a successor are [`LifecycleKind::Fixed`] (the
//!    problem disappeared); new diagnostics without an old thread are
//!    [`LifecycleKind::Born`] (regenerated problems).
//!
//! A ledger is owned, cloned data and never mutated after publication.
//! Pagination walks a fixed ledger with a revision-pinned
//! [`DiagnosticLedgerCursor`]; later engine edits publish *new* ledgers and
//! cannot rewrite one already handed out.  [`DiagnosticLedgerArchive`] keeps
//! every published period so cursors from older ledgers keep resolving.

use super::{Diagnostic, DiagnosticCode, DiagnosticDisposition};
use crate::forest::NodeId;
use crate::incremental::SpanMap;
use crate::lexicon::Span;
use crate::stable_hash;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Stable identity of a diagnostic lifecycle thread (a deterministic 64-bit
/// content hash, mirroring [`crate::forest::NodeId`]).
pub type DiagnosticId = u64;

/// Outcome of one diagnostic thread across a single edit transition.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LifecycleKind {
    /// Outside the edit region; the mapped span equals the original span and
    /// the semantics are unchanged.  The identity continues.
    Preserved,
    /// Outside the edit region; the span maps to a new byte range and the
    /// semantics are unchanged.  The identity continues.
    Shifted,
    /// The old span touches the edit region.  The thread is force-closed and
    /// is never linked to a successor.
    Invalidated,
    /// Outside the edit region and mappable, but no counterpart exists in the
    /// new revision: the problem was fixed (or removed by a parse-level
    /// consequence of the edit).
    Fixed,
    /// A positional same-code counterpart exists but its semantics changed.
    /// The old identity closes; the new manifestation gets a fresh identity.
    Reidentified,
    /// A diagnostic in the new revision with no old thread: a newly born
    /// (regenerated) identity.
    Born,
}

impl LifecycleKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Preserved => "preserved",
            Self::Shifted => "shifted",
            Self::Invalidated => "invalidated",
            Self::Fixed => "fixed",
            Self::Reidentified => "reidentified",
            Self::Born => "born",
        }
    }

    /// True when the row carries the same identity on both sides.
    pub const fn continues(self) -> bool {
        matches!(self, Self::Preserved | Self::Shifted)
    }

    /// True when the old thread is closed by this transition.
    pub const fn closes_old(self) -> bool {
        matches!(self, Self::Invalidated | Self::Fixed | Self::Reidentified)
    }

    /// True when the row introduces a brand-new identity.
    pub const fn births_new(self) -> bool {
        matches!(self, Self::Born | Self::Reidentified)
    }

    /// The legacy [`DiagnosticDisposition`] view of the old-side mapping.
    pub const fn mapping_disposition(self) -> Option<DiagnosticDisposition> {
        match self {
            Self::Preserved => Some(DiagnosticDisposition::Preserved),
            Self::Shifted => Some(DiagnosticDisposition::Shifted),
            Self::Invalidated => Some(DiagnosticDisposition::Invalidated),
            Self::Fixed | Self::Reidentified => None,
            Self::Born => None,
        }
    }
}

impl fmt::Display for LifecycleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One revision's manifestation of a lifecycle thread.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticOccurrence {
    /// The thread identity used on this side.  For a continued thread this is
    /// the original id carried across the transition; for a born or
    /// reidentified side it is the fresh content identity.
    pub identity: DiagnosticId,
    pub diagnostic: Diagnostic,
}

impl DiagnosticOccurrence {
    pub fn new(identity: DiagnosticId, diagnostic: Diagnostic) -> Self {
        Self {
            identity,
            diagnostic,
        }
    }
    pub fn revision(&self) -> u64 {
        self.diagnostic.revision
    }
    pub fn span(&self) -> Span {
        self.diagnostic.span
    }
    pub fn code(&self) -> DiagnosticCode {
        self.diagnostic.code
    }
    pub fn related_root(&self) -> Option<NodeId> {
        self.diagnostic.related_root
    }
}

/// Counts of ledger rows by lifecycle kind.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LifecycleCounts {
    pub rows: usize,
    pub preserved: usize,
    pub shifted: usize,
    pub invalidated: usize,
    pub fixed: usize,
    pub reidentified: usize,
    pub born: usize,
}

impl LifecycleCounts {
    pub fn continued(&self) -> usize {
        self.preserved + self.shifted
    }
    pub fn closed(&self) -> usize {
        self.invalidated + self.fixed + self.reidentified
    }
    pub fn newborn(&self) -> usize {
        self.born + self.reidentified
    }
}

/// A compact old-to-new association view of a two-sided ledger row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticAssociation {
    pub row_id: DiagnosticId,
    pub kind: LifecycleKind,
    pub old_id: DiagnosticId,
    pub new_id: DiagnosticId,
    pub from_revision: u64,
    pub to_revision: u64,
    pub old_code: DiagnosticCode,
    pub new_code: DiagnosticCode,
    pub old_span: Span,
    pub new_span: Span,
    pub related_partial_root: Option<NodeId>,
}

/// One account row of the lifecycle ledger: a thread and its fate across the
/// transition, with the full old/new manifestations and the explicit identity
/// link.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticLifecycleRow {
    /// Canonical row identity used as the pagination anchor.  For rows with an
    /// old side this is the old thread id; for [`LifecycleKind::Born`] rows it
    /// is the fresh identity.
    pub id: DiagnosticId,
    pub kind: LifecycleKind,
    /// Legacy mapping disposition of the old side, when the span map applied.
    pub disposition: Option<DiagnosticDisposition>,
    pub from_revision: u64,
    pub to_revision: u64,
    /// The edited region in old-source coordinates.
    pub edit_span: Span,
    /// Old-side thread identity (`None` for born rows).
    pub old_id: Option<DiagnosticId>,
    /// New-side thread identity (`None` for invalidated/fixed closures).
    pub new_id: Option<DiagnosticId>,
    pub old: Option<DiagnosticOccurrence>,
    pub new: Option<DiagnosticOccurrence>,
    /// The old span projected through the edit map, when mapping was attempted.
    pub mapped_span: Option<Span>,
    /// The associated partial root (new revision preferred, then old).
    pub related_partial_root: Option<NodeId>,
    /// Span-independent semantic key of the row's primary thread.
    pub semantic_key: String,
}

impl DiagnosticLifecycleRow {
    /// Build the compact old-to-new association, if the row has both sides.
    pub fn association(&self) -> Option<DiagnosticAssociation> {
        let old = self.old.as_ref()?;
        let new = self.new.as_ref()?;
        Some(DiagnosticAssociation {
            row_id: self.id,
            kind: self.kind,
            old_id: self.old_id.unwrap_or(old.identity),
            new_id: self.new_id.unwrap_or(new.identity),
            from_revision: self.from_revision,
            to_revision: self.to_revision,
            old_code: old.code(),
            new_code: new.code(),
            old_span: old.span(),
            new_span: new.span(),
            related_partial_root: self.related_partial_root,
        })
    }

    pub fn has_both_sides(&self) -> bool {
        self.old.is_some() && self.new.is_some()
    }
}

/// An immutable, content-addressed lifecycle ledger for one edit transition
/// (or the initial publication at a revision).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticLifecycleLedger {
    /// Deterministic content digest of the whole ledger; also its identity.
    pub ledger_id: u64,
    pub from_revision: u64,
    pub to_revision: u64,
    pub edit_span: Span,
    pub delta: isize,
    /// Rows sorted by [`DiagnosticId`] so pagination cursors can binary-search.
    pub rows: Vec<DiagnosticLifecycleRow>,
    pub counts: LifecycleCounts,
}

/// Convenience alias matching the task's "diagnostic ledger" wording.
pub type DiagnosticLedger = DiagnosticLifecycleLedger;
/// Alias for a ledger row/entry.
pub type DiagnosticLedgerEntry = DiagnosticLifecycleRow;
/// Alias for a ledger row/record.
pub type DiagnosticLedgerRecord = DiagnosticLifecycleRow;
/// Alias for a ledger row.
pub type LifecycleEntry = DiagnosticLifecycleRow;
/// Alias for the lifecycle kind/disposition enum.
pub type DiagnosticLifecycleDisposition = LifecycleKind;

impl DiagnosticLifecycleLedger {
    /// Build the ledger for the transition `from_revision -> to_revision`
    /// described by `map`, pairing `previous` diagnostics with `current`.
    pub fn reconcile(
        from_revision: u64,
        to_revision: u64,
        map: &SpanMap,
        previous: &[Diagnostic],
        current: &[Diagnostic],
    ) -> Self {
        build_ledger(from_revision, to_revision, map, previous, current, None)
    }

    /// Alias for [`DiagnosticLifecycleLedger::reconcile`] with the common
    /// constructor name.
    pub fn new(
        from_revision: u64,
        to_revision: u64,
        map: &SpanMap,
        previous: &[Diagnostic],
        current: &[Diagnostic],
    ) -> Self {
        Self::reconcile(from_revision, to_revision, map, previous, current)
    }

    /// Build a transition ledger with the revision numbers inferred from the
    /// diagnostic revisions (`previous` carries `from`, `current` carries
    /// `to`).  This mirrors the [`crate::incremental::compute_reuse`]
    /// three-argument shape.
    pub fn from_diagnostics(
        map: &SpanMap,
        previous: &[Diagnostic],
        current: &[Diagnostic],
    ) -> Self {
        let from = previous
            .iter()
            .map(|diagnostic| diagnostic.revision)
            .max()
            .or_else(|| current.iter().map(|diagnostic| diagnostic.revision).max())
            .unwrap_or(0);
        let to = current
            .iter()
            .map(|diagnostic| diagnostic.revision)
            .max()
            .unwrap_or(from + 1);
        Self::reconcile(from, to, map, previous, current)
    }

    /// Like [`DiagnosticLifecycleLedger::reconcile`], but threads the identity
    /// assigned to each previous manifestation by the preceding ledger
    /// (`prior_identities`, typically built with [`identity_registry`]) so a
    /// diagnostic keeps one stable id across arbitrarily many edits.
    pub fn reconcile_threaded(
        from_revision: u64,
        to_revision: u64,
        map: &SpanMap,
        previous: &[Diagnostic],
        current: &[Diagnostic],
        prior_identities: &BTreeMap<String, DiagnosticId>,
    ) -> Self {
        build_ledger(
            from_revision,
            to_revision,
            map,
            previous,
            current,
            Some(prior_identities),
        )
    }

    /// Free-function-style alias for [`DiagnosticLifecycleLedger::reconcile`].
    pub fn build(
        from_revision: u64,
        to_revision: u64,
        map: &SpanMap,
        previous: &[Diagnostic],
        current: &[Diagnostic],
    ) -> Self {
        Self::reconcile(from_revision, to_revision, map, previous, current)
    }

    /// Publish the initial ledger for a revision: every current diagnostic is
    /// a freshly born identity.
    pub fn initial(revision: u64, current: &[Diagnostic]) -> Self {
        let map = SpanMap::new(Span::empty(0), 0);
        Self::reconcile(revision, revision, &map, &[], current)
    }

    /// Page the immutable ledger with a revision-pinned cursor.
    pub fn page(
        &self,
        cursor: DiagnosticLedgerCursor,
        page_size: usize,
    ) -> Result<DiagnosticLedgerPage, DiagnosticLedgerError> {
        if page_size == 0 {
            return Err(DiagnosticLedgerError::ZeroPageSize);
        }
        if cursor.revision != self.to_revision {
            return Err(DiagnosticLedgerError::RevisionChanged {
                cursor: cursor.revision,
                ledger: self.to_revision,
            });
        }
        let start = match cursor.after {
            None => 0,
            Some(anchor) => match self.rows.binary_search_by_key(&anchor, |row| row.id) {
                Ok(index) => index + 1,
                Err(_) => return Err(DiagnosticLedgerError::UnknownAnchor(anchor)),
            },
        };
        let end = (start + page_size).min(self.rows.len());
        let page_rows = self.rows[start..end].to_vec();
        let next = if end < self.rows.len() {
            Some(DiagnosticLedgerCursor {
                revision: self.to_revision,
                after: Some(self.rows[end - 1].id),
            })
        } else {
            None
        };
        Ok(DiagnosticLedgerPage {
            ledger_id: self.ledger_id,
            revision: self.to_revision,
            from_revision: self.from_revision,
            page_size,
            total: self.rows.len(),
            rows: page_rows.clone(),
            entries: page_rows,
            next,
        })
    }

    /// Find a row by its primary identity.
    pub fn row(&self, id: DiagnosticId) -> Option<&DiagnosticLifecycleRow> {
        self.rows
            .binary_search_by_key(&id, |row| row.id)
            .ok()
            .map(|index| &self.rows[index])
    }

    /// Rows of one lifecycle kind, in canonical order.
    pub fn rows_of_kind(&self, kind: LifecycleKind) -> Vec<&DiagnosticLifecycleRow> {
        self.rows.iter().filter(|row| row.kind == kind).collect()
    }

    /// All old-to-new associations (continued and reidentified links).
    pub fn associations(&self) -> Vec<DiagnosticAssociation> {
        self.rows
            .iter()
            .filter_map(|row| row.association())
            .collect()
    }

    /// Two-sided link rows (preserved, shifted, or reidentified).
    pub fn links(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows
            .iter()
            .filter(|row| row.has_both_sides())
            .collect()
    }

    pub fn preserved(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows_of_kind(LifecycleKind::Preserved)
    }
    pub fn shifted(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows_of_kind(LifecycleKind::Shifted)
    }
    pub fn invalidated(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows_of_kind(LifecycleKind::Invalidated)
    }
    pub fn fixed(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows_of_kind(LifecycleKind::Fixed)
    }
    pub fn reidentified(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows_of_kind(LifecycleKind::Reidentified)
    }
    pub fn born(&self) -> Vec<&DiagnosticLifecycleRow> {
        self.rows_of_kind(LifecycleKind::Born)
    }

    /// Validate every ledger invariant that can be checked from the ledger
    /// itself.
    pub fn audit(&self) -> LifecycleAudit {
        audit_ledger(self)
    }

    /// Reconstruct the [`SpanMap`] implied by the recorded edit region/delta.
    pub fn span_map(&self) -> SpanMap {
        let replacement_len = (self.edit_span.len() as isize + self.delta).max(0) as usize;
        SpanMap::new(self.edit_span, replacement_len)
    }
}

/// Cursor over a [`DiagnosticLifecycleLedger`], pinned to the ledger's target
/// revision.  Wire format mirrors [`crate::forest::ForestCursor`]:
/// `<revision>:<after-id-hex|->`.  A three-field
/// `<ledger-id-hex>:<revision>:<after>` form is also accepted on decode.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticLedgerCursor {
    pub revision: u64,
    pub after: Option<DiagnosticId>,
}

/// Alias for the lifecycle cursor.
pub type DiagnosticLifecycleCursor = DiagnosticLedgerCursor;

impl DiagnosticLedgerCursor {
    pub fn first(revision: u64) -> Self {
        Self {
            revision,
            after: None,
        }
    }

    pub fn encode(self) -> String {
        match self.after {
            Some(after) => format!("{}:{after:016x}", self.revision),
            None => format!("{}:-", self.revision),
        }
    }

    pub fn decode(text: &str) -> Result<Self, DiagnosticLedgerError> {
        let text = text.trim();
        let parts: Vec<&str> = text.split(':').collect();
        let parse_after = |value: &str| -> Result<Option<DiagnosticId>, DiagnosticLedgerError> {
            if value == "-" {
                Ok(None)
            } else {
                u64::from_str_radix(value, 16)
                    .map(Some)
                    .map_err(|_| DiagnosticLedgerError::MalformedCursor(text.to_string()))
            }
        };
        match parts.as_slice() {
            [revision, after] => {
                let revision = revision
                    .parse::<u64>()
                    .map_err(|_| DiagnosticLedgerError::MalformedCursor(text.to_string()))?;
                Ok(Self {
                    revision,
                    after: parse_after(after)?,
                })
            }
            [_ledger_id, revision, after] => {
                let revision = revision
                    .parse::<u64>()
                    .map_err(|_| DiagnosticLedgerError::MalformedCursor(text.to_string()))?;
                Ok(Self {
                    revision,
                    after: parse_after(after)?,
                })
            }
            _ => Err(DiagnosticLedgerError::MalformedCursor(text.to_string())),
        }
    }
}

impl fmt::Display for DiagnosticLedgerCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.encode())
    }
}

/// One page of ledger rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticLedgerPage {
    pub ledger_id: u64,
    pub revision: u64,
    pub from_revision: u64,
    pub page_size: usize,
    pub total: usize,
    /// Page rows in canonical identity order.
    pub rows: Vec<DiagnosticLifecycleRow>,
    /// Alias for [`DiagnosticLedgerPage::rows`].
    pub entries: Vec<DiagnosticLifecycleRow>,
    pub next: Option<DiagnosticLedgerCursor>,
}

/// Alias for the lifecycle page.
pub type DiagnosticLifecyclePage = DiagnosticLedgerPage;

impl DiagnosticLedgerPage {
    /// Rows on this page.
    pub fn items(&self) -> &[DiagnosticLifecycleRow] {
        &self.rows
    }
    /// Alias for [`DiagnosticLedgerPage::items`].
    pub fn records(&self) -> &[DiagnosticLifecycleRow] {
        &self.rows
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Errors raised while paging a diagnostic ledger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiagnosticLedgerError {
    MalformedCursor(String),
    RevisionChanged { cursor: u64, ledger: u64 },
    UnknownAnchor(DiagnosticId),
    ZeroPageSize,
    UnknownRevision(u64),
}

/// Alias for the ledger error type.
pub type DiagnosticLifecycleError = DiagnosticLedgerError;

impl fmt::Display for DiagnosticLedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedCursor(value) => {
                write!(f, "malformed diagnostic ledger cursor {value:?}")
            }
            Self::RevisionChanged { cursor, ledger } => write!(
                f,
                "ledger cursor is pinned to revision {cursor}, ledger is revision {ledger}"
            ),
            Self::UnknownAnchor(id) => {
                write!(f, "ledger cursor anchor {id:016x} is not in the ledger")
            }
            Self::ZeroPageSize => f.write_str("page size must be positive"),
            Self::UnknownRevision(revision) => {
                write!(
                    f,
                    "no diagnostic lifecycle ledger published for revision {revision}"
                )
            }
        }
    }
}

impl std::error::Error for DiagnosticLedgerError {}

/// Append-only archive of every published ledger period, keyed by target
/// revision.  Publishing an edit adds a new ledger; existing ledgers are never
/// touched, so cursors issued before later edits keep resolving.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiagnosticLedgerArchive {
    ledgers: BTreeMap<u64, DiagnosticLifecycleLedger>,
    order: Vec<u64>,
}

/// Alias for the lifecycle book/archive.
pub type DiagnosticLifecycleBook = DiagnosticLedgerArchive;

impl DiagnosticLedgerArchive {
    pub fn new() -> Self {
        Self::default()
    }

    /// Publish a ledger.  Returns its target revision (the archive key).
    pub fn publish(&mut self, ledger: DiagnosticLifecycleLedger) -> u64 {
        let revision = ledger.to_revision;
        if !self.ledgers.contains_key(&revision) {
            self.order.push(revision);
        }
        self.ledgers.insert(revision, ledger);
        revision
    }

    pub fn get(&self, revision: u64) -> Option<&DiagnosticLifecycleLedger> {
        self.ledgers.get(&revision)
    }

    pub fn latest(&self) -> Option<&DiagnosticLifecycleLedger> {
        self.order
            .last()
            .and_then(|revision| self.ledgers.get(revision))
    }

    pub fn len(&self) -> usize {
        self.ledgers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ledgers.is_empty()
    }

    pub fn revisions(&self) -> impl Iterator<Item = u64> + '_ {
        self.order.iter().copied()
    }

    pub fn iter(&self) -> impl Iterator<Item = &DiagnosticLifecycleLedger> {
        self.order
            .iter()
            .filter_map(|revision| self.ledgers.get(revision))
    }

    /// Page the ledger pinned by `cursor.revision`, which may be an older
    /// period than the archive head.
    pub fn page(
        &self,
        cursor: DiagnosticLedgerCursor,
        page_size: usize,
    ) -> Result<DiagnosticLedgerPage, DiagnosticLedgerError> {
        let ledger = self
            .get(cursor.revision)
            .ok_or(DiagnosticLedgerError::UnknownRevision(cursor.revision))?;
        ledger.page(cursor, page_size)
    }
}

// ---------------------------------------------------------------------------
// Construction
// ---------------------------------------------------------------------------

/// True when a diagnostic span must be invalidated by an edit region.
///
/// This is the inclusive intersection rule shared with
/// [`super::reconcile_diagnostics`]: positive overlap counts, and a point span
/// lying on a region boundary is covered by the region as well.
pub fn span_touches_edit(span: Span, edit_region: Span) -> bool {
    span.intersects(edit_region) || edit_region.covers(span)
}

/// Full occurrence identity material (includes coordinates and the recovery
/// action coordinates), used for content-derived [`DiagnosticId`]s and the
/// ledger digest.
pub fn canonical_occurrence_key(diagnostic: &Diagnostic) -> String {
    format!(
        "{}|{}|rev={}|{}..{}|msg={}|expected={}|action={}",
        diagnostic.code.as_str(),
        diagnostic.severity.name(),
        diagnostic.revision,
        diagnostic.span.start,
        diagnostic.span.end,
        diagnostic.message,
        diagnostic
            .expected
            .iter()
            .map(|kind| kind.name())
            .collect::<Vec<_>>()
            .join(","),
        diagnostic.action.describe(),
    )
}

/// Span- and coordinate-independent semantic identity of a diagnostic
/// problem.  Two manifestations with the same key are the same ongoing
/// problem even when byte offsets (and coordinate-bearing recovery actions)
/// moved with an edit.
pub fn lifecycle_semantic_key(diagnostic: &Diagnostic) -> String {
    format!(
        "{}|{}|msg={}|expected={}|action={}",
        diagnostic.code.as_str(),
        diagnostic.severity.name(),
        diagnostic.message,
        diagnostic
            .expected
            .iter()
            .map(|kind| kind.name())
            .collect::<Vec<_>>()
            .join(","),
        action_semantic_shape(&diagnostic.action),
    )
}

fn action_semantic_shape(action: &crate::diagnostics::RecoveryAction) -> String {
    use crate::diagnostics::RecoveryAction;
    match action {
        RecoveryAction::None => "none".into(),
        RecoveryAction::Insert { kind, .. } => format!("insert:{}", kind.name()),
        RecoveryAction::Skip { .. } => "skip".into(),
        RecoveryAction::ResumeAt { .. } => "resume-at".into(),
    }
}

/// Content-derived identity for one diagnostic occurrence.
pub fn diagnostic_identity(diagnostic: &Diagnostic) -> DiagnosticId {
    stable_hash(&[canonical_occurrence_key(diagnostic).as_bytes()])
}

/// Free-function entry point for the lifecycle ledger reconciliation.
pub fn reconcile_diagnostic_lifecycle(
    from_revision: u64,
    to_revision: u64,
    map: &SpanMap,
    previous: &[Diagnostic],
    current: &[Diagnostic],
) -> DiagnosticLifecycleLedger {
    DiagnosticLifecycleLedger::reconcile(from_revision, to_revision, map, previous, current)
}

/// Alias for [`reconcile_diagnostic_lifecycle`] using the shorter ledger name.
pub fn build_diagnostic_ledger(
    from_revision: u64,
    to_revision: u64,
    map: &SpanMap,
    previous: &[Diagnostic],
    current: &[Diagnostic],
) -> DiagnosticLedger {
    DiagnosticLifecycleLedger::reconcile(from_revision, to_revision, map, previous, current)
}

/// Three-argument entry point mirroring
/// [`crate::incremental::compute_reuse`]: revisions are inferred from the
/// diagnostics themselves.
pub fn compute_diagnostic_lifecycle(
    map: &SpanMap,
    previous: &[Diagnostic],
    current: &[Diagnostic],
) -> DiagnosticLifecycleLedger {
    DiagnosticLifecycleLedger::from_diagnostics(map, previous, current)
}

/// Short-name alias for [`compute_diagnostic_lifecycle`].
pub fn lifecycle_ledger(
    map: &SpanMap,
    previous: &[Diagnostic],
    current: &[Diagnostic],
) -> DiagnosticLedger {
    compute_diagnostic_lifecycle(map, previous, current)
}

/// Maps each canonical occurrence key of a ledger's *new* manifestations to
/// the thread identity the ledger assigned.  The engine uses this to thread
/// identities into the next transition.
pub fn identity_registry(ledger: &DiagnosticLifecycleLedger) -> BTreeMap<String, DiagnosticId> {
    let mut registry = BTreeMap::new();
    for row in &ledger.rows {
        if let Some(new) = &row.new {
            registry.insert(canonical_occurrence_key(&new.diagnostic), new.identity);
        }
    }
    registry
}

/// Allocates unique row/thread ids while keeping content-derived ids in the
/// common case and remaining deterministic for duplicate content.
struct IdAllocator {
    used: BTreeSet<DiagnosticId>,
}

impl IdAllocator {
    fn new() -> Self {
        Self {
            used: BTreeSet::new(),
        }
    }

    /// Reserve an identity carried forward from a previous ledger.
    fn reserve(&mut self, id: DiagnosticId) -> DiagnosticId {
        self.used.insert(id);
        id
    }

    fn allocate(&mut self, content_key: &str) -> DiagnosticId {
        let base = stable_hash(&[content_key.as_bytes()]);
        let mut id = base;
        let mut discriminator = 0u64;
        while !self.used.insert(id) {
            discriminator += 1;
            id = stable_hash(&[
                content_key.as_bytes(),
                format!("#{discriminator}").as_bytes(),
            ]);
        }
        id
    }
}

fn build_ledger(
    from_revision: u64,
    to_revision: u64,
    map: &SpanMap,
    previous: &[Diagnostic],
    current: &[Diagnostic],
    prior_identities: Option<&BTreeMap<String, DiagnosticId>>,
) -> DiagnosticLifecycleLedger {
    let edit_span = map.old_span;
    let mut allocator = IdAllocator::new();

    // Index current diagnostics by their exact span.
    let mut by_span: BTreeMap<Span, Vec<usize>> = BTreeMap::new();
    for (index, diagnostic) in current.iter().enumerate() {
        by_span.entry(diagnostic.span).or_default().push(index);
    }
    let mut consumed_new = BTreeSet::new();

    // Process old diagnostics in a deterministic source/code order.
    let mut old_order: Vec<usize> = (0..previous.len()).collect();
    old_order.sort_by(|&a, &b| {
        let x = &previous[a];
        let y = &previous[b];
        (x.span.start, x.span.end, x.code, x.severity, &x.message).cmp(&(
            y.span.start,
            y.span.end,
            y.code,
            y.severity,
            &y.message,
        ))
    });

    let mut rows = Vec::new();

    for old_index in old_order {
        let old = &previous[old_index];
        let old_key = canonical_occurrence_key(old);
        let old_id = match prior_identities.and_then(|registry| registry.get(&old_key)) {
            Some(prior_id) => allocator.reserve(*prior_id),
            None => allocator.allocate(&old_key),
        };
        let old_occurrence = DiagnosticOccurrence::new(old_id, old.clone());
        let semantic_key = lifecycle_semantic_key(old);
        let root = old.related_root;

        // Rule 1: anything touching the edit region is force-invalidated.
        if span_touches_edit(old.span, edit_span) {
            rows.push(DiagnosticLifecycleRow {
                id: old_id,
                kind: LifecycleKind::Invalidated,
                disposition: Some(DiagnosticDisposition::Invalidated),
                from_revision,
                to_revision,
                edit_span,
                old_id: Some(old_id),
                new_id: None,
                old: Some(old_occurrence),
                new: None,
                mapped_span: None,
                related_partial_root: root,
                semantic_key,
            });
            continue;
        }

        // Rule 2: outside items map by span.
        let Some(mapped) = map.map_span(old.span) else {
            rows.push(DiagnosticLifecycleRow {
                id: old_id,
                kind: LifecycleKind::Invalidated,
                disposition: Some(DiagnosticDisposition::Invalidated),
                from_revision,
                to_revision,
                edit_span,
                old_id: Some(old_id),
                new_id: None,
                old: Some(old_occurrence),
                new: None,
                mapped_span: None,
                related_partial_root: root,
                semantic_key,
            });
            continue;
        };

        // Pair with an unconsumed same-code diagnostic at the mapped span.
        let candidate = by_span
            .get(&mapped)
            .into_iter()
            .flatten()
            .copied()
            .filter(|index| !consumed_new.contains(index))
            .filter(|index| current[*index].code == old.code)
            .min_by_key(|index| {
                let candidate = &current[*index];
                (
                    candidate.code,
                    candidate.severity,
                    candidate.message.clone(),
                    canonical_occurrence_key(candidate),
                )
            });

        match candidate {
            Some(new_index) => {
                consumed_new.insert(new_index);
                let new = &current[new_index];
                let new_semantic_key = lifecycle_semantic_key(new);
                let new_root = new.related_root.or(root);
                let semantics_equal = semantic_key == new_semantic_key;

                if semantics_equal {
                    // Same thread continues; the old identity is carried.
                    let kind = if mapped == old.span {
                        LifecycleKind::Preserved
                    } else {
                        LifecycleKind::Shifted
                    };
                    let new_occurrence = DiagnosticOccurrence::new(old_id, new.clone());
                    rows.push(DiagnosticLifecycleRow {
                        id: old_id,
                        kind,
                        disposition: Some(if kind == LifecycleKind::Preserved {
                            DiagnosticDisposition::Preserved
                        } else {
                            DiagnosticDisposition::Shifted
                        }),
                        from_revision,
                        to_revision,
                        edit_span,
                        old_id: Some(old_id),
                        new_id: Some(old_id),
                        old: Some(DiagnosticOccurrence::new(old_id, old.clone())),
                        new: Some(new_occurrence),
                        mapped_span: Some(mapped),
                        related_partial_root: new_root,
                        semantic_key,
                    });
                } else {
                    // Rule 3: same code, changed semantics -> fresh identity.
                    let new_id = allocator.allocate(&canonical_occurrence_key(new));
                    let new_occurrence = DiagnosticOccurrence::new(new_id, new.clone());
                    rows.push(DiagnosticLifecycleRow {
                        id: old_id,
                        kind: LifecycleKind::Reidentified,
                        disposition: None,
                        from_revision,
                        to_revision,
                        edit_span,
                        old_id: Some(old_id),
                        new_id: Some(new_id),
                        old: Some(DiagnosticOccurrence::new(old_id, old.clone())),
                        new: Some(new_occurrence),
                        mapped_span: Some(mapped),
                        related_partial_root: new_root,
                        semantic_key,
                    });
                }
            }
            None => {
                // No successor: the old problem was fixed.
                let disposition = if mapped == old.span {
                    DiagnosticDisposition::Preserved
                } else {
                    DiagnosticDisposition::Shifted
                };
                rows.push(DiagnosticLifecycleRow {
                    id: old_id,
                    kind: LifecycleKind::Fixed,
                    disposition: Some(disposition),
                    from_revision,
                    to_revision,
                    edit_span,
                    old_id: Some(old_id),
                    new_id: None,
                    old: Some(old_occurrence),
                    new: None,
                    mapped_span: Some(mapped),
                    related_partial_root: root,
                    semantic_key,
                });
            }
        }
    }

    // Unmatched new diagnostics are born identities.
    for (new_index, new) in current.iter().enumerate() {
        if consumed_new.contains(&new_index) {
            continue;
        }
        let new_id = allocator.allocate(&canonical_occurrence_key(new));
        rows.push(DiagnosticLifecycleRow {
            id: new_id,
            kind: LifecycleKind::Born,
            disposition: None,
            from_revision,
            to_revision,
            edit_span,
            old_id: None,
            new_id: Some(new_id),
            old: None,
            new: Some(DiagnosticOccurrence::new(new_id, new.clone())),
            mapped_span: None,
            related_partial_root: new.related_root,
            semantic_key: lifecycle_semantic_key(new),
        });
    }

    rows.sort_by_key(|row| row.id);

    let mut counts = LifecycleCounts {
        rows: rows.len(),
        ..LifecycleCounts::default()
    };
    for row in &rows {
        match row.kind {
            LifecycleKind::Preserved => counts.preserved += 1,
            LifecycleKind::Shifted => counts.shifted += 1,
            LifecycleKind::Invalidated => counts.invalidated += 1,
            LifecycleKind::Fixed => counts.fixed += 1,
            LifecycleKind::Reidentified => counts.reidentified += 1,
            LifecycleKind::Born => counts.born += 1,
        }
    }

    let ledger_id = compute_ledger_digest(from_revision, to_revision, edit_span, map.delta, &rows);

    DiagnosticLifecycleLedger {
        ledger_id,
        from_revision,
        to_revision,
        edit_span,
        delta: map.delta,
        rows,
        counts,
    }
}

fn compute_ledger_digest(
    from_revision: u64,
    to_revision: u64,
    edit_span: Span,
    delta: isize,
    rows: &[DiagnosticLifecycleRow],
) -> DiagnosticId {
    let mut material = format!(
        "parseforest-diagnostic-ledger-v1:{from_revision}:{to_revision}:{}..{}:{delta}",
        edit_span.start, edit_span.end
    );
    for row in rows {
        material.push_str(&format!(
            "\n{}|{}|{:?}|{:?}|{}|{:?}|{}",
            row.id,
            row.kind.name(),
            row.old_id,
            row.new_id,
            row.semantic_key,
            row.mapped_span,
            row.related_partial_root
                .map(|id| format!("{id:016x}"))
                .unwrap_or_else(|| "-".into())
        ));
        if let Some(old) = &row.old {
            material.push_str("|O=");
            material.push_str(&canonical_occurrence_key(&old.diagnostic));
        }
        if let Some(new) = &row.new {
            material.push_str("|N=");
            material.push_str(&canonical_occurrence_key(&new.diagnostic));
        }
    }
    stable_hash(&[material.as_bytes()])
}

// ---------------------------------------------------------------------------
// Audit
// ---------------------------------------------------------------------------

/// A single ledger invariant violation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LifecycleViolation {
    /// An old-side span touching the edit region was not invalidated.
    IntersectingItemNotInvalidated {
        row_id: DiagnosticId,
        span: Span,
        edit_span: Span,
    },
    /// A recorded mapped span disagrees with the span map.
    MappingMismatch {
        row_id: DiagnosticId,
        expected: Span,
        actual: Option<Span>,
    },
    /// A continued row does not share one identity across both sides.
    ContinuationIdentityMismatch { row_id: DiagnosticId },
    /// A reidentified row reused the old identity for the new side.
    ReidentifiedIdentityNotFresh {
        row_id: DiagnosticId,
        old_id: DiagnosticId,
        new_id: DiagnosticId,
    },
    /// Two rows share the same pagination identity.
    DuplicateRowId(DiagnosticId),
    /// The recorded partial root is not the new/old diagnostic root.
    RootAssociationMismatch { row_id: DiagnosticId },
    /// The counts block disagrees with the rows.
    CountsMismatch,
}

impl fmt::Display for LifecycleViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IntersectingItemNotInvalidated {
                row_id,
                span,
                edit_span,
            } => write!(
                f,
                "row {row_id:016x}: old span {span} touches edit region {edit_span} but is not invalidated"
            ),
            Self::MappingMismatch {
                row_id,
                expected,
                actual,
            } => write!(
                f,
                "row {row_id:016x}: mapped span should be {expected}, recorded {actual:?}"
            ),
            Self::ContinuationIdentityMismatch { row_id } => {
                write!(f, "row {row_id:016x}: continued thread does not share identity")
            }
            Self::ReidentifiedIdentityNotFresh {
                row_id,
                old_id,
                new_id,
            } => write!(
                f,
                "row {row_id:016x}: reidentified new id {new_id:016x} equals old id {old_id:016x}"
            ),
            Self::DuplicateRowId(id) => write!(f, "duplicate ledger row id {id:016x}"),
            Self::RootAssociationMismatch { row_id } => {
                write!(f, "row {row_id:016x}: related partial root disagrees with occurrences")
            }
            Self::CountsMismatch => f.write_str("ledger counts do not match its rows"),
        }
    }
}

/// Result of auditing a [`DiagnosticLifecycleLedger`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LifecycleAudit {
    pub violations: Vec<LifecycleViolation>,
    pub rows_checked: usize,
}

impl LifecycleAudit {
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }
}

/// Audit all invariants of a published ledger.
pub fn audit_diagnostic_lifecycle(ledger: &DiagnosticLifecycleLedger) -> LifecycleAudit {
    audit_ledger(ledger)
}

fn audit_ledger(ledger: &DiagnosticLifecycleLedger) -> LifecycleAudit {
    let mut audit = LifecycleAudit {
        rows_checked: ledger.rows.len(),
        ..LifecycleAudit::default()
    };
    let map = ledger.span_map();
    let mut seen_ids = BTreeSet::new();
    let mut counts = LifecycleCounts::default();

    for row in &ledger.rows {
        if !seen_ids.insert(row.id) {
            audit
                .violations
                .push(LifecycleViolation::DuplicateRowId(row.id));
        }
        match row.kind {
            LifecycleKind::Preserved => counts.preserved += 1,
            LifecycleKind::Shifted => counts.shifted += 1,
            LifecycleKind::Invalidated => counts.invalidated += 1,
            LifecycleKind::Fixed => counts.fixed += 1,
            LifecycleKind::Reidentified => counts.reidentified += 1,
            LifecycleKind::Born => counts.born += 1,
        }
        counts.rows += 1;

        // Rule 1 is complete for every old-side row in the ledger.
        if let Some(old) = &row.old {
            let old_span = old.span();
            let touches = span_touches_edit(old_span, ledger.edit_span);
            if touches && row.kind != LifecycleKind::Invalidated {
                audit
                    .violations
                    .push(LifecycleViolation::IntersectingItemNotInvalidated {
                        row_id: row.id,
                        span: old_span,
                        edit_span: ledger.edit_span,
                    });
            }
            if !touches {
                let expected_mapped = map.map_span(old_span);
                if row.mapped_span != expected_mapped {
                    audit.violations.push(LifecycleViolation::MappingMismatch {
                        row_id: row.id,
                        expected: expected_mapped.unwrap_or_else(|| Span::empty(0)),
                        actual: row.mapped_span,
                    });
                }
                if let Some(new) = &row.new {
                    if Some(new.span()) != row.mapped_span {
                        audit.violations.push(LifecycleViolation::MappingMismatch {
                            row_id: row.id,
                            expected: new.span(),
                            actual: row.mapped_span,
                        });
                    }
                }
            }
        }

        // Identity-link rules.
        match row.kind {
            LifecycleKind::Preserved | LifecycleKind::Shifted => {
                let shared = row.old_id == row.new_id
                    && row.old.as_ref().map(|o| o.identity) == row.old_id
                    && row.new.as_ref().map(|n| n.identity) == row.new_id
                    && row.old_id == Some(row.id);
                if !shared {
                    audit
                        .violations
                        .push(LifecycleViolation::ContinuationIdentityMismatch { row_id: row.id });
                }
            }
            LifecycleKind::Reidentified => {
                let fresh = match (row.old_id, row.new_id) {
                    (Some(old_id), Some(new_id)) => {
                        old_id != new_id
                            && row.id == old_id
                            && row.old.as_ref().map(|o| o.identity) == Some(old_id)
                            && row.new.as_ref().map(|n| n.identity) == Some(new_id)
                    }
                    _ => false,
                };
                if !fresh {
                    audit
                        .violations
                        .push(LifecycleViolation::ReidentifiedIdentityNotFresh {
                            row_id: row.id,
                            old_id: row.old_id.unwrap_or(0),
                            new_id: row.new_id.unwrap_or(0),
                        });
                }
            }
            LifecycleKind::Born => {
                if row.old_id.is_some() || row.old.is_some() || row.new_id != Some(row.id) {
                    audit
                        .violations
                        .push(LifecycleViolation::ContinuationIdentityMismatch { row_id: row.id });
                }
            }
            LifecycleKind::Invalidated | LifecycleKind::Fixed => {
                if row.new_id.is_some() || row.new.is_some() || row.old_id != Some(row.id) {
                    audit
                        .violations
                        .push(LifecycleViolation::ContinuationIdentityMismatch { row_id: row.id });
                }
            }
        }

        // Root association must match the preferred occurrence root.
        let expected_root = row
            .new
            .as_ref()
            .and_then(|occurrence| occurrence.related_root())
            .or_else(|| {
                row.old
                    .as_ref()
                    .and_then(|occurrence| occurrence.related_root())
            });
        if row.related_partial_root != expected_root {
            audit
                .violations
                .push(LifecycleViolation::RootAssociationMismatch { row_id: row.id });
        }
    }

    if counts != ledger.counts {
        audit.violations.push(LifecycleViolation::CountsMismatch);
    }
    audit
}

// ---------------------------------------------------------------------------
// Wire rendering for the line protocol
// ---------------------------------------------------------------------------

/// Render one row as a single tab-field-friendly, space-separated record.
pub fn render_row_wire(row: &DiagnosticLifecycleRow) -> String {
    let old = row
        .old
        .as_ref()
        .map(|occurrence| format!("{}@{}", occurrence.code().as_str(), occurrence.span()));
    let new = row
        .new
        .as_ref()
        .map(|occurrence| format!("{}@{}", occurrence.code().as_str(), occurrence.span()));
    format!(
        "row id={:016x} identity={:016x} kind={} disposition={} old_id={} new_id={} revisions={}->{} edit={} old={} new={} mapped={} root={}",
        row.id,
        row.id,
        row.kind.name(),
        row.disposition
            .map(|disposition| disposition.name())
            .unwrap_or("-"),
        row.old_id.map(|id| format!("{id:016x}")).unwrap_or_else(|| "-".into()),
        row.new_id.map(|id| format!("{id:016x}")).unwrap_or_else(|| "-".into()),
        row.from_revision,
        row.to_revision,
        row.edit_span,
        old.unwrap_or_else(|| "-".into()),
        new.unwrap_or_else(|| "-".into()),
        row.mapped_span.map(|span| span.to_string()).unwrap_or_else(|| "-".into()),
        row.related_partial_root
            .map(|id| format!("{id:016x}"))
            .unwrap_or_else(|| "-".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::{DiagnosticCode, RecoveryAction, Severity};

    fn diag(code: DiagnosticCode, span: Span, message: &str) -> Diagnostic {
        Diagnostic::error(code, span, message, 1)
    }

    #[test]
    fn intersection_rule_matches_legacy_reconcile_predicate() {
        let region = Span::new(10, 20);
        assert!(span_touches_edit(Span::new(5, 10), region) == false); // adjacent, no overlap
        assert!(span_touches_edit(Span::new(10, 10), region)); // point at start boundary
        assert!(span_touches_edit(Span::new(20, 20), region)); // point at end boundary
        assert!(span_touches_edit(Span::new(15, 15), region)); // point inside
        assert!(span_touches_edit(Span::new(12, 18), region)); // contained
        assert!(span_touches_edit(Span::new(0, 30), region)); // covers region
    }

    #[test]
    fn shifted_semantic_equal_thread_keeps_identity() {
        let old = diag(
            DiagnosticCode::MissingSemicolon,
            Span::empty(13),
            "the statement is missing a semicolon",
        )
        .with_expected(vec![crate::lexicon::TokenKind::Semicolon])
        .with_action(RecoveryAction::Insert {
            kind: crate::lexicon::TokenKind::Semicolon,
            at: 13,
        });
        let new = diag(
            DiagnosticCode::MissingSemicolon,
            Span::empty(17),
            "the statement is missing a semicolon",
        )
        .with_expected(vec![crate::lexicon::TokenKind::Semicolon])
        .with_action(RecoveryAction::Insert {
            kind: crate::lexicon::TokenKind::Semicolon,
            at: 17,
        });
        let map = SpanMap::new(Span::new(4, 9), 9); // replace 5 bytes with 9: delta +4
        let ledger = DiagnosticLifecycleLedger::reconcile(1, 2, &map, &[old], &[new]);
        assert_eq!(ledger.counts.shifted, 1);
        let row = &ledger.rows[0];
        assert_eq!(row.kind, LifecycleKind::Shifted);
        assert_eq!(row.old_id, row.new_id);
        assert_eq!(row.old_id, Some(row.id));
        assert_eq!(row.mapped_span, Some(Span::empty(17)));
        assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
    }

    #[test]
    fn same_code_semantic_change_mints_new_identity_and_links_both() {
        let old = diag(
            DiagnosticCode::EmptyArgument,
            Span::empty(5),
            "a call needs at least one argument",
        )
        .with_expected(vec![
            crate::lexicon::TokenKind::Identifier,
            crate::lexicon::TokenKind::Number,
            crate::lexicon::TokenKind::LeftParen,
        ]);
        let new = diag(
            DiagnosticCode::EmptyArgument,
            Span::empty(5),
            "an argument is missing between separators",
        )
        .with_expected(vec![
            crate::lexicon::TokenKind::Identifier,
            crate::lexicon::TokenKind::Number,
            crate::lexicon::TokenKind::LeftParen,
        ]);
        let map = SpanMap::new(Span::new(100, 100), 0); // distant zero-width edit
        let ledger = DiagnosticLifecycleLedger::reconcile(1, 2, &map, &[old], &[new]);
        assert_eq!(ledger.counts.reidentified, 1);
        let row = &ledger.rows[0];
        assert_eq!(row.kind, LifecycleKind::Reidentified);
        let old_id = row.old_id.unwrap();
        let new_id = row.new_id.unwrap();
        assert_ne!(old_id, new_id);
        assert_eq!(row.id, old_id);
        let association = row.association().unwrap();
        assert_eq!(association.old_id, old_id);
        assert_eq!(association.new_id, new_id);
        assert_eq!(association.old_code, DiagnosticCode::EmptyArgument);
        assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
    }

    #[test]
    fn intersecting_old_item_is_invalidated_and_new_region_item_is_born() {
        let old = diag(
            DiagnosticCode::MissingRightParen,
            Span::empty(19),
            "a closing parenthesis is missing",
        )
        .with_expected(vec![crate::lexicon::TokenKind::RightParen])
        .with_action(RecoveryAction::Insert {
            kind: crate::lexicon::TokenKind::RightParen,
            at: 19,
        });
        let new = diag(
            DiagnosticCode::MissingSemicolon,
            Span::empty(20),
            "the statement is missing a semicolon",
        )
        .with_expected(vec![crate::lexicon::TokenKind::Semicolon])
        .with_action(RecoveryAction::Insert {
            kind: crate::lexicon::TokenKind::Semicolon,
            at: 20,
        });
        let map = SpanMap::new(Span::new(18, 19), 2); // replace "2" with "2)"
        let ledger = DiagnosticLifecycleLedger::reconcile(1, 2, &map, &[old], &[new]);
        assert_eq!(ledger.counts.invalidated, 1);
        assert_eq!(ledger.counts.born, 1);
        let invalidated = ledger.invalidated()[0];
        assert_eq!(invalidated.new, None);
        assert_eq!(invalidated.new_id, None);
        let born = ledger.born()[0];
        assert_eq!(born.old, None);
        assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
    }

    #[test]
    fn vanished_outside_diagnostic_is_fixed() {
        let old = diag(
            DiagnosticCode::MissingSemicolon,
            Span::empty(13),
            "missing ;",
        );
        let map = SpanMap::new(Span::new(4, 9), 9);
        let ledger = DiagnosticLifecycleLedger::reconcile(1, 2, &map, &[old], &[]);
        assert_eq!(ledger.counts.fixed, 1);
        assert_eq!(ledger.fixed()[0].mapped_span, Some(Span::empty(17)));
        assert!(ledger.audit().is_valid());
    }

    #[test]
    fn cursor_paging_is_stable_and_pinned() {
        let rows: Vec<Diagnostic> = (0..5)
            .map(|i| {
                diag(
                    DiagnosticCode::MissingSemicolon,
                    Span::empty(100 + i * 7),
                    &format!("missing {i}"),
                )
            })
            .collect();
        let ledger = DiagnosticLifecycleLedger::initial(3, &rows);
        assert_eq!(ledger.to_revision, 3);
        let cursor = DiagnosticLedgerCursor::first(3);
        let page1 = ledger.page(cursor, 2).unwrap();
        assert_eq!(page1.total, 5);
        assert_eq!(page1.rows.len(), 2);
        let next = page1.next.clone().unwrap();
        assert_eq!(next.revision, 3);
        let encoded = next.encode();
        let decoded = DiagnosticLedgerCursor::decode(&encoded).unwrap();
        assert_eq!(decoded, next);
        let page2 = ledger.page(decoded, 2).unwrap();
        assert_eq!(page2.rows.len(), 2);
        let page3 = ledger.page(page2.next.unwrap(), 2).unwrap();
        assert_eq!(page3.rows.len(), 1);
        assert!(page3.next.is_none());
        assert!(ledger
            .page(DiagnosticLedgerCursor::first(99), 2)
            .is_err_and(|e| matches!(e, DiagnosticLedgerError::RevisionChanged { .. })));
        assert!(ledger
            .page(DiagnosticLedgerCursor::first(3), 0)
            .is_err_and(|e| matches!(e, DiagnosticLedgerError::ZeroPageSize)));
        assert!(DiagnosticLedgerCursor::decode("nope").is_err());
    }

    #[test]
    fn archive_keeps_old_ledger_resolvable_after_new_revision() {
        let old_rows = vec![diag(
            DiagnosticCode::MissingSemicolon,
            Span::empty(13),
            "old",
        )];
        let old_ledger = DiagnosticLifecycleLedger::initial(1, &old_rows);
        let old_cursor = DiagnosticLedgerCursor::first(1);
        let old_page = old_ledger.page(old_cursor, 10).unwrap();
        let mut archive = DiagnosticLedgerArchive::new();
        archive.publish(old_ledger);
        let new_rows = vec![diag(
            DiagnosticCode::MissingRightParen,
            Span::empty(30),
            "new",
        )];
        let new_ledger = DiagnosticLifecycleLedger::initial(2, &new_rows);
        archive.publish(new_ledger);
        assert_eq!(archive.len(), 2);
        // The cursor from the old ledger still pages the old period.
        let resolved = archive.page(DiagnosticLedgerCursor::first(1), 10).unwrap();
        assert_eq!(resolved.revision, 1);
        assert_eq!(resolved.rows[0].kind, LifecycleKind::Born);
        assert_eq!(
            resolved.rows[0].new.as_ref().unwrap().diagnostic.code,
            DiagnosticCode::MissingSemicolon
        );
        // The held page is untouched by publishing the new ledger.
        assert_eq!(old_page.total, 1);
        assert!(archive.page(DiagnosticLedgerCursor::first(7), 10).is_err());
    }

    #[test]
    fn severity_and_message_are_part_of_semantic_key() {
        let error = Diagnostic::error(DiagnosticCode::UnexpectedToken, Span::new(0, 1), "x", 1);
        let warning = Diagnostic {
            severity: Severity::Warning,
            ..error.clone()
        };
        assert_ne!(
            lifecycle_semantic_key(&error),
            lifecycle_semantic_key(&warning)
        );
    }
}
