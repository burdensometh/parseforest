use crate::grammar::RuleKey;
use crate::lexicon::{Span, TokenKind};
use crate::stable_hash;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type NodeId = u64;
pub type FamilyId = u64;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NodeKind {
    Document,
    Statement,
    LetStatement,
    ExpressionStatement,
    Expression,
    ArgumentList,
    Token(TokenKind),
    Recovery,
}

impl NodeKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Statement => "Statement",
            Self::LetStatement => "LetStatement",
            Self::ExpressionStatement => "ExpressionStatement",
            Self::Expression => "Expression",
            Self::ArgumentList => "ArgumentList",
            Self::Token(kind) => kind.name(),
            Self::Recovery => "Recovery",
        }
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackedFamily {
    pub id: FamilyId,
    pub rule: RuleKey,
    pub children: Vec<NodeId>,
    pub split: Option<usize>,
    pub precedence: u16,
    pub recovery_cost: u16,
    pub label: String,
}

impl PackedFamily {
    pub fn new(
        rule: RuleKey,
        children: Vec<NodeId>,
        split: Option<usize>,
        precedence: u16,
        recovery_cost: u16,
        label: impl Into<String>,
    ) -> Self {
        let label = label.into();
        let id = family_identity(rule, &children, split, precedence, recovery_cost, &label);
        Self {
            id,
            rule,
            children,
            split,
            precedence,
            recovery_cost,
            label,
        }
    }

    /// The complete canonical content encoding of a family. Unlike
    /// [`PackedFamily::structural_key`] this commits to the rule label and to
    /// every child identity, so two families are equal exactly when this
    /// string is equal. It is also the input of the family content id.
    pub fn content_encoding(&self) -> String {
        family_encoding(
            self.rule,
            &self.children,
            self.split,
            self.precedence,
            self.recovery_cost,
            &self.label,
        )
    }

    pub fn structural_key(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.rule,
            self.children
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(","),
            self.split
                .map(|value| value.to_string())
                .unwrap_or_default(),
            self.precedence,
            self.recovery_cost
        )
    }
}

/// Canonical textual encoding of every field that defines a family's
/// content, including the canonical identities of its children.
pub(crate) fn family_encoding(
    rule: RuleKey,
    children: &[NodeId],
    split: Option<usize>,
    precedence: u16,
    recovery_cost: u16,
    label: &str,
) -> String {
    let mut encoded = format!("{rule}:{split:?}:{precedence}:{recovery_cost}:{label}");
    for child in children {
        encoded.push(':');
        encoded.push_str(&child.to_string());
    }
    encoded
}

/// Content-addressed identity of a single family.
pub(crate) fn family_identity(
    rule: RuleKey,
    children: &[NodeId],
    split: Option<usize>,
    precedence: u16,
    recovery_cost: u16,
    label: &str,
) -> FamilyId {
    let encoded = family_encoding(rule, children, split, precedence, recovery_cost, label);
    stable_hash(&[encoded.as_bytes()])
}

/// Sort families into a canonical, insertion-order-independent order and drop
/// duplicates that carry identical normalized content. Two writes that append
/// the same family set in different orders therefore converge on one vector.
pub(crate) fn normalize_families(families: &mut Vec<PackedFamily>) {
    families.sort_by(|a, b| a.content_encoding().cmp(&b.content_encoding()));
    families.dedup_by(|a, b| a.content_encoding() == b.content_encoding());
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub span: Span,
    pub token_text: Option<String>,
    pub families: Vec<PackedFamily>,
    pub recovered: bool,
}

impl Node {
    pub fn leaf(kind: TokenKind, span: Span, text: impl Into<String>) -> Self {
        let text = text.into();
        let id = compute_node_id(&NodeKind::Token(kind), span, Some(&text), &[]);
        Self {
            id,
            kind: NodeKind::Token(kind),
            span,
            token_text: Some(text),
            families: Vec::new(),
            recovered: false,
        }
    }

