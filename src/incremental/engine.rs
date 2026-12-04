use super::{
    apply_batch_to_source, apply_to_source, compute_reuse, Edit, EditError, FaultPoint,
    FaultSchedule, InjectedFault, ReuseLedger, SpanMap,
};
use crate::diagnostics::{
    identity_registry, Diagnostic, DiagnosticLedgerArchive, DiagnosticLedgerCursor,
    DiagnosticLedgerError, DiagnosticLedgerPage, DiagnosticLifecycleLedger,
};
use crate::forest::{decode_snapshot, encode_snapshot, Forest, SnapshotError, SnapshotHeader};
use crate::grammar::{minilang, Grammar, GrammarError};
use crate::lexicon::{safe_relex_window, RelexWindow, TokenStream};
use crate::parser::{compare_with_full, parse, FullComparison, ParseOutcome, ParseStatus};
use std::fmt;
use std::fs;
use std::path::Path;

pub type Revision = u64;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RevisionStats {
    pub revision: Revision,
    pub source_bytes: usize,
    pub token_count: usize,
    pub chart_items: usize,
    pub forest_nodes: usize,
    pub forest_families: usize,
    pub ambiguity_nodes: usize,
    pub diagnostic_count: usize,
    pub reused_nodes: usize,
    pub exact_reused_nodes: usize,
    pub shifted_reused_nodes: usize,
    pub invalidated_nodes: usize,
    pub relex_old_start: usize,
    pub relex_old_end: usize,
}

#[derive(Debug)]
pub enum EngineError {
    Grammar(GrammarError),
    Edit(EditError),
    Fault(InjectedFault),
    Snapshot(SnapshotError),
    GrammarMismatch { snapshot: u64, engine: u64 },
    Io(std::io::Error),
    NoCurrentRevision,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grammar(error) => write!(f, "{error}"),
            Self::Edit(error) => write!(f, "{error}"),
            Self::Fault(error) => write!(f, "{error}"),
            Self::Snapshot(error) => write!(f, "{error}"),
            Self::GrammarMismatch { snapshot, engine } => write!(
                f,
                "snapshot grammar {snapshot:016x} does not match engine grammar {engine:016x}"
            ),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::NoCurrentRevision => f.write_str("the engine has no current revision"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<GrammarError> for EngineError {
    fn from(value: GrammarError) -> Self {
        Self::Grammar(value)
    }
}
impl From<EditError> for EngineError {
    fn from(value: EditError) -> Self {
        Self::Edit(value)
    }
}
impl From<InjectedFault> for EngineError {
    fn from(value: InjectedFault) -> Self {
        Self::Fault(value)
    }
}
impl From<SnapshotError> for EngineError {
    fn from(value: SnapshotError) -> Self {
        Self::Snapshot(value)
    }
}
impl From<std::io::Error> for EngineError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Clone, Debug)]
pub struct Engine {
    grammar: Grammar,
    source: String,
    outcome: ParseOutcome,
    reuse: ReuseLedger,
    diagnostic_ledgers: DiagnosticLedgerArchive,
    last_relex: RelexWindow,
    faults: FaultSchedule,
}

impl Engine {
    pub fn new(source: impl Into<String>) -> Result<Self, EngineError> {
        Self::with_grammar(source, minilang()?)
    }

