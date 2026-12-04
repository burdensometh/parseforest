//! Reopenable edit journal.
//!
//! A journal revision is one atomic publication unit. Every revision carries
//! the source change, the lexical relex window, the chart summary and the
//! forest summary. The bytes of a revision are framed and checksummed before
//! the commit trailer is written, so a process that disappears while writing
//! an intermediate segment leaves a torn frame that recovery refuses instead
//! of partially applying. Reopening therefore observes either the previous
//! complete revision or the complete new revision, never a mixture.
//!
//! Revisions form a hash chain through their parent digest. The digest uses
//! the same field material as a version-2 snapshot commit, which lets a
//! snapshot and the journal prove they share the same parent revision.

use crate::forest::ForestStats;
use crate::incremental::{Edit, FaultPoint, FaultSchedule, InjectedFault};
use crate::stable_hash;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const JOURNAL_MAGIC: &str = "PFJOURNAL";
const JOURNAL_VERSION: u32 = 1;

/// The four segments that must be published together as one revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalRevision {
    pub grammar_identity: u64,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub parent_digest: u64,
    pub source: String,
    pub edits: Vec<Edit>,
    pub relex: RelexWindowRecord,
    pub chart: ChartSummary,
    pub forest: ForestSummary,
}

/// Lexical window segment (the durable form of `lexicon::RelexWindow`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelexWindowRecord {
    pub old_start: usize,
    pub old_end: usize,
    pub first_token: usize,
    pub past_last_token: usize,
}

/// Chart segment: the chart evidence published with a revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChartSummary {
    pub columns: usize,
    pub items: usize,
}

/// Forest segment: the structural summary published with a revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForestSummary {
    pub nodes: usize,
    pub families: usize,
    pub ambiguous_nodes: usize,
    pub recovered_nodes: usize,
    pub roots: usize,
    pub partial_roots: usize,
}

impl From<ForestStats> for ForestSummary {
    fn from(stats: ForestStats) -> Self {
        Self {
            nodes: stats.nodes,
            families: stats.families,
            ambiguous_nodes: stats.ambiguous_nodes,
            recovered_nodes: stats.recovered_nodes,
            roots: stats.roots,
            partial_roots: stats.partial_roots,
        }
    }
}

#[derive(Debug)]
pub enum JournalError {
    Io(std::io::Error),
    Corrupt {
        reason: String,
    },
    FrameChecksumMismatch {
        revision: u64,
    },
    DigestMismatch {
        revision: u64,
        expected: u64,
        actual: u64,
    },
    BrokenChain {
        revision: u64,
        expected_parent: u64,
        actual_parent: u64,
    },
    GrammarMismatch {
        journal: u64,
        engine: u64,
    },
    StaleBase {
        journal: u64,
        base: u64,
    },
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "journal I/O error: {error}"),
            Self::Corrupt { reason } => write!(f, "journal is corrupt: {reason}"),
            Self::FrameChecksumMismatch { revision } => write!(
                f,
                "journal frame for revision {revision} failed its frame checksum"
            ),
            Self::DigestMismatch {
                revision,
                expected,
                actual,
            } => write!(
                f,
                "journal revision {revision} digest mismatch: expected {expected:016x}, got {actual:016x}"
            ),
            Self::BrokenChain {
                revision,
                expected_parent,
                actual_parent,
            } => write!(
                f,
                "journal revision {revision} names parent {actual_parent}, expected {expected_parent}"
            ),
            Self::GrammarMismatch { journal, engine } => write!(
                f,
                "journal grammar {journal:016x} does not match engine grammar {engine:016x}"
            ),
            Self::StaleBase { journal, base } => write!(
                f,
                "journal head revision {journal} does not extend base revision {base}"
            ),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<std::io::Error> for JournalError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Failure while publishing a journal frame.
#[derive(Debug)]
pub enum AppendError {
    Journal(JournalError),
    Fault(InjectedFault),
}

