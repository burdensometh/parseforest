use crate::diagnostics::{Diagnostic, DiagnosticCode, RecoveryAction, Severity};
use crate::forest::{Forest, Node, NodeId, NodeKind, PackedFamily};
use crate::lexicon::{lex, Span, TokenKind};
use crate::stable_hash;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const SOURCE_ONLY_SNAPSHOT_VERSION: u32 = 2;
pub const VERIFIED_SNAPSHOT_VERSION: u32 = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotHeader {
    pub version: u32,
    pub grammar_identity: u64,
    pub revision: u64,
    pub source: String,
}

/// How a verified snapshot should be turned back into engine state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadMode {
    /// Materialize the normalized forest and diagnostics saved in the snapshot.
    Restore,
    /// Re-parse the source from scratch and compare every item against the
    /// saved payload before committing.
    Recompute,
}

/// A decoded version 3 snapshot: normalized forest, diagnostics, and the
/// committed source summaries. Every reference has already been resolved and
/// every digest has already been verified before this value is returned.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotPayload {
    pub version: u32,
    pub grammar_identity: u64,
    pub revision: u64,
    pub status: String,
    pub source: String,
    pub source_hash: u64,
    pub source_len: usize,
    pub forest_digest: u64,
    pub diagnostic_digest: u64,
    pub roots: Vec<NodeId>,
    pub partial_roots: Vec<NodeId>,
    pub nodes: Vec<Node>,
    pub diagnostics: Vec<Diagnostic>,
}

impl SnapshotPayload {
    pub fn to_forest(&self) -> Forest {
        Forest {
            revision: self.revision,
            source_len: self.source_len,
            grammar_identity: self.grammar_identity,
            nodes: self
                .nodes
                .iter()
                .map(|node| (node.id, node.clone()))
                .collect(),
            roots: self.roots.clone(),
            partial_roots: self.partial_roots.clone(),
        }
    }

