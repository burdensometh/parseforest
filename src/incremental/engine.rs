use super::{
    apply_batch_to_source, apply_to_source, compute_reuse, Edit, EditError, FaultPoint,
    FaultSchedule, InjectedFault, ReuseLedger, SpanMap,
};
use super::{
    revision_digest, AppendError, ChartSummary, EditJournal, ForestSummary, JournalError,
    JournalRevision, RelexWindowRecord,
};
use crate::diagnostics::Diagnostic;
use crate::forest::{decode_snapshot, encode_snapshot, Forest, SnapshotError, SnapshotHeader};
use crate::grammar::{minilang, Grammar, GrammarError};
use crate::lexicon::{safe_relex_window, RelexWindow, TokenStream};
use crate::parser::{compare_with_full, parse, FullComparison, ParseOutcome, ParseStatus};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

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
    Journal(JournalError),
    GrammarMismatch { snapshot: u64, engine: u64 },
    Io(std::io::Error),
    NoCurrentRevision,
    JournalNotOpen,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grammar(error) => write!(f, "{error}"),
            Self::Edit(error) => write!(f, "{error}"),
            Self::Fault(error) => write!(f, "{error}"),
            Self::Snapshot(error) => write!(f, "{error}"),
            Self::Journal(error) => write!(f, "{error}"),
            Self::GrammarMismatch { snapshot, engine } => write!(
                f,
                "snapshot grammar {snapshot:016x} does not match engine grammar {engine:016x}"
            ),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::NoCurrentRevision => f.write_str("the engine has no current revision"),
            Self::JournalNotOpen => f.write_str("the engine has no durable edit journal open"),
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
impl From<JournalError> for EngineError {
    fn from(value: JournalError) -> Self {
        match value {
            JournalError::Io(io) => Self::Io(io),
            other => Self::Journal(other),
        }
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
    last_relex: RelexWindow,
    faults: FaultSchedule,
    journal: Option<EditJournal>,
}

/// What happened to a durable journal while an engine was reopened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalRecovery {
    pub journal_path: PathBuf,
    /// Revisions replayed from complete journal frames into the engine.
    pub replayed: Vec<u64>,
    /// A torn frame was found and truncated; its revision was never applied.
    pub torn_frame_discarded: bool,
    /// Head revision visible after recovery.
    pub head_revision: Revision,
    /// Digest-chain head, usable to prove a shared parent with a snapshot.
    pub head_digest: u64,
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
        Ok(Self {
            grammar,
            source,
            outcome,
            reuse: ReuseLedger::default(),
            last_relex,
            faults: FaultSchedule::default(),
            journal: None,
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
    pub fn last_relex_window(&self) -> RelexWindow {
        self.last_relex
    }
    pub fn fault_schedule_mut(&mut self) -> &mut FaultSchedule {
        &mut self.faults
    }

    pub fn journal(&self) -> Option<&EditJournal> {
        self.journal.as_ref()
    }

    pub fn is_journal_open(&self) -> bool {
        self.journal.is_some()
    }

    /// Content digest of the revision currently visible in the engine. It is
    /// identical to the head frame digest when a journal is open and to the
    /// digest embedded in a version-2 snapshot, which lets a caller prove a
    /// snapshot and the journal share a common parent revision.
    pub fn current_digest(&self) -> u64 {
        revision_digest(self.grammar.identity(), self.revision(), &self.source)
    }

    /// Begin durable journaling for this engine. The current revision is
    /// published as the journal root; subsequent edits are write-ahead
    /// publications visible to `Engine::reopen`.
    pub fn open_journal(&mut self, path: impl AsRef<Path>) -> Result<(), EngineError> {
        let path = path.as_ref();
        let journal = EditJournal::create(
            path,
            self.grammar.identity(),
            self.revision(),
            &self.source,
            self.relex_record(self.last_relex),
            self.chart_summary(),
            self.forest_summary(),
        )?;
        self.journal = Some(journal);
        Ok(())
    }

    /// Reopen a journal with the default MiniLang grammar and rebuild the
    /// engine at its last complete revision.
    pub fn reopen(path: impl AsRef<Path>) -> Result<(Self, JournalRecovery), EngineError> {
        Self::reopen_with_grammar(path, minilang()?)
    }

    /// Reopen a journal against an explicit grammar and rebuild the engine at
    /// its last complete revision.
    ///
    /// A frame missing its commit/frame trailer (a crash inside an
    /// intermediate segment) is truncated and reported as a torn frame; the
    /// engine lands on the previous complete revision. Replayed revisions are
    /// validated against fresh parses, so recovery never reapplies an edit:
    /// each journal revision is checked to extend the current head and the
    /// engine's revision only advances through verified frames.
    pub fn reopen_with_grammar(
        path: impl AsRef<Path>,
        grammar: Grammar,
    ) -> Result<(Self, JournalRecovery), EngineError> {
        let path = path.as_ref();
        let length_before = fs::metadata(path)?.len();
        let journal = EditJournal::open(path)?;
        let length_after = fs::metadata(path)?.len();
        let records = journal.revisions().to_vec();
        let root = records
            .first()
            .ok_or(EngineError::Journal(JournalError::Corrupt {
                reason: "journal contains no revisions".into(),
            }))?;
        let mut engine = Self::with_grammar(root.source.clone(), grammar)?;
        if engine.grammar.identity() != root.grammar_identity {
            return Err(EngineError::Journal(JournalError::GrammarMismatch {
                journal: root.grammar_identity,
                engine: engine.grammar.identity(),
            }));
        }
        if engine.revision() != root.revision || engine.current_digest() != root.digest() {
            return Err(EngineError::Journal(JournalError::StaleBase {
                journal: root.revision,
                base: engine.revision(),
            }));
        }
        let mut replayed = Vec::new();
        for record in records.iter().skip(1) {
            // Idempotent recovery guard: a frame can only extend the head the
            // engine already holds. A second reopen meets the same verified
            // chain and never re-applies an edit.
            if record.parent_revision != Some(engine.revision()) {
                return Err(EngineError::Journal(JournalError::BrokenChain {
                    revision: record.revision,
                    expected_parent: engine.revision(),
                    actual_parent: record.parent_revision.unwrap_or(0),
                }));
            }
            let outcome = parse(&record.source, &engine.grammar, record.revision);
            let candidate = Self {
                grammar: engine.grammar.clone(),
                source: record.source.clone(),
                outcome,
                reuse: ReuseLedger::default(),
                last_relex: RelexWindow {
                    old_span: crate::lexicon::Span::new(
                        record.relex.old_start,
                        record.relex.old_end,
                    ),
                    first_token: record.relex.first_token,
                    past_last_token: record.relex.past_last_token,
                },
                faults: FaultSchedule::default(),
                journal: None,
            };
            engine.verify_revision_record(record, &candidate)?;
            replayed.push(record.revision);
            engine.source = candidate.source;
            engine.outcome = candidate.outcome;
            engine.last_relex = candidate.last_relex;
        }
        let head = journal
            .head()
            .ok_or(EngineError::Journal(JournalError::Corrupt {
                reason: "journal lost its head during reopen".into(),
            }))?;
        let head_digest = head.digest();
        if engine.current_digest() != head_digest {
            return Err(EngineError::Journal(JournalError::DigestMismatch {
                revision: head.revision,
                expected: head_digest,
                actual: engine.current_digest(),
            }));
        }
        journal.verify_chain()?;
        let head_revision = engine.revision();
        engine.journal = Some(journal);
        Ok((
            engine,
            JournalRecovery {
                journal_path: path.to_path_buf(),
                replayed,
                torn_frame_discarded: length_after < length_before,
                head_revision,
                head_digest,
            },
        ))
    }

    fn verify_revision_record(
        &self,
        record: &JournalRevision,
        candidate: &Engine,
    ) -> Result<(), EngineError> {
        if record.grammar_identity != self.grammar.identity() {
            return Err(EngineError::Journal(JournalError::GrammarMismatch {
                journal: record.grammar_identity,
                engine: self.grammar.identity(),
            }));
        }
        if candidate.revision() != record.revision {
            return Err(EngineError::Journal(JournalError::BrokenChain {
                revision: record.revision,
                expected_parent: self.revision(),
                actual_parent: record.revision.saturating_sub(1),
            }));
        }
        let actual_forest = ForestSummary::from(candidate.outcome.forest.stats());
        if actual_forest != record.forest {
            return Err(EngineError::Journal(JournalError::Corrupt {
                reason: format!(
                    "revision {} forest summary {:?} does not match rebuilt forest {:?}",
                    record.revision, record.forest, actual_forest
                ),
            }));
        }
        let actual_chart = candidate.chart_summary();
        if actual_chart != record.chart {
            return Err(EngineError::Journal(JournalError::Corrupt {
                reason: format!(
                    "revision {} chart summary {:?} does not match rebuilt chart {:?}",
                    record.revision, record.chart, actual_chart
                ),
            }));
        }
        Ok(())
    }

    fn chart_summary(&self) -> ChartSummary {
        ChartSummary {
            columns: self.outcome.chart.columns.len(),
            items: self.outcome.chart.item_count(),
        }
    }

    fn forest_summary(&self) -> ForestSummary {
        ForestSummary::from(self.outcome.forest.stats())
    }

    fn relex_record(&self, window: RelexWindow) -> RelexWindowRecord {
        RelexWindowRecord {
            old_start: window.old_span.start,
            old_end: window.old_span.end,
            first_token: window.first_token,
            past_last_token: window.past_last_token,
        }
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
        self.faults.check(FaultPoint::BeforeCommit)?;
        let journal_revision = self.build_journal_revision(
            next_revision,
            &next_source,
            vec![edit.clone()],
            relex,
            &next_outcome,
        );
        self.commit_revision(
            next_source,
            next_outcome,
            next_reuse,
            relex,
            journal_revision,
        )?;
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
        self.faults.check(FaultPoint::BeforeCommit)?;
        let first = edits.iter().min_by_key(|edit| edit.start).unwrap();
        let relex = safe_relex_window(&self.outcome.tokens, first.old_span());
        let journal_revision = self.build_journal_revision(
            next_revision,
            &next_source,
            edits.to_vec(),
            relex,
            &next_outcome,
        );
        self.commit_revision(
            next_source,
            next_outcome,
            next_reuse,
            relex,
            journal_revision,
        )?;
        Ok(&self.outcome)
    }

    /// Assemble the four mandatory segments (source change, lexical window,
    /// chart summary, forest summary) into one chained journal revision.
    fn build_journal_revision(
        &self,
        next_revision: Revision,
        next_source: &str,
        edits: Vec<Edit>,
        relex: RelexWindow,
        next_outcome: &ParseOutcome,
    ) -> JournalRevision {
        JournalRevision {
            grammar_identity: self.grammar.identity(),
            revision: next_revision,
            parent_revision: Some(self.revision()),
            parent_digest: self.current_digest(),
            source: next_source.to_string(),
            edits,
            relex: self.relex_record(relex),
            chart: ChartSummary {
                columns: next_outcome.chart.columns.len(),
                items: next_outcome.chart.item_count(),
            },
            forest: ForestSummary::from(next_outcome.forest.stats()),
        }
    }

    /// Durable commit boundary. When a journal is open the framed revision is
    /// written and synced before any in-memory field moves, so a crash at any
    /// point leaves either the old revision visible (torn frame truncated on
    /// reopen) or the complete new revision. Without a journal the engine
    /// keeps its historical in-memory transaction semantics.
    fn commit_revision(
        &mut self,
        source: String,
        outcome: ParseOutcome,
        reuse: ReuseLedger,
        relex: RelexWindow,
        journal_revision: JournalRevision,
    ) -> Result<(), EngineError> {
        if let Some(journal) = self.journal.as_mut() {
            match journal.append_with_faults(journal_revision, &mut self.faults) {
                Ok(()) => {}
                Err(AppendError::Fault(fault)) => return Err(EngineError::Fault(fault)),
                Err(AppendError::Journal(error)) => return Err(error.into()),
            }
        }
        self.source = source;
        self.outcome = outcome;
        self.reuse = reuse;
        self.last_relex = relex;
        Ok(())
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
        self.last_relex = RelexWindow {
            old_span: crate::lexicon::Span::new(0, self.source.len()),
            first_token: 0,
            past_last_token: self.outcome.tokens.len_without_eof(),
        };
        Ok(())
    }

    /// Prove that a snapshot and the journal describe the same revision
    /// state and therefore share the same parent revision. Both artifacts
    /// compute their content digest from the same three fields (grammar
    /// identity, revision, source); equal digests pin them to one state, and
    /// the journal frame's `PARENT` field names the common parent revision
    /// through its digest.
    pub fn snapshot_shares_parent_with_journal(
        &self,
        snapshot_text: &str,
    ) -> Result<SharedParentProof, EngineError> {
        let header = decode_snapshot(snapshot_text)?;
        let journal = self.journal.as_ref().ok_or(EngineError::JournalNotOpen)?;
        journal.verify_chain()?;
        let record = journal
            .revisions()
            .iter()
            .find(|record| record.revision == header.revision)
            .ok_or(EngineError::Journal(JournalError::Corrupt {
                reason: format!("journal has no revision {}", header.revision),
            }))?;
        // `decode_snapshot` already rejected a trailer mismatch, but recompute
        // the commit so the proof does not trust the parser alone.
        let snapshot_commit = snapshot_commit_digest(&header);
        let stored_commit = stored_snapshot_commit(snapshot_text);
        if Some(snapshot_commit) != stored_commit {
            return Err(EngineError::Snapshot(SnapshotError::DigestMismatch {
                expected: snapshot_commit,
                actual: stored_commit.unwrap_or(0),
            }));
        }
        let journal_digest = record.digest();
        if snapshot_commit != journal_digest
            || header.grammar_identity != record.grammar_identity
            || header.source != record.source
        {
            return Err(EngineError::Journal(JournalError::DigestMismatch {
                revision: header.revision,
                expected: journal_digest,
                actual: snapshot_commit,
            }));
        }
        Ok(SharedParentProof {
            revision: header.revision,
            parent_revision: record.parent_revision,
            grammar_identity: header.grammar_identity,
            digest: journal_digest,
        })
    }
}

/// Evidence that a snapshot and a journal frame identify one shared revision
/// and therefore share the same parent in the digest chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SharedParentProof {
    pub revision: Revision,
    pub parent_revision: Option<Revision>,
    pub grammar_identity: u64,
    pub digest: u64,
}

/// Recompute the version-2 snapshot commit digest from its header fields.
pub fn snapshot_commit_digest(header: &SnapshotHeader) -> u64 {
    let body = format!(
        "PARSEFOREST\t2\nGRAMMAR\t{:016x}\nREVISION\t{}\nSOURCE\t{}\n",
        header.grammar_identity,
        header.revision,
        crate::hex_encode(header.source.as_bytes())
    );
    crate::stable_hash(&[body.as_bytes()])
}

fn stored_snapshot_commit(text: &str) -> Option<u64> {
    let pos = text.rfind("COMMIT\t")?;
    text[pos..]
        .lines()
        .next()?
        .strip_prefix("COMMIT\t")
        .and_then(|value| u64::from_str_radix(value, 16).ok())
}
