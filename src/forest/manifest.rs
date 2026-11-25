use super::{Forest, NodeId};
use crate::stable_hash;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestFamily {
    pub id: u64,
    pub rule: u64,
    pub label: String,
    pub children: Vec<NodeId>,
    pub split: Option<usize>,
    pub precedence: u16,
    pub recovery_cost: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestNode {
    pub id: NodeId,
    pub kind: String,
    pub start: usize,
    pub end: usize,
    pub token_text: Option<String>,
    pub recovered: bool,
    pub families: Vec<ManifestFamily>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForestManifest {
    pub revision: u64,
    pub source_len: usize,
    pub grammar_identity: u64,
    pub roots: Vec<NodeId>,
    pub partial_roots: Vec<NodeId>,
    pub nodes: Vec<ManifestNode>,
    pub digest: u64,
}

impl ForestManifest {
    pub fn render_tsv(&self) -> String {
        let mut output = format!(
            "FOREST\t1\t{}\t{}\t{:016x}\nROOTS\t{}\nPARTIAL\t{}\n",
            self.revision,
            self.source_len,
            self.grammar_identity,
            join_ids(&self.roots),
            join_ids(&self.partial_roots)
        );
        for node in &self.nodes {
            output.push_str(&format!(
                "NODE\t{:016x}\t{}\t{}\t{}\t{}\t{}\n",
                node.id,
                escape(&node.kind),
                node.start,
                node.end,
                node.recovered,
                escape(node.token_text.as_deref().unwrap_or(""))
            ));
            for family in &node.families {
                output.push_str(&format!(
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
                    escape(&family.label),
                    join_ids(&family.children)
                ));
            }
        }
        output.push_str(&format!("DIGEST\t{:016x}\n", self.digest));
        output
    }

    pub fn validate_against(&self, forest: &Forest) -> Result<(), String> {
        if self.revision != forest.revision {
            return Err("revision differs".into());
        }
        if self.source_len != forest.source_len {
            return Err("source length differs".into());
        }
        if self.grammar_identity != forest.grammar_identity {
            return Err("grammar identity differs".into());
        }
        if self.roots != forest.roots {
            return Err("roots differ".into());
        }
        if self.partial_roots != forest.partial_roots {
            return Err("partial roots differ".into());
        }
        let rebuilt = build_manifest(forest);
        if self.nodes != rebuilt.nodes {
            return Err("node manifest differs".into());
        }
        if self.digest != rebuilt.digest {
            return Err("manifest digest differs".into());
        }
        Ok(())
    }

    pub fn node_map(&self) -> BTreeMap<NodeId, &ManifestNode> {
        self.nodes.iter().map(|node| (node.id, node)).collect()
    }
}

pub fn build_manifest(forest: &Forest) -> ForestManifest {
    let nodes = forest
        .nodes
        .values()
        .map(|node| ManifestNode {
            id: node.id,
            kind: node.kind.name().to_string(),
            start: node.span.start,
            end: node.span.end,
            token_text: node.token_text.clone(),
            recovered: node.recovered,
            families: node
                .families
                .iter()
                .map(|family| ManifestFamily {
                    id: family.id,
                    rule: family.rule,
                    label: family.label.clone(),
                    children: family.children.clone(),
                    split: family.split,
                    precedence: family.precedence,
                    recovery_cost: family.recovery_cost,
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    let mut material = format!(
        "{}:{}:{:016x}",
        forest.revision, forest.source_len, forest.grammar_identity
    );
    material.push_str(&format!(
        ":{}:{}",
        join_ids(&forest.roots),
        join_ids(&forest.partial_roots)
    ));
    for node in &nodes {
        material.push_str(&format!(
            "|{:016x}:{}:{}:{}:{}",
            node.id, node.kind, node.start, node.end, node.recovered
        ));
        if let Some(text) = &node.token_text {
            material.push_str(text)
        }
        for family in &node.families {
            material.push_str(&format!(
                "/{:016x}:{:016x}:{}:{}:{}:{}",
                family.id,
                family.rule,
                family.label,
                family.precedence,
                family.recovery_cost,
                join_ids(&family.children)
            ));
        }
    }
    let digest = stable_hash(&[material.as_bytes()]);
    ForestManifest {
        revision: forest.revision,
        source_len: forest.source_len,
        grammar_identity: forest.grammar_identity,
        roots: forest.roots.clone(),
        partial_roots: forest.partial_roots.clone(),
        nodes,
        digest,
    }
}

fn join_ids(ids: &[u64]) -> String {
    ids.iter()
        .map(|id| format!("{id:016x}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}