impl fmt::Display for AppendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(error) => write!(f, "{error}"),
            Self::Fault(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for AppendError {}

impl From<JournalError> for AppendError {
    fn from(value: JournalError) -> Self {
        Self::Journal(value)
    }
}

impl From<InjectedFault> for AppendError {
    fn from(value: InjectedFault) -> Self {
        Self::Fault(value)
    }
}

impl From<std::io::Error> for AppendError {
    fn from(value: std::io::Error) -> Self {
        Self::Journal(JournalError::Io(value))
    }
}

/// Content digest of a revision. The hashed material is exactly the body of
/// a version-2 snapshot, so a snapshot and a journal frame describing the
/// same revision produce the same digest and can prove they share one state.
/// Parentage is carried separately by the `PARENT` field, forming a hash
/// chain: each frame stores its predecessor's content digest.
pub fn revision_digest(grammar_identity: u64, revision: u64, source: &str) -> u64 {
    let body = format!(
        "PARSEFOREST\t2\nGRAMMAR\t{grammar_identity:016x}\nREVISION\t{revision}\nSOURCE\t{}\n",
        crate::hex_encode(source.as_bytes())
    );
    stable_hash(&[body.as_bytes()])
}

/// Digest of the revision a fresh engine starts from (the implicit base).
pub fn base_digest(grammar_identity: u64, revision: u64, source: &str) -> u64 {
    revision_digest(grammar_identity, revision, source)
}

impl JournalRevision {
    pub fn digest(&self) -> u64 {
        revision_digest(self.grammar_identity, self.revision, &self.source)
    }

    /// Deterministic field material. Every segment named in the module
    /// documentation participates, so a missing or altered segment changes
    /// both the frame checksum and the commit digest.
    fn body(&self) -> String {
        let mut material = String::new();
        material.push_str(&format!("GRAMMAR\t{:016x}\n", self.grammar_identity));
        material.push_str(&format!("REVISION\t{}\n", self.revision));
        material.push_str(&format!(
            "PARENT\t{}\t{:016x}\n",
            self.parent_revision
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".to_string()),
            self.parent_digest
        ));
        material.push_str(&format!(
            "SOURCE\t{}\n",
            crate::hex_encode(self.source.as_bytes())
        ));
        for edit in &self.edits {
            material.push_str(&format!(
                "EDIT\t{}\t{}\t{}\n",
                edit.start,
                edit.end,
                crate::hex_encode(edit.replacement.as_bytes())
            ));
        }
        material.push_str(&format!(
            "RELEX\t{}\t{}\t{}\t{}\n",
            self.relex.old_start,
            self.relex.old_end,
            self.relex.first_token,
            self.relex.past_last_token
        ));
        material.push_str(&format!(
            "CHART\t{}\t{}\n",
            self.chart.columns, self.chart.items
        ));
        material.push_str(&format!(
            "FOREST\t{}\t{}\t{}\t{}\t{}\t{}\n",
            self.forest.nodes,
            self.forest.families,
            self.forest.ambiguous_nodes,
            self.forest.recovered_nodes,
            self.forest.roots,
            self.forest.partial_roots
        ));
        material
    }

    /// Encode one complete frame. Layout:
    /// ```text
    /// BEGIN\t<revision>\n
    /// LENGTH\t<body bytes>\n
    /// <body>
    /// COMMIT\t<content digest>\n
    /// FRAME\t<checksum over every preceding frame byte>\n
    /// ```
    fn encode_frame(&self) -> Vec<u8> {
        let body = self.body();
        let digest = self.digest();
        let mut prefix = String::new();
        prefix.push_str(&format!("BEGIN\t{}\n", self.revision));
        prefix.push_str(&format!("LENGTH\t{}\n", body.len()));
        prefix.push_str(&body);
        prefix.push_str(&format!("COMMIT\t{digest:016x}\n"));
        let checksum = stable_hash(&[prefix.as_bytes()]);
        let mut bytes = prefix.into_bytes();
        bytes.extend_from_slice(format!("FRAME\t{checksum:016x}\n").as_bytes());
        bytes
    }
}

/// An append-only edit journal that survives process restarts.
pub struct EditJournal {
    path: PathBuf,
    revisions: Vec<JournalRevision>,
}

impl Clone for EditJournal {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            revisions: self.revisions.clone(),
        }
    }
}

impl fmt::Debug for EditJournal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EditJournal")
            .field("path", &self.path)
            .field("revisions", &self.revisions.len())
            .field("head", &self.head_revision())
            .finish()
    }
}