    pub fn branch(
        kind: NodeKind,
        span: Span,
        mut families: Vec<PackedFamily>,
        recovered: bool,
    ) -> Self {
        // The node identity commits to the normalized complete family set,
        // never to the order in which families happened to be written.
        normalize_families(&mut families);
        let family_ids: Vec<FamilyId> = families.iter().map(|family| family.id).collect();
        let id = compute_node_id(&kind, span, None, &family_ids);
        Self {
            id,
            kind,
            span,
            token_text: None,
            families,
            recovered,
        }
    }

    pub fn ambiguity(&self) -> usize {
        self.families.len().saturating_sub(1)
    }

    pub fn structural_key(&self) -> String {
        let mut family_keys: Vec<_> = self
            .families
            .iter()
            .map(PackedFamily::structural_key)
            .collect();
        family_keys.sort();
        format!(
            "{}:{}:{}:{}:{}",
            self.kind.name(),
            self.span.start,
            self.span.end,
            self.token_text.as_deref().unwrap_or(""),
            family_keys.join("|")
        )
    }
}

/// Content-addressed identity of a node from its intrinsic content and the
/// canonical identities of its normalized family set. `family_ids` must be
/// the family ids in canonical (normalized) order; the function sorts them
/// again defensively so callers cannot leak insertion order into the id.
pub(crate) fn compute_node_id(
    kind: &NodeKind,
    span: Span,
    text: Option<&str>,
    family_ids: &[FamilyId],
) -> NodeId {
    let mut family_ids: Vec<_> = family_ids.iter().copied().collect();
    family_ids.sort_unstable();
    family_ids.dedup();
    let encoded = format!(
        "{}:{}:{}:{}:{}",
        kind.name(),
        span.start,
        span.end,
        text.unwrap_or(""),
        family_ids
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    );
    stable_hash(&[encoded.as_bytes()])
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Forest {
    pub revision: u64,
    pub source_len: usize,
    pub grammar_identity: u64,
    pub nodes: BTreeMap<NodeId, Node>,
    pub roots: Vec<NodeId>,
    pub partial_roots: Vec<NodeId>,
}

impl Forest {
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    pub fn reachable(&self) -> BTreeSet<NodeId> {
        let mut found = BTreeSet::new();
        let mut stack = self
            .roots
            .iter()
            .chain(self.partial_roots.iter())
            .copied()
            .collect::<Vec<_>>();
        while let Some(id) = stack.pop() {
            if !found.insert(id) {
                continue;
            }
            if let Some(node) = self.nodes.get(&id) {
                for family in &node.families {
                    stack.extend(family.children.iter().copied());
                }
            }
        }
        found
    }

    pub fn prune_unreachable(&mut self) {
        let reachable = self.reachable();
        self.nodes.retain(|id, _| reachable.contains(id));
    }

    pub fn canonical_signature(&self) -> String {
        let mut memo = BTreeMap::new();
        let mut roots: Vec<_> = self
            .roots
            .iter()
            .filter_map(|id| self.canonical_node(*id, &mut memo, &mut BTreeSet::new()))
            .collect();
        roots.sort();
        roots.join("\n")
    }

    fn canonical_node(
        &self,
        id: NodeId,
        memo: &mut BTreeMap<NodeId, String>,
        visiting: &mut BTreeSet<NodeId>,
    ) -> Option<String> {
        if let Some(value) = memo.get(&id) {
            return Some(value.clone());
        }
        if !visiting.insert(id) {
            return Some("<cycle>".into());
        }
        let node = self.nodes.get(&id)?;
        let value = if let Some(text) = &node.token_text {
            format!("{}({text:?})", node.kind.name())
        } else {
            let mut families = Vec::new();
            for family in &node.families {
                let mut children = Vec::new();
                for child in &family.children {
                    children.push(
                        self.canonical_node(*child, memo, visiting)
                            .unwrap_or_else(|| "<missing>".into()),
                    );
                }
                families.push(format!("{}[{}]", family.label, children.join(",")));
            }
            families.sort();
            format!("{}{{{}}}", node.kind.name(), families.join("|"))
        };
        visiting.remove(&id);
        memo.insert(id, value.clone());
        Some(value)
    }
}
