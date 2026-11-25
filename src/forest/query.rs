use super::{Forest, NodeId, NodeKind, PackedFamily};
use crate::lexicon::Span;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForestError {
    NodeNotFound(NodeId),
    FamilyNotFound { node: NodeId, family: u64 },
    Cycle(NodeId),
}

impl fmt::Display for ForestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeNotFound(id) => write!(f, "forest node {id:016x} was not found"),
            Self::FamilyNotFound { node, family } => {
                write!(f, "family {family:016x} was not found on node {node:016x}")
            }
            Self::Cycle(id) => write!(f, "cycle encountered at forest node {id:016x}"),
        }
    }
}

impl std::error::Error for ForestError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeView {
    pub id: NodeId,
    pub kind: NodeKind,
    pub span: Span,
    pub family_count: usize,
    pub recovered: bool,
    pub token_text: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ForestStats {
    pub nodes: usize,
    pub families: usize,
    pub ambiguous_nodes: usize,
    pub recovered_nodes: usize,
    pub roots: usize,
    pub partial_roots: usize,
}

impl Forest {
    pub fn view(&self, id: NodeId) -> Result<NodeView, ForestError> {
        let node = self.nodes.get(&id).ok_or(ForestError::NodeNotFound(id))?;
        Ok(NodeView {
            id,
            kind: node.kind.clone(),
            span: node.span,
            family_count: node.families.len(),
            recovered: node.recovered,
            token_text: node.token_text.clone(),
        })
    }

    pub fn family(&self, node: NodeId, family: u64) -> Result<&PackedFamily, ForestError> {
        let node = self
            .nodes
            .get(&node)
            .ok_or(ForestError::NodeNotFound(node))?;
        node.families
            .iter()
            .find(|item| item.id == family)
            .ok_or(ForestError::FamilyNotFound {
                node: node.id,
                family,
            })
    }

    pub fn nodes_covering(&self, byte: usize) -> Vec<NodeView> {
        let mut rows: Vec<_> = self
            .nodes
            .values()
            .filter(|node| {
                node.span.contains(byte) || (node.span.is_empty() && node.span.start == byte)
            })
            .map(|node| NodeView {
                id: node.id,
                kind: node.kind.clone(),
                span: node.span,
                family_count: node.families.len(),
                recovered: node.recovered,
                token_text: node.token_text.clone(),
            })
            .collect();
        rows.sort_by_key(|row| (row.span.len(), row.kind.name().to_string(), row.id));
        rows
    }

    pub fn stats(&self) -> ForestStats {
        ForestStats {
            nodes: self.nodes.len(),
            families: self.nodes.values().map(|node| node.families.len()).sum(),
            ambiguous_nodes: self
                .nodes
                .values()
                .filter(|node| node.families.len() > 1)
                .count(),
            recovered_nodes: self.nodes.values().filter(|node| node.recovered).count(),
            roots: self.roots.len(),
            partial_roots: self.partial_roots.len(),
        }
    }
}