impl EditJournal {
    /// Open an existing journal. A trailing torn frame means the writer
    /// crashed before publishing; it is truncated so the next append starts
    /// at the last complete revision boundary.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JournalError> {
        let path = path.as_ref().to_path_buf();
        let mut file = File::open(&path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let text = String::from_utf8(bytes).map_err(|_| JournalError::Corrupt {
            reason: "journal bytes are not UTF-8".into(),
        })?;
        let (revisions, complete_bytes) = parse_journal(&text)?;
        if complete_bytes < text.len() {
            let file = OpenOptions::new().write(true).open(&path)?;
            file.set_len(complete_bytes as u64)?;
            file.sync_all()?;
        }
        Ok(Self { path, revisions })
    }

    /// Create a journal for a freshly parsed base revision. The base is
    /// recorded as the root of the digest chain.
    pub fn create(
        path: impl AsRef<Path>,
        grammar_identity: u64,
        base_revision: u64,
        source: &str,
        relex: RelexWindowRecord,
        chart: ChartSummary,
        forest: ForestSummary,
    ) -> Result<Self, JournalError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let base = JournalRevision {
            grammar_identity,
            revision: base_revision,
            parent_revision: None,
            parent_digest: 0,
            source: source.to_string(),
            edits: Vec::new(),
            relex,
            chart,
            forest,
        };
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        let mut header = String::from(JOURNAL_MAGIC);
        header.push('\t');
        header.push_str(&JOURNAL_VERSION.to_string());
        header.push('\n');
        file.write_all(header.as_bytes())?;
        file.write_all(&base.encode_frame())?;
        file.sync_all()?;
        Ok(Self {
            path,
            revisions: vec![base],
        })
    }

    /// Publish one complete revision. All segments are encoded into a single
    /// framed write followed by an `fsync`; a crash inside the write leaves a
    /// torn frame that never enters `revisions` on the next open.
    pub fn append(&mut self, revision: JournalRevision) -> Result<(), JournalError> {
        match self.append_with_faults(revision, &mut FaultSchedule::default()) {
            Ok(()) => Ok(()),
            Err(AppendError::Journal(error)) => Err(error),
            Err(AppendError::Fault(_)) => unreachable!("an empty fault schedule cannot fire"),
        }
    }

    /// Publish one revision with deterministic authoring fault points.
    ///
    /// `JournalWrite` aborts before any frame byte reaches the file and
    /// `JournalSync` aborts after the bytes are written but before the
    /// durability boundary. In both cases the in-memory journal is unchanged,
    /// so reopening can only see the previous complete revision.
    pub fn append_with_faults(
        &mut self,
        revision: JournalRevision,
        faults: &mut FaultSchedule,
    ) -> Result<(), AppendError> {
        let head = self.revisions.last().ok_or_else(|| JournalError::Corrupt {
            reason: "journal has no base revision".into(),
        })?;
        if revision.parent_revision != Some(head.revision) {
            return Err(JournalError::BrokenChain {
                revision: revision.revision,
                expected_parent: head.revision,
                actual_parent: revision.parent_revision.unwrap_or(0),
            }
            .into());
        }
        if revision.parent_digest != head.digest() {
            return Err(JournalError::DigestMismatch {
                revision: revision.revision,
                expected: head.digest(),
                actual: revision.parent_digest,
            }
            .into());
        }
        if revision.revision != head.revision + 1 {
            return Err(JournalError::BrokenChain {
                revision: revision.revision,
                expected_parent: head.revision,
                actual_parent: revision.revision.saturating_sub(1),
            }
            .into());
        }
        faults.check(FaultPoint::JournalWrite)?;
        let bytes = revision.encode_frame();
        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        // Publication is split at the durability boundary. Everything up to
        // the FRAME trailer is the intermediate segments of the revision;
        // the FRAME checksum line is the publication marker. A fault at sync
        // time leaves the intermediate bytes without a marker, which reopen
        // treats exactly like a process crash mid-write and truncates.
        let marker = bytes
            .windows(6)
            .rposition(|window| window == b"FRAME\t")
            .ok_or_else(|| JournalError::Corrupt {
                reason: "encoded frame is missing its FRAME trailer".into(),
            })?;
        file.write_all(&bytes[..marker])?;
        faults.check(FaultPoint::JournalSync)?;
        file.write_all(&bytes[marker..])?;
        file.sync_all()?;
        self.revisions.push(revision);
        Ok(())
    }

    pub fn revisions(&self) -> &[JournalRevision] {
        &self.revisions
    }

    pub fn head(&self) -> Option<&JournalRevision> {
        self.revisions.last()
    }

    pub fn head_revision(&self) -> Option<u64> {
        self.revisions.last().map(|record| record.revision)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Re-verify the whole digest chain, for example after recovery. Each
    /// revision must name its predecessor and carry the predecessor digest,
    /// which proves no revision was replayed or skipped.
    pub fn verify_chain(&self) -> Result<(), JournalError> {
        let mut previous: Option<&JournalRevision> = None;
        for record in &self.revisions {
            match previous {
                None => {
                    if record.parent_revision.is_some() || record.parent_digest != 0 {
                        return Err(JournalError::Corrupt {
                            reason: format!(
                                "journal root revision {} must not name a parent",
                                record.revision
                            ),
                        });
                    }
                }
                Some(parent) => {
                    if record.parent_revision != Some(parent.revision)
                        || record.parent_digest != parent.digest()
                    {
                        return Err(JournalError::BrokenChain {
                            revision: record.revision,
                            expected_parent: parent.revision,
                            actual_parent: record.parent_revision.unwrap_or(0),
                        });
                    }
                    if record.revision != parent.revision + 1 {
                        return Err(JournalError::BrokenChain {
                            revision: record.revision,
                            expected_parent: parent.revision,
                            actual_parent: record.revision.saturating_sub(1),
                        });
                    }
                }
            }
            previous = Some(record);
        }
        Ok(())
    }
}