    pub fn into_forest(self) -> Forest {
        let mut nodes = BTreeMap::new();
        for node in self.nodes {
            nodes.insert(node.id, node);
        }
        Forest {
            revision: self.revision,
            source_len: self.source_len,
            grammar_identity: self.grammar_identity,
            nodes,
            roots: self.roots,
            partial_roots: self.partial_roots,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SnapshotError {
    MissingHeader,
    UnsupportedVersion(u32),
    MissingField(&'static str),
    InvalidField(&'static str),
    InvalidUtf8,
    MissingCommit,
    DigestMismatch {
        expected: u64,
        actual: u64,
    },
    UnknownNodeKind(String),
    UnknownTokenKind(String),
    UnknownDiagnosticCode(String),
    UnknownSeverity(String),
    UnknownStatus(String),
    UnknownRule(u64),
    DuplicateNode(NodeId),
    DuplicateFamily {
        node: NodeId,
        family: u64,
    },
    MissingRoot(NodeId),
    MissingChild {
        parent: NodeId,
        family: u64,
        child: NodeId,
    },
    ChildOutsideParent {
        parent: NodeId,
        child: NodeId,
    },
    EmptyBranch(NodeId),
    LeafHasFamilies(NodeId),
    BranchHasTokenText(NodeId),
    LeafMissingTokenText(NodeId),
    SpanOutOfRange {
        id: NodeId,
        end: usize,
        source_len: usize,
    },
    InvalidSpan(NodeId),
    UnreachableNode(NodeId),
    Cycle(NodeId),
    IdentityMismatch {
        kind: &'static str,
        id: u64,
        recomputed: u64,
    },
    ForestDigestMismatch {
        expected: u64,
        actual: u64,
    },
    DiagnosticDigestMismatch {
        expected: u64,
        actual: u64,
    },
    SourceDigestMismatch {
        expected: u64,
        actual: u64,
    },
    SourceLengthMismatch {
        expected: usize,
        actual: usize,
    },
    DiagnosticSpanOutOfRange {
        end: usize,
        source_len: usize,
    },
    RecomputeMismatch {
        detail: String,
    },
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHeader => f.write_str("snapshot header is missing"),
            Self::UnsupportedVersion(version) => {
                write!(f, "snapshot version {version} is unsupported")
            }
            Self::MissingField(field) => write!(f, "snapshot field {field} is missing"),
            Self::InvalidField(field) => write!(f, "snapshot field {field} is invalid"),
            Self::InvalidUtf8 => f.write_str("snapshot source is not UTF-8"),
            Self::MissingCommit => f.write_str("snapshot commit trailer is missing"),
            Self::DigestMismatch { expected, actual } => write!(
                f,
                "snapshot digest mismatch: expected {expected:016x}, got {actual:016x}"
            ),
            Self::UnknownNodeKind(name) => write!(f, "unknown node kind {name}"),
            Self::UnknownTokenKind(name) => write!(f, "unknown token kind {name}"),
            Self::UnknownDiagnosticCode(name) => write!(f, "unknown diagnostic code {name}"),
            Self::UnknownSeverity(name) => write!(f, "unknown severity {name}"),
            Self::UnknownStatus(name) => write!(f, "unknown parse status {name}"),
            Self::UnknownRule(key) => {
                write!(f, "snapshot family references unknown rule {key:016x}")
            }
            Self::DuplicateNode(id) => write!(f, "snapshot repeats node {id:016x}"),
            Self::DuplicateFamily { node, family } => {
                write!(f, "node {node:016x} repeats family {family:016x}")
            }
            Self::MissingRoot(id) => write!(f, "root {id:016x} is missing from node table"),
            Self::MissingChild {
                parent,
                family,
                child,
            } => write!(
                f,
                "node {parent:016x} family {family:016x} references missing child {child:016x}"
            ),
            Self::ChildOutsideParent { parent, child } => {
                write!(f, "child {child:016x} lies outside parent {parent:016x}")
            }
            Self::EmptyBranch(id) => write!(f, "branch {id:016x} has no families"),
            Self::LeafHasFamilies(id) => write!(f, "leaf {id:016x} has packed families"),
            Self::BranchHasTokenText(id) => write!(f, "branch {id:016x} carries token text"),
            Self::LeafMissingTokenText(id) => write!(f, "leaf {id:016x} is missing token text"),
            Self::SpanOutOfRange {
                id,
                end,
                source_len,
            } => write!(
                f,
                "node {id:016x} ends at {end} beyond source length {source_len}"
            ),
            Self::InvalidSpan(id) => write!(f, "node {id:016x} has an inverted span"),
            Self::UnreachableNode(id) => write!(f, "node {id:016x} is unreachable from any root"),
            Self::Cycle(id) => write!(f, "snapshot forest contains a cycle at node {id:016x}"),
            Self::IdentityMismatch {
                kind,
                id,
                recomputed,
            } => write!(
                f,
                "{kind} identity drift: saved {id:016x} but recomputed {recomputed:016x}"
            ),
            Self::ForestDigestMismatch { expected, actual } => write!(
                f,
                "forest digest drift: saved {expected:016x}, recomputed {actual:016x}"
            ),
            Self::DiagnosticDigestMismatch { expected, actual } => write!(
                f,
                "diagnostic digest drift: saved {expected:016x}, recomputed {actual:016x}"
            ),
            Self::SourceDigestMismatch { expected, actual } => write!(
                f,
                "source digest drift: saved {expected:016x}, recomputed {actual:016x}"
            ),
            Self::SourceLengthMismatch { expected, actual } => {
                write!(f, "source length drift: saved {expected}, actual {actual}")
            }
            Self::DiagnosticSpanOutOfRange { end, source_len } => {
                write!(
                    f,
                    "diagnostic ends at {end} beyond source length {source_len}"
                )
            }
            Self::RecomputeMismatch { detail } => {
                write!(f, "recomputed parse diverges from snapshot: {detail}")
            }
        }
    }
}

impl std::error::Error for SnapshotError {}

type SnapshotResult<T> = Result<T, SnapshotError>;

fn invalid(field: &'static str) -> SnapshotError {
    SnapshotError::InvalidField(field)
}

fn parse_hex_id(value: &str, field: &'static str) -> SnapshotResult<u64> {
    u64::from_str_radix(value, 16).map_err(|_| invalid(field))
}

fn parse_usize(value: &str, field: &'static str) -> SnapshotResult<usize> {
    value.parse::<usize>().map_err(|_| invalid(field))
}

fn parse_bool(value: &str, field: &'static str) -> SnapshotResult<bool> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid(field)),
    }
}

fn hex_to_string(value: &str, field: &'static str) -> SnapshotResult<String> {
    let bytes = crate::hex_decode(value).map_err(|_| invalid(field))?;
    String::from_utf8(bytes).map_err(|_| SnapshotError::InvalidUtf8)
}

fn join_ids(ids: &[u64]) -> String {
    ids.iter()
        .map(|id| format!("{id:016x}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_id_list(value: &str, field: &'static str) -> SnapshotResult<Vec<NodeId>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|item| parse_hex_id(item, field))
        .collect()
}

// ---------------------------------------------------------------------------
// Digest materialization. The same material strings are used when saving and
// when verifying a load, so any drift in nodes, families, or diagnostics is
// detectable even when the COMMIT trailer has been forged or recomputed.
// ---------------------------------------------------------------------------

pub(crate) fn forest_material(forest: &Forest) -> String {
    let mut material = format!(
        "{}:{}:{:016x}:{}:{}",
        forest.revision,
        forest.source_len,
        forest.grammar_identity,
        join_ids(&forest.roots),
        join_ids(&forest.partial_roots)
    );
    for node in forest.nodes.values() {
        material.push_str(&format!(
            "|{:016x}:{}:{}:{}:{}",
            node.id,
            node.kind.name(),
            node.span.start,
            node.span.end,
            node.recovered
        ));
        if let Some(text) = &node.token_text {
            material.push_str(&crate::hex_encode(text.as_bytes()));
        }
        for family in &node.families {
            material.push_str(&format!(
                "/{:016x}:{:016x}:{}:{}:{}:{}:{}",
                family.id,
                family.rule,
                family
                    .split
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".into()),
                family.precedence,
                family.recovery_cost,
                crate::hex_encode(family.label.as_bytes()),
                join_ids(&family.children)
            ));
        }
    }
    material
}

pub fn forest_digest(forest: &Forest) -> u64 {
    stable_hash(&[forest_material(forest).as_bytes()])
}

/// Content digest of a single node, independent of its (merge-time, possibly
/// opaque) node id. Family ids are themselves content-addressed, so hashing
/// their sorted ids together with the node fields detects any change to the
/// node's kind, span, recovery flag, token text, or family set.
pub fn node_content_digest(node: &Node) -> u64 {
    let mut family_ids: Vec<u64> = node.families.iter().map(|family| family.id).collect();
    family_ids.sort_unstable();
    let material = format!(
        "{}:{}:{}:{}:{}:{}",
        node.kind.name(),
        node.span.start,
        node.span.end,
        node.recovered,
        crate::hex_encode(node.token_text.as_deref().unwrap_or("").as_bytes()),
        family_ids
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    );
    stable_hash(&[material.as_bytes()])
}

pub(crate) fn diagnostic_material(diagnostics: &[Diagnostic]) -> String {
    let mut rows: Vec<String> = diagnostics
        .iter()
        .map(|diagnostic| {
            format!(
                "{}:{}:{}:{}:{}:{}:{}:{}:{}",
                diagnostic.code.as_str(),
                diagnostic.severity.name(),
                diagnostic.span.start,
                diagnostic.span.end,
                crate::hex_encode(diagnostic.message.as_bytes()),
                diagnostic
                    .expected
                    .iter()
                    .map(|kind| kind.name())
                    .collect::<Vec<_>>()
                    .join(","),
                diagnostic.action.describe(),
                diagnostic
                    .related_root
                    .map(|id| format!("{id:016x}"))
                    .unwrap_or_default(),
                diagnostic.revision
            )
        })
        .collect();
    rows.sort();
    rows.join("|")
}

pub fn diagnostic_digest(diagnostics: &[Diagnostic]) -> u64 {
    stable_hash(&[diagnostic_material(diagnostics).as_bytes()])
}

// ---------------------------------------------------------------------------
// Version 3 encoding.
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn encode_verified_snapshot(
    grammar_identity: u64,
    revision: u64,
    status: &str,
    source: &str,
    forest: &Forest,
    diagnostics: &[Diagnostic],
) -> String {
    let source_hash = stable_hash(&[source.as_bytes()]);
    let f_digest = forest_digest(forest);
    let d_digest = diagnostic_digest(diagnostics);
    let mut body = String::new();
    body.push_str(&format!("PARSEFOREST\t{VERIFIED_SNAPSHOT_VERSION}\n"));
    body.push_str(&format!(
        "META\t{grammar_identity:016x}\t{revision}\t{status}\n"
    ));
    body.push_str(&format!(
        "SUMMARY\t{}\t{source_hash:016x}\t{f_digest:016x}\t{d_digest:016x}\n",
        source.len()
    ));
    body.push_str(&format!("ROOTS\t{}\n", join_ids(&forest.roots)));
    body.push_str(&format!("PARTIAL\t{}\n", join_ids(&forest.partial_roots)));
    for node in forest.nodes.values() {
        body.push_str(&format!(
            "NODE\t{:016x}\t{:016x}\t{}\t{}\t{}\t{}\t{}\n",
            node.id,
            node_content_digest(node),
            node.kind.name(),
            node.span.start,
            node.span.end,
            node.recovered,
            crate::hex_encode(node.token_text.as_deref().unwrap_or("").as_bytes())
        ));
        for family in &node.families {
            body.push_str(&format!(
                "FAMILY\t{:016x}\t{:016x}\t{:016x}\t{}\t{}\t{}\t{}\t{}\n",
                node.id,
                family.id,
                family.rule,
                family
                    .split
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".into()),
                family.precedence,
                family.recovery_cost,
                crate::hex_encode(family.label.as_bytes()),
                join_ids(&family.children)
            ));
        }
    }
    for diagnostic in diagnostics {
        body.push_str(&format!(
            "DIAG\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            diagnostic.code.as_str(),
            diagnostic.severity.name(),
            diagnostic.span.start,
            diagnostic.span.end,
            crate::hex_encode(diagnostic.message.as_bytes()),
            diagnostic
                .expected
                .iter()
                .map(|kind| kind.name())
                .collect::<Vec<_>>()
                .join(","),
            diagnostic.action.describe(),
            diagnostic
                .related_root
                .map(|id| format!("{id:016x}"))
                .unwrap_or_default(),
            diagnostic.revision
        ));
    }
    body.push_str(&format!(
        "SOURCE\t{}\n",
        crate::hex_encode(source.as_bytes())
    ));
    let commit = stable_hash(&[body.as_bytes()]);
    body.push_str(&format!("COMMIT\t{commit:016x}\n"));
    body
}

// ---------------------------------------------------------------------------
// Version 2 (source-only) encoding, retained only so callers can recognize
// the historical layout. All new writes use version 3.
// ---------------------------------------------------------------------------

pub fn encode_snapshot(header: &SnapshotHeader) -> String {
    let body = format!(
        "PARSEFOREST\t{}\nGRAMMAR\t{:016x}\nREVISION\t{}\nSOURCE\t{}\n",
        header.version,
        header.grammar_identity,
        header.revision,
        crate::hex_encode(header.source.as_bytes())
    );
    let digest = stable_hash(&[body.as_bytes()]);
    format!("{body}COMMIT\t{digest:016x}\n")
}

/// Split a snapshot into its committed body and trailer, verifying the
/// trailer. Both version 2 and version 3 layouts use the same convention:
/// the COMMIT line hashes every byte that precedes it.
fn split_commit(text: &str) -> SnapshotResult<&str> {
    let commit_pos = text.find("COMMIT\t").ok_or(SnapshotError::MissingCommit)?;
    let body = &text[..commit_pos];
    let commit_line = text[commit_pos..]
        .lines()
        .next()
        .ok_or(SnapshotError::MissingCommit)?;
    let expected = parse_hex_id(
        commit_line
            .strip_prefix("COMMIT\t")
            .ok_or(SnapshotError::MissingCommit)?,
        "COMMIT",
    )?;
    let actual = stable_hash(&[body.as_bytes()]);
    if expected != actual {
        return Err(SnapshotError::DigestMismatch { expected, actual });
    }
    // The COMMIT line must be the final record: at most one terminating
    // newline may follow it. Any other byte (extra newlines, spaces, garbage)
    // is tail corruption and invalidates the snapshot.
    let trailer_end = commit_pos + commit_line.len();
    match &text[trailer_end..] {
        "" | "\n" | "\r\n" => {}
        _ => return Err(invalid("trailer")),
    }
    Ok(body)
}

/// Decode a version 2 source-only snapshot.
pub fn decode_snapshot(text: &str) -> Result<SnapshotHeader, SnapshotError> {
    let body = split_commit(text)?;
    let mut lines = body.lines();
    let header = lines.next().ok_or(SnapshotError::MissingHeader)?;
    let version = header
        .strip_prefix("PARSEFOREST\t")
        .ok_or(SnapshotError::MissingHeader)?
        .parse::<u32>()
        .map_err(|_| invalid("version"))?;
    if version != SOURCE_ONLY_SNAPSHOT_VERSION {
        return Err(SnapshotError::UnsupportedVersion(version));
    }
    let mut grammar = None;
    let mut revision = None;
    let mut source = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("GRAMMAR\t") {
            grammar = Some(parse_hex_id(value, "GRAMMAR")?);
        } else if let Some(value) = line.strip_prefix("REVISION\t") {
            revision = Some(parse_usize(value, "REVISION")? as u64);
        } else if let Some(value) = line.strip_prefix("SOURCE\t") {
            source = Some(hex_to_string(value, "SOURCE")?);
        } else {
            return Err(invalid("record"));
        }
    }
    Ok(SnapshotHeader {
        version,
        grammar_identity: grammar.ok_or(SnapshotError::MissingField("GRAMMAR"))?,
        revision: revision.ok_or(SnapshotError::MissingField("REVISION"))? as u64,
        source: source.ok_or(SnapshotError::MissingField("SOURCE"))?,
    })
}

// ---------------------------------------------------------------------------
// Version 3 decoding and verification.
// ---------------------------------------------------------------------------

struct RawFamily {
    id: u64,
    rule: u64,
    split: Option<usize>,
    precedence: u16,
    recovery_cost: u16,
    label: String,
    children: Vec<NodeId>,
}

struct RawNode {
    id: NodeId,
    content_digest: u64,
    kind: NodeKind,
    start: usize,
    end: usize,
    recovered: bool,
    token_text: Option<String>,
    families: Vec<RawFamily>,
}

fn severity_from_name(name: &str) -> SnapshotResult<Severity> {
    match name {
        "error" => Ok(Severity::Error),
        "warning" => Ok(Severity::Warning),
        "note" => Ok(Severity::Note),
        other => Err(SnapshotError::UnknownSeverity(other.into())),
    }
}

fn diagnostic_code_from_str(name: &str) -> SnapshotResult<DiagnosticCode> {
    const ALL: [DiagnosticCode; 10] = [
        DiagnosticCode::InvalidCharacter,
        DiagnosticCode::MissingExpression,
        DiagnosticCode::MissingIdentifier,
        DiagnosticCode::MissingEquals,
        DiagnosticCode::MissingRightParen,
        DiagnosticCode::MissingSemicolon,
        DiagnosticCode::UnexpectedToken,
        DiagnosticCode::EmptyArgument,
        DiagnosticCode::UnclosedCall,
        DiagnosticCode::SnapshotRejected,
    ];
    ALL.into_iter()
        .find(|code| code.as_str() == name)
        .ok_or_else(|| SnapshotError::UnknownDiagnosticCode(name.into()))
}

fn parse_action(text: &str) -> SnapshotResult<RecoveryAction> {
    if text == "none" {
        return Ok(RecoveryAction::None);
    }
    if let Some(rest) = text.strip_prefix("insert:") {
        let (kind_name, at) = rest.rsplit_once('@').ok_or(invalid("DIAG.action"))?;
        let kind = TokenKind::from_name(kind_name)
            .ok_or_else(|| SnapshotError::UnknownTokenKind(kind_name.into()))?;
        let at = parse_usize(at, "DIAG.action")?;
        return Ok(RecoveryAction::Insert { kind, at });
    }
    if let Some(rest) = text.strip_prefix("skip:") {
        let (start, end) = rest.split_once("..").ok_or(invalid("DIAG.action"))?;
        return Ok(RecoveryAction::Skip {
            span: Span::new(
                parse_usize(start, "DIAG.action")?,
                parse_usize(end, "DIAG.action")?,
            ),
        });
    }
    if let Some(rest) = text.strip_prefix("resume-token:") {
        return Ok(RecoveryAction::ResumeAt {
            token_index: parse_usize(rest, "DIAG.action")?,
        });
    }
    Err(invalid("DIAG.action"))
}

fn parse_split(value: &str) -> SnapshotResult<Option<usize>> {
    if value == "-" {
        Ok(None)
    } else {
        Ok(Some(parse_usize(value, "FAMILY.split")?))
    }
}

/// Decode and fully verify a version 3 snapshot. On success every node,
/// family, diagnostic, and summary has been checked against the committed
/// source. No engine state is touched by this function.
pub fn decode_verified_snapshot(text: &str) -> Result<SnapshotPayload, SnapshotError> {
    let body = split_commit(text)?;
    let mut lines = body.lines();
    let header = lines.next().ok_or(SnapshotError::MissingHeader)?;
    let version = header
        .strip_prefix("PARSEFOREST\t")
        .ok_or(SnapshotError::MissingHeader)?
        .parse::<u32>()
        .map_err(|_| invalid("version"))?;
    if version != VERIFIED_SNAPSHOT_VERSION {
        return Err(SnapshotError::UnsupportedVersion(version));
    }

    let mut grammar = None;
    let mut revision = None;
    let mut status = None;
    let mut summary = None;
    let mut roots = None;
    let mut partial_roots = None;
    let mut raw_nodes: Vec<RawNode> = Vec::new();
    let mut pending_families: Vec<(NodeId, RawFamily)> = Vec::new();
    let mut diagnostics = Vec::new();
    let mut source = None;

    for line in lines {
        let Some((tag, rest)) = line.split_once('\t') else {
            return Err(invalid("record"));
        };
        let fields: Vec<&str> = rest.split('\t').collect();
        match tag {
            "META" => {
                if fields.len() != 3 {
                    return Err(invalid("META"));
                }
                grammar = Some(parse_hex_id(fields[0], "GRAMMAR")?);
                revision = Some(fields[1].parse::<u64>().map_err(|_| invalid("REVISION"))?);
                let name = fields[2];
                if !matches!(name, "complete" | "recovered" | "failed") {
                    return Err(SnapshotError::UnknownStatus(name.into()));
                }
                status = Some(name.to_string());
            }
            "SUMMARY" => {
                if fields.len() != 4 {
                    return Err(invalid("SUMMARY"));
                }
                summary = Some((
                    parse_usize(fields[0], "SUMMARY")?,
                    parse_hex_id(fields[1], "SUMMARY")?,
                    parse_hex_id(fields[2], "SUMMARY")?,
                    parse_hex_id(fields[3], "SUMMARY")?,
                ));
            }
            "ROOTS" => {
                if fields.len() != 1 {
                    return Err(invalid("ROOTS"));
                }
                roots = Some(parse_id_list(fields[0], "ROOTS")?);
            }
            "PARTIAL" => {
                if fields.len() != 1 {
                    return Err(invalid("PARTIAL"));
                }
                partial_roots = Some(parse_id_list(fields[0], "PARTIAL")?);
            }
            "NODE" => {
                if fields.len() != 7 {
                    return Err(invalid("NODE"));
                }
                let kind_name = fields[2];
                let kind = NodeKind::from_name(kind_name)
                    .ok_or_else(|| SnapshotError::UnknownNodeKind(kind_name.into()))?;
                let text_hex = fields[6];
                let text = hex_to_string(text_hex, "NODE.text")?;
                let token_text = if matches!(kind, NodeKind::Token(_)) {
                    Some(text)
                } else {
                    if !text.is_empty() {
                        return Err(SnapshotError::BranchHasTokenText(parse_hex_id(
                            fields[0], "NODE.id",
                        )?));
                    }
                    None
                };
                raw_nodes.push(RawNode {
                    id: parse_hex_id(fields[0], "NODE.id")?,
                    content_digest: parse_hex_id(fields[1], "NODE.digest")?,
                    kind,
                    start: parse_usize(fields[3], "NODE.start")?,
                    end: parse_usize(fields[4], "NODE.end")?,
                    recovered: parse_bool(fields[5], "NODE.recovered")?,
                    token_text,
                    families: Vec::new(),
                });
            }
            "FAMILY" => {
                if fields.len() != 8 {
                    return Err(invalid("FAMILY"));
                }
                let label = hex_to_string(fields[6], "FAMILY.label")?;
                pending_families.push((
                    parse_hex_id(fields[0], "FAMILY.node")?,
                    RawFamily {
                        id: parse_hex_id(fields[1], "FAMILY.id")?,
                        rule: parse_hex_id(fields[2], "FAMILY.rule")?,
                        split: parse_split(fields[3])?,
                        precedence: fields[4]
                            .parse()
                            .map_err(|_| invalid("FAMILY.precedence"))?,
                        recovery_cost: fields[5]
                            .parse()
                            .map_err(|_| invalid("FAMILY.recovery_cost"))?,
                        label,
                        children: parse_id_list(fields[7], "FAMILY.children")?,
                    },
                ));
            }
            "DIAG" => {
                if fields.len() != 9 {
                    return Err(invalid("DIAG"));
                }
                let code = diagnostic_code_from_str(fields[0])?;
                let severity = severity_from_name(fields[1])?;
                let related_root = if fields[7].is_empty() {
                    None
                } else {
                    Some(parse_hex_id(fields[7], "DIAG.root")?)
                };
                let expected = if fields[5].is_empty() {
                    Vec::new()
                } else {
                    fields[5]
                        .split(',')
                        .map(|name| {
                            TokenKind::from_name(name)
                                .ok_or_else(|| SnapshotError::UnknownTokenKind(name.into()))
                        })
                        .collect::<SnapshotResult<Vec<_>>>()?
                };
                diagnostics.push(Diagnostic {
                    code,
                    severity,
                    span: Span::new(
                        parse_usize(fields[2], "DIAG.start")?,
                        parse_usize(fields[3], "DIAG.end")?,
                    ),
                    message: hex_to_string(fields[4], "DIAG.message")?,
                    expected,
                    action: parse_action(fields[6])?,
                    related_root,
                    revision: fields[8].parse().map_err(|_| invalid("DIAG.revision"))?,
                });
            }
            "SOURCE" => {
                if fields.len() != 1 {
                    return Err(invalid("SOURCE"));
                }
                source = Some(hex_to_string(fields[0], "SOURCE")?);
            }
            _ => return Err(invalid("record")),
        }
    }

    let grammar_identity = grammar.ok_or(SnapshotError::MissingField("META"))?;
    let revision = revision.ok_or(SnapshotError::MissingField("META"))?;
    let status = status.ok_or(SnapshotError::MissingField("META"))?;
    let (saved_source_len, saved_source_hash, saved_forest_digest, saved_diagnostic_digest) =
        summary.ok_or(SnapshotError::MissingField("SUMMARY"))?;
    let roots = roots.ok_or(SnapshotError::MissingField("ROOTS"))?;
    let partial_roots = partial_roots.ok_or(SnapshotError::MissingField("PARTIAL"))?;
    let source = source.ok_or(SnapshotError::MissingField("SOURCE"))?;

    // Attach family rows to their nodes; a FAMILY line may appear before its
    // node has been fully read, so ownership is resolved only after the whole
    // record stream has been parsed.
    for (node_id, family) in pending_families {
        let node = raw_nodes
            .iter_mut()
            .find(|candidate| candidate.id == node_id)
            .ok_or(SnapshotError::InvalidField("FAMILY.node"))?;
        node.families.push(family);
    }

    // ---- Source summary --------------------------------------------------
    if source.len() != saved_source_len {
        return Err(SnapshotError::SourceLengthMismatch {
            expected: saved_source_len,
            actual: source.len(),
        });
    }
    let actual_source_hash = stable_hash(&[source.as_bytes()]);
    if actual_source_hash != saved_source_hash {
        return Err(SnapshotError::SourceDigestMismatch {
            expected: saved_source_hash,
            actual: actual_source_hash,
        });
    }

    // ---- Structural verification of nodes and families -------------------
    let mut node_index: BTreeMap<NodeId, usize> = BTreeMap::new();
    for (position, node) in raw_nodes.iter().enumerate() {
        if node_index.insert(node.id, position).is_some() {
            return Err(SnapshotError::DuplicateNode(node.id));
        }
        if node.start > node.end {
            return Err(SnapshotError::InvalidSpan(node.id));
        }
        if node.end > source.len() {
            return Err(SnapshotError::SpanOutOfRange {
                id: node.id,
                end: node.end,
                source_len: source.len(),
            });
        }
        let is_leaf = matches!(node.kind, NodeKind::Token(_));
        if is_leaf && !node.families.is_empty() {
            return Err(SnapshotError::LeafHasFamilies(node.id));
        }
        if !is_leaf && node.families.is_empty() {
            return Err(SnapshotError::EmptyBranch(node.id));
        }
        if !is_leaf && node.token_text.is_some() {
            return Err(SnapshotError::BranchHasTokenText(node.id));
        }
        if is_leaf && node.token_text.is_none() {
            return Err(SnapshotError::LeafMissingTokenText(node.id));
        }
        let mut family_ids = BTreeSet::new();
        for family in &node.families {
            if !family_ids.insert(family.id) {
                return Err(SnapshotError::DuplicateFamily {
                    node: node.id,
                    family: family.id,
                });
            }
            for child in &family.children {
                let child_node = raw_nodes
                    .iter()
                    .find(|candidate| candidate.id == *child)
                    .ok_or(SnapshotError::MissingChild {
                        parent: node.id,
                        family: family.id,
                        child: *child,
                    })?;
                if child_node.start < node.start || child_node.end > node.end {
                    return Err(SnapshotError::ChildOutsideParent {
                        parent: node.id,
                        child: *child,
                    });
                }
            }
        }
    }

    for root in roots.iter().chain(partial_roots.iter()) {
        if !node_index.contains_key(root) {
            return Err(SnapshotError::MissingRoot(*root));
        }
    }

    // Every node must be reachable from a root, and the reference graph must
    // be acyclic: a packed forest is a DAG, and cycles would send canonical
    // signature rendering into infinite recursion.
    fn walk(
        id: NodeId,
        raw_nodes: &[RawNode],
        node_index: &BTreeMap<NodeId, usize>,
        visited: &mut BTreeSet<NodeId>,
        on_stack: &mut BTreeSet<NodeId>,
    ) -> SnapshotResult<()> {
        if visited.contains(&id) {
            return Ok(());
        }
        if !on_stack.insert(id) {
            return Err(SnapshotError::Cycle(id));
        }
        if let Some(position) = node_index.get(&id) {
            for family in &raw_nodes[*position].families {
                for child in &family.children {
                    walk(*child, raw_nodes, node_index, visited, on_stack)?;
                }
            }
        }
        on_stack.remove(&id);
        visited.insert(id);
        Ok(())
    }

    let mut reachable: BTreeSet<NodeId> = BTreeSet::new();
    for root in roots.iter().chain(partial_roots.iter()).copied() {
        walk(
            root,
            &raw_nodes,
            &node_index,
            &mut reachable,
            &mut BTreeSet::new(),
        )?;
    }
    for node in &raw_nodes {
        if !reachable.contains(&node.id) {
            return Err(SnapshotError::UnreachableNode(node.id));
        }
    }

    // ---- Identity recomputation ------------------------------------------
    // Family ids and leaf node ids are pure content hashes and are checked
    // exactly. Branch node ids are frozen when ForestBuilder first creates
    // the node (later packed families do not change them), so they are
    // treated as opaque references; instead each node carries an explicit
    // content digest covering every field and its sorted family ids.
    let mut nodes: Vec<Node> = Vec::with_capacity(raw_nodes.len());
    for raw in &raw_nodes {
        let mut families = Vec::with_capacity(raw.families.len());
        for family in &raw.families {
            let recomputed = PackedFamily::new(
                family.rule,
                family.children.clone(),
                family.split,
                family.precedence,
                family.recovery_cost,
                family.label.clone(),
            );
            if recomputed.id != family.id {
                return Err(SnapshotError::IdentityMismatch {
                    kind: "family",
                    id: family.id,
                    recomputed: recomputed.id,
                });
            }
            families.push(recomputed);
        }
        let node = if let Some(text) = &raw.token_text {
            let kind = match &raw.kind {
                NodeKind::Token(kind) => *kind,
                _ => unreachable!("non-token kinds carry no text"),
            };
            let leaf = Node::leaf(kind, Span::new(raw.start, raw.end), text.clone());
            if leaf.id != raw.id {
                return Err(SnapshotError::IdentityMismatch {
                    kind: "node",
                    id: raw.id,
                    recomputed: leaf.id,
                });
            }
            leaf
        } else {
            // Reconstruct with the saved id rather than the content hash.
            Node {
                id: raw.id,
                kind: raw.kind.clone(),
                span: Span::new(raw.start, raw.end),
                token_text: None,
                families,
                recovered: raw.recovered,
            }
        };
        let actual_digest = node_content_digest(&node);
        if actual_digest != raw.content_digest {
            return Err(SnapshotError::IdentityMismatch {
                kind: "node-content",
                id: raw.content_digest,
                recomputed: actual_digest,
            });
        }
        nodes.push(node);
    }

    // ---- Forest and diagnostic digest cross-checks -----------------------
    let forest = Forest {
        revision,
        source_len: source.len(),
        grammar_identity,
        nodes: nodes.into_iter().map(|node| (node.id, node)).collect(),
        roots: roots.clone(),
        partial_roots: partial_roots.clone(),
    };
    let actual_forest_digest = forest_digest(&forest);
    if actual_forest_digest != saved_forest_digest {
        return Err(SnapshotError::ForestDigestMismatch {
            expected: saved_forest_digest,
            actual: actual_forest_digest,
        });
    }
    let actual_diagnostic_digest = diagnostic_digest(&diagnostics);
    if actual_diagnostic_digest != saved_diagnostic_digest {
        return Err(SnapshotError::DiagnosticDigestMismatch {
            expected: saved_diagnostic_digest,
            actual: actual_diagnostic_digest,
        });
    }
    for diagnostic in &diagnostics {
        if let Some(root) = diagnostic.related_root {
            if !node_index.contains_key(&root) {
                return Err(SnapshotError::MissingRoot(root));
            }
        }
        if diagnostic.span.start > diagnostic.span.end || diagnostic.span.end > source.len() {
            return Err(SnapshotError::DiagnosticSpanOutOfRange {
                end: diagnostic.span.end,
                source_len: source.len(),
            });
        }
        if diagnostic.revision != revision {
            return Err(invalid("DIAG.revision"));
        }
    }

    Ok(SnapshotPayload {
        version,
        grammar_identity,
        revision,
        status,
        source,
        source_hash: saved_source_hash,
        source_len: saved_source_len,
        forest_digest: saved_forest_digest,
        diagnostic_digest: saved_diagnostic_digest,
        roots,
        partial_roots,
        nodes: forest.nodes.into_values().collect(),
        diagnostics,
    })
}

/// Lex the committed source to produce a token stream for a restored
/// outcome. The forest itself is taken from the snapshot, so this never
/// re-runs the parser.
pub fn restore_tokens(source: &str, revision: u64) -> crate::lexicon::TokenStream {
    let (tokens, _errors) = lex(source, revision);
    tokens
}
