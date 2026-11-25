use super::{ChosenTree, Forest, ForestError, NodeId};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnumerationLimit {
    pub max_trees: usize,
    pub max_depth: usize,
}

impl Default for EnumerationLimit {
    fn default() -> Self {
        Self {
            max_trees: 256,
            max_depth: 128,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Enumeration {
    pub trees: Vec<ChosenTree>,
    pub truncated: bool,
    pub explored_families: usize,
}

impl Forest {
    pub fn enumerate(
        &self,
        root: NodeId,
        limit: EnumerationLimit,
    ) -> Result<Enumeration, ForestError> {
        let mut budget = Budget {
            remaining: limit.max_trees.max(1),
            explored_families: 0,
            truncated: false,
            max_depth: limit.max_depth.max(1),
        };
        let trees = self.enumerate_inner(root, 0, &mut budget, &mut BTreeSet::new())?;
        Ok(Enumeration {
            trees,
            truncated: budget.truncated,
            explored_families: budget.explored_families,
        })
    }

    fn enumerate_inner(
        &self,
        id: NodeId,
        depth: usize,
        budget: &mut Budget,
        visiting: &mut BTreeSet<NodeId>,
    ) -> Result<Vec<ChosenTree>, ForestError> {
        if depth > budget.max_depth || budget.remaining == 0 {
            budget.truncated = true;
            return Ok(Vec::new());
        }
        if !visiting.insert(id) {
            return Err(ForestError::Cycle(id));
        }
        let node = self.nodes.get(&id).ok_or(ForestError::NodeNotFound(id))?;
        if node.families.is_empty() {
            visiting.remove(&id);
            budget.remaining = budget.remaining.saturating_sub(1);
            return Ok(vec![ChosenTree {
                node: id,
                family: None,
                label: node
                    .token_text
                    .clone()
                    .unwrap_or_else(|| node.kind.name().into()),
                children: Vec::new(),
            }]);
        }
        let mut output = Vec::new();
        for family in &node.families {
            budget.explored_families += 1;
            let mut products: Vec<Vec<ChosenTree>> = vec![Vec::new()];
            for child in &family.children {
                let choices = self.enumerate_inner(*child, depth + 1, budget, visiting)?;
                if choices.is_empty() {
                    products.clear();
                    break;
                }
                let mut next = Vec::new();
                for prefix in &products {
                    for choice in &choices {
                        if next.len() + output.len() >= budget.remaining.max(1) {
                            budget.truncated = true;
                            break;
                        }
                        let mut row = prefix.clone();
                        row.push(choice.clone());
                        next.push(row);
                    }
                }
                products = next;
            }
            for children in products {
                if output.len() >= budget.remaining.max(1) {
                    budget.truncated = true;
                    break;
                }
                output.push(ChosenTree {
                    node: id,
                    family: Some(family.id),
                    label: family.label.clone(),
                    children,
                });
            }
        }
        visiting.remove(&id);
        if output.len() > budget.remaining {
            output.truncate(budget.remaining);
            budget.truncated = true;
        }
        budget.remaining = budget.remaining.saturating_sub(output.len());
        Ok(output)
    }
}

struct Budget {
    remaining: usize,
    explored_families: usize,
    truncated: bool,
    max_depth: usize,
}
