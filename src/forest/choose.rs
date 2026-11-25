use super::{Forest, ForestError, NodeId};
use crate::grammar::Associativity;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoicePolicy {
    LowestRecovery,
    HighestPrecedence,
    LeftAssociative,
    RightAssociative,
    FirstStable,
}

impl ChoicePolicy {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "recovery" | "lowest-recovery" => Some(Self::LowestRecovery),
            "precedence" | "highest-precedence" => Some(Self::HighestPrecedence),
            "left" | "left-associative" => Some(Self::LeftAssociative),
            "right" | "right-associative" => Some(Self::RightAssociative),
            "stable" | "first-stable" => Some(Self::FirstStable),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChosenTree {
    pub node: NodeId,
    pub family: Option<u64>,
    pub label: String,
    pub children: Vec<ChosenTree>,
}

impl ChosenTree {
    pub fn render(&self) -> String {
        if self.children.is_empty() {
            return self.label.clone();
        }
        format!(
            "{}({})",
            self.label,
            self.children
                .iter()
                .map(Self::render)
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

impl Forest {
    pub fn choose(&self, root: NodeId, policy: ChoicePolicy) -> Result<ChosenTree, ForestError> {
        self.choose_inner(root, policy, &mut BTreeSet::new())
    }

    fn choose_inner(
        &self,
        id: NodeId,
        policy: ChoicePolicy,
        visiting: &mut BTreeSet<NodeId>,
    ) -> Result<ChosenTree, ForestError> {
        if !visiting.insert(id) {
            return Err(ForestError::Cycle(id));
        }
        let node = self.nodes.get(&id).ok_or(ForestError::NodeNotFound(id))?;
        if node.families.is_empty() {
            visiting.remove(&id);
            return Ok(ChosenTree {
                node: id,
                family: None,
                label: node
                    .token_text
                    .clone()
                    .unwrap_or_else(|| node.kind.name().to_string()),
                children: Vec::new(),
            });
        }
        let family = match policy {
            ChoicePolicy::LowestRecovery => node
                .families
                .iter()
                .min_by_key(|family| (family.recovery_cost, family.id)),
            ChoicePolicy::HighestPrecedence => node
                .families
                .iter()
                .max_by_key(|family| (family.precedence, std::cmp::Reverse(family.id))),
            ChoicePolicy::LeftAssociative => node
                .families
                .iter()
                .min_by_key(|family| (std::cmp::Reverse(family.split.unwrap_or(0)), family.id)),
            ChoicePolicy::RightAssociative => node
                .families
                .iter()
                .min_by_key(|family| (family.split.unwrap_or(usize::MAX), family.id)),
            ChoicePolicy::FirstStable => node.families.iter().min_by_key(|family| family.id),
        }
        .expect("a branch node has families");
        let mut children = Vec::new();
        for child in &family.children {
            children.push(self.choose_inner(*child, policy, visiting)?);
        }
        visiting.remove(&id);
        Ok(ChosenTree {
            node: id,
            family: Some(family.id),
            label: family.label.clone(),
            children,
        })
    }
}

#[allow(dead_code)]
fn _associativity_name(value: Associativity) -> &'static str {
    value.name()
}