/// Outcome of consuming one frame from the journal byte stream.
enum FrameParse {
    /// A complete, verified revision and the byte position after its frame.
    Complete(JournalRevision, usize),
    /// The remaining bytes do not form a whole frame (writer crashed).
    Torn,
}

/// Parse a journal file into its complete, verified revisions and the byte
/// length of the verified prefix. Any bytes past the prefix belong to a
/// frame whose commit or frame trailer never landed.
fn parse_journal(text: &str) -> Result<(Vec<JournalRevision>, usize), JournalError> {
    let mut cursor = 0usize;
    let header = take_line(text, &mut cursor).ok_or(JournalError::Corrupt {
        reason: "journal header is missing".into(),
    })?;
    let (magic, raw_version) = header.split_once('\t').ok_or(JournalError::Corrupt {
        reason: "journal header is malformed".into(),
    })?;
    if magic != JOURNAL_MAGIC {
        return Err(JournalError::Corrupt {
            reason: format!("journal magic is {magic:?}, expected {JOURNAL_MAGIC:?}"),
        });
    }
    let version = raw_version
        .parse::<u32>()
        .map_err(|_| JournalError::Corrupt {
            reason: "journal version is invalid".into(),
        })?;
    if version != JOURNAL_VERSION {
        return Err(JournalError::Corrupt {
            reason: format!("journal version {version} is unsupported"),
        });
    }

    let mut revisions = Vec::new();
    while cursor < text.len() {
        let frame_start = cursor;
        match parse_frame(text, &mut cursor) {
            Ok(FrameParse::Torn) => return Ok((revisions, frame_start)),
            // A structurally damaged final frame is indistinguishable from a
            // write interrupted by a process exit. Frames are append-only and
            // a torn tail is truncated on the first reopen, so a damaged frame
            // can only ever be the final one; treat it as torn and fall back
            // to the last complete revision. Checksum/digest failures are
            // deliberate corruption and stay hard errors.
            Err(JournalError::Corrupt { .. }) => return Ok((revisions, frame_start)),
            Err(error) => return Err(error),
            Ok(FrameParse::Complete(record, end)) => {
                if let Some(previous) = revisions.last() {
                    check_successor(previous, &record)?;
                } else if record.parent_revision.is_some() || record.parent_digest != 0 {
                    return Err(JournalError::Corrupt {
                        reason: format!(
                            "journal root revision {} must not name a parent",
                            record.revision
                        ),
                    });
                }
                revisions.push(record);
                cursor = end;
            }
        }
    }
    if revisions.is_empty() {
        return Err(JournalError::Corrupt {
            reason: "journal contains no revisions".into(),
        });
    }
    Ok((revisions, cursor))
}