    pub fn with_grammar(source: impl Into<String>, grammar: Grammar) -> Result<Self, EngineError> {
        let source = source.into();
        let outcome = parse(&source, &grammar, 1);
        let last_relex = RelexWindow {
            old_span: crate::lexicon::Span::new(0, source.len()),
            first_token: 0,
            past_last_token: outcome.tokens.len_without_eof(),
        };
        let mut diagnostic_ledgers = DiagnosticLedgerArchive::new();
        diagnostic_ledgers.publish(DiagnosticLifecycleLedger::initial(
            outcome.revision,
            &outcome.diagnostics,
        ));
        Ok(Self {
            grammar,
            source,
            outcome,
            reuse: ReuseLedger::default(),
            diagnostic_ledgers,
            last_relex,
            faults: FaultSchedule::default(),
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn grammar(&self) -> &Grammar {
        &self.grammar
    }
    pub fn revision(&self) -> Revision {
        self.outcome.revision
    }
    pub fn status(&self) -> ParseStatus {
        self.outcome.status
    }
    pub fn tokens(&self) -> &TokenStream {
        &self.outcome.tokens
    }
    pub fn forest(&self) -> &Forest {
        &self.outcome.forest
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.outcome.diagnostics
    }
    pub fn outcome(&self) -> &ParseOutcome {
        &self.outcome
    }
    pub fn reuse(&self) -> &ReuseLedger {
        &self.reuse
    }
    /// The lifecycle ledger published for the current revision (the most
    /// recent edit transition, or the initial birth ledger).
    pub fn diagnostic_ledger(&self) -> &DiagnosticLifecycleLedger {
        self.diagnostic_ledgers
            .latest()
            .expect("an engine always publishes an initial diagnostic ledger")
    }
    /// Alias matching the feature name.
    pub fn diagnostic_lifecycle_ledger(&self) -> &DiagnosticLifecycleLedger {
        self.diagnostic_ledger()
    }
    /// Short alias for the current lifecycle ledger.
    pub fn lifecycle_ledger(&self) -> &DiagnosticLifecycleLedger {
        self.diagnostic_ledger()
    }
    /// Owned immutable snapshot of the current ledger; edits on the engine do
    /// not affect the returned value.
    pub fn diagnostic_ledger_snapshot(&self) -> DiagnosticLifecycleLedger {
        self.diagnostic_ledger().clone()
    }
    /// Every published ledger period, oldest first.  Ledgers are immutable
    /// and append-only; later edits never rewrite earlier periods.
    pub fn diagnostic_ledger_archive(&self) -> &DiagnosticLedgerArchive {
        &self.diagnostic_ledgers
    }
    /// Page a ledger period.  A cursor pins its target revision, so cursors
    /// from older periods keep resolving after further edits.
    pub fn diagnostic_ledger_page(
        &self,
        cursor: DiagnosticLedgerCursor,
        page_size: usize,
    ) -> Result<DiagnosticLedgerPage, DiagnosticLedgerError> {
        self.diagnostic_ledgers.page(cursor, page_size)
    }
    pub fn last_relex_window(&self) -> RelexWindow {
        self.last_relex
    }
    pub fn fault_schedule_mut(&mut self) -> &mut FaultSchedule {
        &mut self.faults
    }

    pub fn apply_edit(
        &mut self,
        expected_revision: Revision,
        edit: Edit,
    ) -> Result<&ParseOutcome, EngineError> {
        if expected_revision != self.revision() {
            return Err(EditError::StaleRevision {
                expected: expected_revision,
                actual: self.revision(),
            }
            .into());
        }
        let relex = safe_relex_window(&self.outcome.tokens, edit.old_span());
        let next_source = apply_to_source(&self.source, &edit)?;
        self.faults.check(FaultPoint::AfterSourceEdit)?;
        let next_revision = self.revision() + 1;
        let next_outcome = parse(&next_source, &self.grammar, next_revision);
        self.faults.check(FaultPoint::AfterParse)?;
        let map = SpanMap::new(edit.old_span(), edit.replacement.len());
        let next_reuse = compute_reuse(&self.outcome.forest, &next_outcome.forest, &map);
        let prior_identities = identity_registry(self.diagnostic_ledger());
        let next_ledger = DiagnosticLifecycleLedger::reconcile_threaded(
            self.revision(),
            next_revision,
            &map,
            &self.outcome.diagnostics,
            &next_outcome.diagnostics,
            &prior_identities,
        );
        self.faults.check(FaultPoint::BeforeCommit)?;
        self.source = next_source;
        self.outcome = next_outcome;
        self.reuse = next_reuse;
        self.diagnostic_ledgers.publish(next_ledger);
        self.last_relex = relex;
        Ok(&self.outcome)
    }

    pub fn apply_batch(
        &mut self,
        expected_revision: Revision,
        edits: &[Edit],
    ) -> Result<&ParseOutcome, EngineError> {
        if expected_revision != self.revision() {
            return Err(EditError::StaleRevision {
                expected: expected_revision,
                actual: self.revision(),
            }
            .into());
        }
        if edits.is_empty() {
            return Ok(&self.outcome);
        }
        let next_source = apply_batch_to_source(&self.source, edits)?;
        self.faults.check(FaultPoint::AfterSourceEdit)?;
        let next_revision = self.revision() + 1;
        let next_outcome = parse(&next_source, &self.grammar, next_revision);
        self.faults.check(FaultPoint::AfterParse)?;
        let start = edits.iter().map(|edit| edit.start).min().unwrap();
        let end = edits.iter().map(|edit| edit.end).max().unwrap();
        let old_span = crate::lexicon::Span::new(start, end);
        let total_delta: isize = edits.iter().map(Edit::delta).sum();
        let replacement_len = old_span.len().checked_add_signed(total_delta).unwrap_or(0);
        let map = SpanMap::new(old_span, replacement_len);
        let next_reuse = compute_reuse(&self.outcome.forest, &next_outcome.forest, &map);
        let prior_identities = identity_registry(self.diagnostic_ledger());
        let next_ledger = DiagnosticLifecycleLedger::reconcile_threaded(
            self.revision(),
            next_revision,
            &map,
            &self.outcome.diagnostics,
            &next_outcome.diagnostics,
            &prior_identities,
        );
        self.faults.check(FaultPoint::BeforeCommit)?;
        let first = edits.iter().min_by_key(|edit| edit.start).unwrap();
        self.last_relex = safe_relex_window(&self.outcome.tokens, first.old_span());
        self.source = next_source;
        self.outcome = next_outcome;
        self.reuse = next_reuse;
        self.diagnostic_ledgers.publish(next_ledger);
        Ok(&self.outcome)
    }

    pub fn compare_full(&self) -> FullComparison {
        compare_with_full(&self.source, &self.grammar, &self.outcome)
    }

    pub fn stats(&self) -> RevisionStats {
        let forest = self.outcome.forest.stats();
        RevisionStats {
            revision: self.revision(),
            source_bytes: self.source.len(),
            token_count: self.outcome.tokens.len_without_eof(),
            chart_items: self.outcome.chart.item_count(),
            forest_nodes: forest.nodes,
            forest_families: forest.families,
            ambiguity_nodes: forest.ambiguous_nodes,
            diagnostic_count: self.outcome.diagnostics.len(),
            reused_nodes: self.reuse.reused_count(),
            exact_reused_nodes: self.reuse.exact_count(),
            shifted_reused_nodes: self.reuse.shifted_count(),
            invalidated_nodes: self.reuse.invalidated.len(),
            relex_old_start: self.last_relex.old_span.start,
            relex_old_end: self.last_relex.old_span.end,
        }
    }

    pub fn snapshot_text(&mut self) -> Result<String, EngineError> {
        let header = SnapshotHeader {
            version: 2,
            grammar_identity: self.grammar.identity(),
            revision: self.revision(),
            source: self.source.clone(),
        };
        let text = encode_snapshot(&header);
        self.faults.check(FaultPoint::AfterSnapshotBody)?;
        Ok(text)
    }

    pub fn save(&mut self, path: impl AsRef<Path>) -> Result<(), EngineError> {
        let text = self.snapshot_text()?;
        let path = path.as_ref();
        let temporary = path.with_extension("pf.tmp");
        fs::write(&temporary, text.as_bytes())?;
        fs::rename(&temporary, path)?;
        Ok(())
    }

    pub fn load(&mut self, path: impl AsRef<Path>) -> Result<(), EngineError> {
        let text = fs::read_to_string(path)?;
        self.load_text(&text)
    }

    pub fn load_text(&mut self, text: &str) -> Result<(), EngineError> {
        let header = decode_snapshot(text)?;
        let identity = self.grammar.identity();
        if header.grammar_identity != identity {
            return Err(EngineError::GrammarMismatch {
                snapshot: header.grammar_identity,
                engine: identity,
            });
        }
        let next = parse(&header.source, &self.grammar, header.revision);
        self.source = header.source;
        self.outcome = next;
        self.reuse = ReuseLedger::default();
        let mut diagnostic_ledgers = DiagnosticLedgerArchive::new();
        diagnostic_ledgers.publish(DiagnosticLifecycleLedger::initial(
            header.revision,
            &self.outcome.diagnostics,
        ));
        self.diagnostic_ledgers = diagnostic_ledgers;
        self.last_relex = RelexWindow {
            old_span: crate::lexicon::Span::new(0, self.source.len()),
            first_token: 0,
            past_last_token: self.outcome.tokens.len_without_eof(),
        };
        Ok(())
    }
}
