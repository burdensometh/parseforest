use super::{parse_u64, unescape_field};
use crate::forest::{ChoicePolicy, NodeId};
use crate::incremental::Edit;
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    Parse(String),
    Edit { expected_revision: u64, edit: Edit },
    Roots,
    Node(NodeId),
    Choose { root: NodeId, policy: ChoicePolicy },
    Diagnostics,
    CompareFull,
    Save(PathBuf),
    Load(PathBuf),
    LoadRecompute(PathBuf),
    Stats,
    Source,
    Help,
    Quit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandError(pub String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CommandError {}

impl Command {
    pub fn parse(line: &str) -> Result<Self, CommandError> {
        let line = line.trim_end_matches(['\r', '\n']);
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        match verb.to_ascii_uppercase().as_str() {
            "PARSE" => Ok(Self::Parse(
                unescape_field(rest).map_err(|error| CommandError(error.to_string()))?,
            )),
            "EDIT" => parse_edit(rest),
            "ROOTS" if rest.is_empty() => Ok(Self::Roots),
            "NODE" => Ok(Self::Node(
                parse_u64(rest.trim()).map_err(|error| CommandError(error.to_string()))?,
            )),
            "CHOOSE" => parse_choose(rest),
            "DIAGNOSTICS" if rest.is_empty() => Ok(Self::Diagnostics),
            "COMPARE_FULL" if rest.is_empty() => Ok(Self::CompareFull),
            "SAVE" if !rest.is_empty() => Ok(Self::Save(PathBuf::from(
                unescape_field(rest).map_err(|error| CommandError(error.to_string()))?,
            ))),
            "LOAD" if !rest.is_empty() => Ok(Self::Load(PathBuf::from(
                unescape_field(rest).map_err(|error| CommandError(error.to_string()))?,
            ))),
            "LOAD_RECOMPUTE" if !rest.is_empty() => Ok(Self::LoadRecompute(PathBuf::from(
                unescape_field(rest).map_err(|error| CommandError(error.to_string()))?,
            ))),
            "STATS" if rest.is_empty() => Ok(Self::Stats),
            "SOURCE" if rest.is_empty() => Ok(Self::Source),
            "HELP" if rest.is_empty() => Ok(Self::Help),
            "QUIT" if rest.is_empty() => Ok(Self::Quit),
            "" => Err(CommandError("empty command".into())),
            _ => Err(CommandError(format!(
                "unknown or malformed command {verb:?}"
            ))),
        }
    }
}

fn parse_edit(rest: &str) -> Result<Command, CommandError> {
    let mut fields = rest.splitn(4, ' ');
    let revision = fields
        .next()
        .ok_or_else(|| CommandError("EDIT needs revision".into()))?;
    let start = fields
        .next()
        .ok_or_else(|| CommandError("EDIT needs start".into()))?;
    let end = fields
        .next()
        .ok_or_else(|| CommandError("EDIT needs end".into()))?;
    let replacement = fields.next().unwrap_or("");
    let expected_revision = parse_u64(revision).map_err(|error| CommandError(error.to_string()))?;
    let start = start
        .parse::<usize>()
        .map_err(|_| CommandError("EDIT start is not an integer".into()))?;
    let end = end
        .parse::<usize>()
        .map_err(|_| CommandError("EDIT end is not an integer".into()))?;
    let replacement =
        unescape_field(replacement).map_err(|error| CommandError(error.to_string()))?;
    Ok(Command::Edit {
        expected_revision,
        edit: Edit::new(start, end, replacement),
    })
}

fn parse_choose(rest: &str) -> Result<Command, CommandError> {
    let mut fields = rest.split_whitespace();
    let root = parse_u64(
        fields
            .next()
            .ok_or_else(|| CommandError("CHOOSE needs a root".into()))?,
    )
    .map_err(|error| CommandError(error.to_string()))?;
    let policy_text = fields
        .next()
        .ok_or_else(|| CommandError("CHOOSE needs a policy".into()))?;
    if fields.next().is_some() {
        return Err(CommandError("CHOOSE has extra arguments".into()));
    }
    let policy = ChoicePolicy::parse(policy_text)
        .ok_or_else(|| CommandError(format!("unknown choice policy {policy_text:?}")))?;
    Ok(Command::Choose { root, policy })
}