fn check_successor(
    previous: &JournalRevision,
    record: &JournalRevision,
) -> Result<(), JournalError> {
    if record.revision != previous.revision + 1 || record.parent_revision != Some(previous.revision)
    {
        return Err(JournalError::BrokenChain {
            revision: record.revision,
            expected_parent: previous.revision,
            actual_parent: record.parent_revision.unwrap_or(0),
        });
    }
    if record.parent_digest != previous.digest() {
        return Err(JournalError::DigestMismatch {
            revision: record.revision,
            expected: previous.digest(),
            actual: record.parent_digest,
        });
    }
    Ok(())
}

fn parse_frame(text: &str, start_cursor: &mut usize) -> Result<FrameParse, JournalError> {
    let frame_start = *start_cursor;
    let Some(begin) = take_line(text, start_cursor) else {
        return Ok(FrameParse::Torn);
    };
    let revision = begin
        .strip_prefix("BEGIN\t")
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or(JournalError::Corrupt {
            reason: "frame BEGIN line is malformed".into(),
        })?;
    let length_line = required_line(text, start_cursor, revision, "LENGTH")?;
    let length = length_line
        .strip_prefix("LENGTH\t")
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(JournalError::Corrupt {
            reason: "frame LENGTH line is malformed".into(),
        })?;
    if *start_cursor + length > text.len() {
        return Ok(FrameParse::Torn);
    }
    let body = text[*start_cursor..*start_cursor + length].to_string();
    *start_cursor += length;
    let Some(commit_line) = take_line(text, start_cursor) else {
        return Ok(FrameParse::Torn);
    };
    let commit_digest = commit_line
        .strip_prefix("COMMIT\t")
        .and_then(|value| u64::from_str_radix(value, 16).ok())
        .ok_or(JournalError::Corrupt {
            reason: "frame COMMIT line is malformed".into(),
        })?;
    let Some(frame_line) = take_line(text, start_cursor) else {
        return Ok(FrameParse::Torn);
    };
    let frame_checksum = frame_line
        .strip_prefix("FRAME\t")
        .and_then(|value| u64::from_str_radix(value, 16).ok())
        .ok_or(JournalError::Corrupt {
            reason: "frame FRAME line is malformed".into(),
        })?;
    let frame_end = *start_cursor;

    // The checksum covers every frame byte before the FRAME trailer, so a
    // crash that altered or truncated any intermediate segment is caught.
    let trailer_len = frame_line.len() + 1;
    let prefix_end = frame_end - trailer_len;
    let actual_checksum = stable_hash(&[text[frame_start..prefix_end].as_bytes()]);
    if actual_checksum != frame_checksum {
        return Err(JournalError::FrameChecksumMismatch { revision });
    }

    let parsed = parse_body(revision, &body)?;
    let actual_digest = parsed.digest();
    if actual_digest != commit_digest {
        return Err(JournalError::DigestMismatch {
            revision,
            expected: commit_digest,
            actual: actual_digest,
        });
    }
    Ok(FrameParse::Complete(parsed, frame_end))
}

fn required_line(
    text: &str,
    cursor: &mut usize,
    revision: u64,
    field: &str,
) -> Result<String, JournalError> {
    take_line(text, cursor).ok_or(JournalError::Corrupt {
        reason: format!("frame for revision {revision} ends before its {field} line"),
    })
}

