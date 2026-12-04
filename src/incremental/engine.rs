use super::{
    apply_batch_to_source, apply_to_source, compute_reuse, Edit, EditError, FaultPoint,
    FaultSchedule, InjectedFault, ReuseLedger, SpanMap,
};
use crate::diagnostics::Diagnostic;
use crate::forest::{
    decode_snapshot, decode_verified_snapshot, encode_verified_snapshot, restore_tokens, Forest,
    LoadMode, SnapshotError, SnapshotHeader, SnapshotPayload,
};
use crate::grammar::{minilang, Grammar, GrammarError};
use crate::lexicon::{safe_relex_window, RelexWindow, Span, TokenStream};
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
        Ok(Self {
            grammar,
            source,
            outcome,
            reuse: ReuseLedger::default(),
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
        self.faults.check(FaultPoint::BeforeCommit)?;
        self.source = next_source;
        self.outcome = next_outcome;
        self.reuse = next_reuse;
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
        self.faults.check(FaultPoint::BeforeCommit)?;
        let first = edits.iter().min_by_key(|edit| edit.start).unwrap();
        self.last_relex = safe_relex_window(&self.outcome.tokens, first.old_span());
        self.source = next_source;
        self.outcome = next_outcome;
        self.reuse = next_reuse;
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
        let text = encode_verified_snapshot(
            self.grammar.identity(),
            self.revision(),
            status_name(self.status()),
            self.source(),
            self.forest(),
            self.diagnostics(),
        );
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
        self.load_with(path, LoadMode::Restore)
    }

    pub fn load_with(&mut self, path: impl AsRef<Path>, mode: LoadMode) -> Result<(), EngineError> {
        let text = fs::read_to_string(path)?;
        self.load_text_with(&text, mode)
    }

    /// Load using the default verified-restore behavior.
    pub fn load_text(&mut self, text: &str) -> Result<(), EngineError> {
        self.load_text_with(text, LoadMode::Restore)
    }

    pub fn load_text_with(&mut self, text: &str, mode: LoadMode) -> Result<(), EngineError> {
        // The next engine state is built into local values first. Only after
        // every check succeeds are the engine fields replaced, so a rejected
        // snapshot never disturbs the current revision.
        let next = match decode_snapshot_version(text)? {
            SnapshotKind::Verified(payload) => {
                self.verify_snapshot_grammar(&payload)?;
                match mode {
                    LoadMode::Restore => self.restore_outcome(payload)?,
                    LoadMode::Recompute => self.recompute_outcome(payload)?,
                }
            }
            // Historical source-only snapshots cannot be restored directly:
            // they carry no forest, so the only honest path is a full parse.
            SnapshotKind::SourceOnly(header) => {
                let identity = self.grammar.identity();
                if header.grammar_identity != identity {
                    return Err(EngineError::GrammarMismatch {
                        snapshot: header.grammar_identity,
                        engine: identity,
                    });
                }
                let outcome = parse(&header.source, &self.grammar, header.revision);
                LoadedState::from_outcome(header.source, outcome)
            }
        };
        next.commit(self);
        Ok(())
    }

    /// Confirm the payload was produced for this grammar: the grammar content
    /// identity must match and every family rule key must resolve locally.
    pub fn verify_snapshot_grammar(&self, payload: &SnapshotPayload) -> Result<(), EngineError> {
        let identity = self.grammar.identity();
        if payload.grammar_identity != identity {
            return Err(EngineError::GrammarMismatch {
                snapshot: payload.grammar_identity,
                engine: identity,
            });
        }
        // The content identity matching is not enough on its own: every saved
        // family rule key must resolve in the concrete grammar instance.
        let mut seen = std::collections::BTreeSet::new();
        for node in &payload.nodes {
            for family in &node.families {
                if seen.insert(family.rule) && self.grammar.rule(family.rule).is_err() {
                    return Err(SnapshotError::UnknownRule(family.rule).into());
                }
            }
        }
        Ok(())
    }

    fn restore_outcome(&self, payload: SnapshotPayload) -> Result<LoadedState, EngineError> {
        let status = parse_status(&payload.status)?;
        let revision = payload.revision;
        let source = payload.source.clone();
        let diagnostics = payload.diagnostics.clone();
        let forest = payload.to_forest();
        // The snapshot decoder already checked every reference and identity;
        // run the full forest validator as an independent structural pass.
        let report = forest.validate();
        if !report.is_valid() {
            return Err(SnapshotError::InvalidField("forest-structure").into());
        }
        // Re-lex only. The forest and diagnostics come straight from the
        // verified payload rather than a fresh parse.
        let tokens = restore_tokens(&source, revision);
        let outcome = ParseOutcome {
            revision,
            status,
            tokens,
            chart: crate::parser::Chart::default(),
            forest,
            diagnostics,
        };
        Ok(LoadedState::Restored { source, outcome })
    }

    fn recompute_outcome(&self, payload: SnapshotPayload) -> Result<LoadedState, EngineError> {
        let saved_status = parse_status(&payload.status)?;
        let saved_forest_digest = payload.forest_digest;
        let saved_diagnostic_digest = payload.diagnostic_digest;
        let source = payload.source.clone();
        let revision = payload.revision;
        let saved_diagnostics = payload.diagnostics.clone();
        let saved_forest = payload.to_forest();
        let outcome = parse(&source, &self.grammar, revision);

        if outcome.status != saved_status {
            return Err(SnapshotError::RecomputeMismatch {
                detail: "parse status differs".into(),
            }
            .into());
        }
        if outcome.forest.canonical_signature() != saved_forest.canonical_signature() {
            return Err(SnapshotError::RecomputeMismatch {
                detail: "canonical forest signatures differ".into(),
            }
            .into());
        }
        let mut saved_keys: Vec<_> = saved_diagnostics
            .iter()
            .map(|item| item.semantic_key())
            .collect();
        let mut fresh_keys: Vec<_> = outcome
            .diagnostics
            .iter()
            .map(|item| item.semantic_key())
            .collect();
        saved_keys.sort();
        fresh_keys.sort();
        if saved_keys != fresh_keys {
            return Err(SnapshotError::RecomputeMismatch {
                detail: "diagnostic semantic keys differ".into(),
            }
            .into());
        }
        if crate::forest::forest_digest(&outcome.forest) != saved_forest_digest {
            return Err(SnapshotError::RecomputeMismatch {
                detail: "forest digest differs".into(),
            }
            .into());
        }
        if crate::forest::diagnostic_digest(&outcome.diagnostics) != saved_diagnostic_digest {
            return Err(SnapshotError::RecomputeMismatch {
                detail: "diagnostic digest differs".into(),
            }
            .into());
        }
        Ok(LoadedState::Parsed { source, outcome })
    }
}

