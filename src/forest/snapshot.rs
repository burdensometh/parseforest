use crate::{hex_decode, hex_encode, stable_hash};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotHeader {
    pub version: u32,
    pub grammar_identity: u64,
    pub revision: u64,
    pub source: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SnapshotError {
    MissingHeader,
    UnsupportedVersion(u32),
    MissingField(&'static str),
    InvalidField(&'static str),
    InvalidUtf8,
    MissingCommit,
    DigestMismatch { expected: u64, actual: u64 },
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
        }
    }
}

impl std::error::Error for SnapshotError {}

pub fn encode_snapshot(header: &SnapshotHeader) -> String {
    let body = format!(
        "PARSEFOREST\t2\nGRAMMAR\t{:016x}\nREVISION\t{}\nSOURCE\t{}\n",
        header.grammar_identity,
        header.revision,
        hex_encode(header.source.as_bytes())
    );
    let digest = stable_hash(&[body.as_bytes()]);
    format!("{body}COMMIT\t{digest:016x}\n")
}

pub fn decode_snapshot(text: &str) -> Result<SnapshotHeader, SnapshotError> {
    let commit_pos = text.rfind("COMMIT\t").ok_or(SnapshotError::MissingCommit)?;
    let body = &text[..commit_pos];
    let commit_line = text[commit_pos..]
        .lines()
        .next()
        .ok_or(SnapshotError::MissingCommit)?;
    let expected = u64::from_str_radix(
        commit_line
            .strip_prefix("COMMIT\t")
            .ok_or(SnapshotError::MissingCommit)?,
        16,
    )
    .map_err(|_| SnapshotError::InvalidField("COMMIT"))?;
    let actual = stable_hash(&[body.as_bytes()]);
    if expected != actual {
        return Err(SnapshotError::DigestMismatch { expected, actual });
    }
    let mut lines = body.lines();
    let header = lines.next().ok_or(SnapshotError::MissingHeader)?;
    let version = header
        .strip_prefix("PARSEFOREST\t")
        .ok_or(SnapshotError::MissingHeader)?
        .parse::<u32>()
        .map_err(|_| SnapshotError::InvalidField("version"))?;
    if version != 2 {
        return Err(SnapshotError::UnsupportedVersion(version));
    }
    let mut grammar = None;
    let mut revision = None;
    let mut source = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("GRAMMAR\t") {
            grammar = Some(
                u64::from_str_radix(value, 16)
                    .map_err(|_| SnapshotError::InvalidField("GRAMMAR"))?,
            );
        } else if let Some(value) = line.strip_prefix("REVISION\t") {
            revision = Some(
                value
                    .parse::<u64>()
                    .map_err(|_| SnapshotError::InvalidField("REVISION"))?,
            );
        } else if let Some(value) = line.strip_prefix("SOURCE\t") {
            let bytes = hex_decode(value).map_err(|_| SnapshotError::InvalidField("SOURCE"))?;
            source = Some(String::from_utf8(bytes).map_err(|_| SnapshotError::InvalidUtf8)?);
        }
    }
    Ok(SnapshotHeader {
        version,
        grammar_identity: grammar.ok_or(SnapshotError::MissingField("GRAMMAR"))?,
        revision: revision.ok_or(SnapshotError::MissingField("REVISION"))?,
        source: source.ok_or(SnapshotError::MissingField("SOURCE"))?,
    })
}