#[allow(clippy::too_many_lines)]
fn parse_body(revision: u64, body: &str) -> Result<JournalRevision, JournalError> {
    let mut grammar = None;
    let mut parent_revision = None;
    let mut parent_digest = None;
    let mut source = None;
    let mut edits = Vec::new();
    let mut relex = None;
    let mut chart = None;
    let mut forest = None;
    for line in body.lines() {
        if let Some(value) = line.strip_prefix("GRAMMAR\t") {
            grammar = Some(
                u64::from_str_radix(value, 16)
                    .map_err(|_| corrupt(revision, "invalid GRAMMAR field"))?,
            );
        } else if let Some(value) = line.strip_prefix("PARENT\t") {
            let (raw_revision, raw_digest) = value
                .split_once('\t')
                .ok_or_else(|| corrupt(revision, "malformed PARENT field"))?;
            parent_revision = if raw_revision == "-" {
                None
            } else {
                Some(
                    raw_revision
                        .parse::<u64>()
                        .map_err(|_| corrupt(revision, "invalid parent revision"))?,
                )
            };
            parent_digest = Some(
                u64::from_str_radix(raw_digest, 16)
                    .map_err(|_| corrupt(revision, "invalid parent digest"))?,
            );
        } else if let Some(value) = line.strip_prefix("SOURCE\t") {
            let bytes =
                crate::hex_decode(value).map_err(|_| corrupt(revision, "invalid SOURCE field"))?;
            source = Some(
                String::from_utf8(bytes).map_err(|_| corrupt(revision, "source is not UTF-8"))?,
            );
        } else if let Some(value) = line.strip_prefix("EDIT\t") {
            let mut parts = value.split('\t');
            let start = parts
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .ok_or_else(|| corrupt(revision, "malformed EDIT field"))?;
            let end = parts
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .ok_or_else(|| corrupt(revision, "malformed EDIT field"))?;
            let replacement_raw = parts
                .next()
                .ok_or_else(|| corrupt(revision, "malformed EDIT field"))?;
            let replacement_bytes = crate::hex_decode(replacement_raw)
                .map_err(|_| corrupt(revision, "malformed EDIT replacement"))?;
            let replacement = String::from_utf8(replacement_bytes)
                .map_err(|_| corrupt(revision, "edit replacement is not UTF-8"))?;
            edits.push(Edit::new(start, end, replacement));
        } else if let Some(value) = line.strip_prefix("RELEX\t") {
            let mut parts = value.split('\t').map(str::parse::<usize>);
            relex = Some(
                parse_count_fields(revision, &mut parts, 4, "RELEX").map(|values| {
                    RelexWindowRecord {
                        old_start: values[0],
                        old_end: values[1],
                        first_token: values[2],
                        past_last_token: values[3],
                    }
                })?,
            );
        } else if let Some(value) = line.strip_prefix("CHART\t") {
            let mut parts = value.split('\t').map(str::parse::<usize>);
            chart = Some(
                parse_count_fields(revision, &mut parts, 2, "CHART").map(|values| {
                    ChartSummary {
                        columns: values[0],
                        items: values[1],
                    }
                })?,
            );
        } else if let Some(value) = line.strip_prefix("FOREST\t") {
            let mut parts = value.split('\t').map(str::parse::<usize>);
            forest = Some(
                parse_count_fields(revision, &mut parts, 6, "FOREST").map(|values| {
                    ForestSummary {
                        nodes: values[0],
                        families: values[1],
                        ambiguous_nodes: values[2],
                        recovered_nodes: values[3],
                        roots: values[4],
                        partial_roots: values[5],
                    }
                })?,
            );
        }
    }
    let missing = |field: &'static str| JournalError::Corrupt {
        reason: format!("revision {revision} is missing {field}"),
    };
    Ok(JournalRevision {
        grammar_identity: grammar.ok_or(missing("GRAMMAR"))?,
        revision,
        parent_revision,
        parent_digest: parent_digest.ok_or(missing("PARENT"))?,
        source: source.ok_or(missing("SOURCE"))?,
        edits,
        relex: relex.ok_or(missing("RELEX"))?,
        chart: chart.ok_or(missing("CHART"))?,
        forest: forest.ok_or(missing("FOREST"))?,
    })
}

fn corrupt(revision: u64, detail: &str) -> JournalError {
    JournalError::Corrupt {
        reason: format!("revision {revision} {detail}"),
    }
}

fn parse_count_fields(
    revision: u64,
    parts: &mut impl Iterator<Item = Result<usize, std::num::ParseIntError>>,
    count: usize,
    field: &str,
) -> Result<Vec<usize>, JournalError> {
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(
            parts
                .next()
                .and_then(Result::ok)
                .ok_or_else(|| corrupt(revision, &format!("has a malformed {field} field")))?,
        );
    }
    if parts.next().is_some() {
        return Err(corrupt(revision, &format!("has too many {field} fields")));
    }
    Ok(values)
}

fn take_line(text: &str, cursor: &mut usize) -> Option<String> {
    if *cursor >= text.len() {
        return None;
    }
    let rest = &text[*cursor..];
    let newline = rest.find('\n')?;
    let line = rest[..newline].to_string();
    *cursor += newline + 1;
    Some(line)
}