fn status_name(status: ParseStatus) -> &'static str {
    match status {
        ParseStatus::Complete => "complete",
        ParseStatus::Recovered => "recovered",
        ParseStatus::Failed => "failed",
    }
}

fn parse_status(name: &str) -> Result<ParseStatus, SnapshotError> {
    match name {
        "complete" => Ok(ParseStatus::Complete),
        "recovered" => Ok(ParseStatus::Recovered),
        "failed" => Ok(ParseStatus::Failed),
        other => Err(SnapshotError::UnknownStatus(other.into())),
    }
}

enum SnapshotKind {
    SourceOnly(SnapshotHeader),
    Verified(SnapshotPayload),
}

fn decode_snapshot_version(text: &str) -> Result<SnapshotKind, SnapshotError> {
    let first = text.lines().next().ok_or(SnapshotError::MissingHeader)?;
    let version = first
        .strip_prefix("PARSEFOREST\t")
        .ok_or(SnapshotError::MissingHeader)?
        .split('\t')
        .next()
        .ok_or(SnapshotError::MissingHeader)?
        .parse::<u32>()
        .map_err(|_| SnapshotError::InvalidField("version"))?;
    match version {
        2 => Ok(SnapshotKind::SourceOnly(decode_snapshot(text)?)),
        3 => Ok(SnapshotKind::Verified(decode_verified_snapshot(text)?)),
        other => Err(SnapshotError::UnsupportedVersion(other)),
    }
}

enum LoadedState {
    Parsed {
        source: String,
        outcome: ParseOutcome,
    },
    Restored {
        source: String,
        outcome: ParseOutcome,
    },
}

impl LoadedState {
    fn from_outcome(source: String, outcome: ParseOutcome) -> Self {
        Self::Parsed { source, outcome }
    }

    fn commit(self, engine: &mut Engine) {
        let (source, outcome) = match self {
            Self::Parsed { source, outcome } | Self::Restored { source, outcome } => {
                (source, outcome)
            }
        };
        let relex = RelexWindow {
            old_span: Span::new(0, source.len()),
            first_token: 0,
            past_last_token: outcome.tokens.len_without_eof(),
        };
        engine.source = source;
        engine.outcome = outcome;
        engine.reuse = ReuseLedger::default();
        engine.last_relex = relex;
    }
}
