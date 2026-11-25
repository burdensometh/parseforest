use super::{Forest, NodeId, NodeView};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForestCursor {
    pub revision: u64,
    pub after: Option<NodeId>,
}

impl ForestCursor {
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

    pub fn decode(text: &str) -> Result<Self, CursorError> {
        let (revision, after) = text
            .split_once(':')
            .ok_or_else(|| CursorError::Malformed(text.into()))?;
        let revision = revision
            .parse::<u64>()
            .map_err(|_| CursorError::Malformed(text.into()))?;
        let after = if after == "-" {
            None
        } else {
            Some(u64::from_str_radix(after, 16).map_err(|_| CursorError::Malformed(text.into()))?)
        };
        Ok(Self { revision, after })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForestPage {
    pub revision: u64,
    pub nodes: Vec<NodeView>,
    pub next: Option<ForestCursor>,
    pub total: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CursorError {
    Malformed(String),
    RevisionChanged { cursor: u64, forest: u64 },
    UnknownAnchor(NodeId),
    ZeroPageSize,
}

impl fmt::Display for CursorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(value) => write!(f, "malformed forest cursor {value:?}"),
            Self::RevisionChanged { cursor, forest } => write!(
                f,
                "cursor is pinned to revision {cursor}, current forest is revision {forest}"
            ),
            Self::UnknownAnchor(id) => write!(f, "cursor anchor {id:016x} is not in the forest"),
            Self::ZeroPageSize => f.write_str("page size must be positive"),
        }
    }
}

impl std::error::Error for CursorError {}

impl Forest {
    pub fn page(&self, cursor: ForestCursor, page_size: usize) -> Result<ForestPage, CursorError> {
        if page_size == 0 {
            return Err(CursorError::ZeroPageSize);
        }
        if cursor.revision != self.revision {
            return Err(CursorError::RevisionChanged {
                cursor: cursor.revision,
                forest: self.revision,
            });
        }
        let ids: Vec<_> = self.nodes.keys().copied().collect();
        let start = match cursor.after {
            None => 0,
            Some(anchor) => {
                ids.binary_search(&anchor)
                    .map_err(|_| CursorError::UnknownAnchor(anchor))?
                    + 1
            }
        };
        let end = (start + page_size).min(ids.len());
        let nodes = ids[start..end]
            .iter()
            .map(|id| self.view(*id).expect("indexed node exists"))
            .collect();
        let next = if end < ids.len() && end > start {
            Some(ForestCursor {
                revision: self.revision,
                after: Some(ids[end - 1]),
            })
        } else {
            None
        };
        Ok(ForestPage {
            revision: self.revision,
            nodes,
            next,
            total: ids.len(),
        })
    }
}
