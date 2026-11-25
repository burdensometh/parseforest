use super::{Forest, Node, NodeId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeDelta {
    pub before: Option<NodeId>,
    pub after: Option<NodeId>,
    pub key: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ForestDiff {
    pub equivalent: bool,
    pub roots_equal: bool,
    pub added: Vec<NodeDelta>,
    pub removed: Vec<NodeDelta>,
    pub paired: Vec<NodeDelta>,
}

pub fn diff_forests(before: &Forest, after: &Forest) -> ForestDiff {
    let mut left = index(before);
    let mut right = index(after);
    let keys: BTreeSet<_> = left.keys().chain(right.keys()).cloned().collect();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut paired = Vec::new();
    for key in keys {
        let mut before_nodes = left.remove(&key).unwrap_or_default();
        let mut after_nodes = right.remove(&key).unwrap_or_default();
        before_nodes.sort_unstable();
        after_nodes.sort_unstable();
        let common = before_nodes.len().min(after_nodes.len());
        for index in 0..common {
            let same = before_nodes[index] == after_nodes[index];
            paired.push(NodeDelta {
                before: Some(before_nodes[index]),
                after: Some(after_nodes[index]),
                key: key.clone(),
                reason: if same {
                    "stable-identity".into()
                } else {
                    "same-structure-new-identity".into()
                },
            });
        }
        for id in &before_nodes[common..] {
            removed.push(NodeDelta {
                before: Some(*id),
                after: None,
                key: key.clone(),
                reason: "structure-not-present-after".into(),
            });
        }
        for id in &after_nodes[common..] {
            added.push(NodeDelta {
                before: None,
                after: Some(*id),
                key: key.clone(),
                reason: "structure-not-present-before".into(),
            });
        }
    }
    let roots_equal = before.canonical_signature() == after.canonical_signature();
    ForestDiff {
        equivalent: roots_equal && added.is_empty() && removed.is_empty(),
        roots_equal,
        added,
        removed,
        paired,
    }
}

fn index(forest: &Forest) -> BTreeMap<String, Vec<NodeId>> {
    let mut rows: BTreeMap<String, Vec<NodeId>> = BTreeMap::new();
    for node in forest.nodes.values() {
        rows.entry(semantic_key(node)).or_default().push(node.id);
    }
    rows
}

fn semantic_key(node: &Node) -> String {
    let mut families: Vec<_> = node
        .families
        .iter()
        .map(|family| {
            format!(
                "{}:{}:{}:{}",
                family.label,
                family.children.len(),
                family.precedence,
                family.recovery_cost
            )
        })
        .collect();
    families.sort();
    format!(
        "{}:{}:{}:{}",
        node.kind.name(),
        node.token_text.as_deref().unwrap_or(""),
        node.recovered,
        families.join("|")
    )
}
