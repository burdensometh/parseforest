use super::{Forest, NodeId};
use std::collections::BTreeSet;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForestViolation {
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
    DuplicateFamily {
        node: NodeId,
        family: u64,
    },
    EmptyBranch(NodeId),
    LeafHasFamilies(NodeId),
    BranchHasTokenText(NodeId),
    Cycle(Vec<NodeId>),
    Unreachable(NodeId),
    RootOutsideSource(NodeId),
}

impl fmt::Display for ForestViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRoot(id) => write!(f, "root {id:016x} is missing"),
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
            Self::DuplicateFamily { node, family } => {
                write!(f, "node {node:016x} repeats family {family:016x}")
            }
            Self::EmptyBranch(id) => write!(f, "branch {id:016x} has no families"),
            Self::LeafHasFamilies(id) => write!(f, "leaf {id:016x} has packed families"),
            Self::BranchHasTokenText(id) => write!(f, "branch {id:016x} carries token text"),
            Self::Cycle(path) => write!(
                f,
                "forest cycle: {}",
                path.iter()
                    .map(|id| format!("{id:016x}"))
                    .collect::<Vec<_>>()
                    .join(" -> ")
            ),
            Self::Unreachable(id) => write!(f, "node {id:016x} is unreachable"),
            Self::RootOutsideSource(id) => write!(f, "root {id:016x} lies outside the source"),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ValidationReport {
    pub violations: Vec<ForestViolation>,
    pub reachable_nodes: usize,
    pub checked_edges: usize,
}

impl ValidationReport {
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }
}

impl Forest {
    pub fn validate(&self) -> ValidationReport {
        let mut report = ValidationReport::default();
        let roots: Vec<_> = self
            .roots
            .iter()
            .chain(self.partial_roots.iter())
            .copied()
            .collect();
        for root in &roots {
            match self.nodes.get(root) {
                Some(node) if node.span.end <= self.source_len => {}
                Some(_) => report
                    .violations
                    .push(ForestViolation::RootOutsideSource(*root)),
                None => report.violations.push(ForestViolation::MissingRoot(*root)),
            }
        }
        for node in self.nodes.values() {
            if node.token_text.is_some() && !node.families.is_empty() {
                report
                    .violations
                    .push(ForestViolation::LeafHasFamilies(node.id));
            }
            if node.token_text.is_none() && node.families.is_empty() {
                report
                    .violations
                    .push(ForestViolation::EmptyBranch(node.id));
            }
            if node.token_text.is_some() && !matches!(&node.kind, super::NodeKind::Token(_)) {
                report
                    .violations
                    .push(ForestViolation::BranchHasTokenText(node.id));
            }
            let mut family_ids = BTreeSet::new();
            for family in &node.families {
                if !family_ids.insert(family.id) {
                    report.violations.push(ForestViolation::DuplicateFamily {
                        node: node.id,
                        family: family.id,
                    });
                }
                for child in &family.children {
                    report.checked_edges += 1;
                    match self.nodes.get(child) {
                        Some(child_node) => {
                            if !node.span.covers(child_node.span) {
                                report.violations.push(ForestViolation::ChildOutsideParent {
                                    parent: node.id,
                                    child: *child,
                                });
                            }
                        }
                        None => report.violations.push(ForestViolation::MissingChild {
                            parent: node.id,
                            family: family.id,
                            child: *child,
                        }),
                    }
                }
            }
        }

        let mut visited = BTreeSet::new();
        let mut visiting = BTreeSet::new();
        let mut stack = Vec::new();
        for root in roots {
            self.visit_validate(root, &mut visited, &mut visiting, &mut stack, &mut report);
        }
        report.reachable_nodes = visited.len();
        for id in self.nodes.keys() {
            if !visited.contains(id) {
                report.violations.push(ForestViolation::Unreachable(*id));
            }
        }
        report
    }

    fn visit_validate(
        &self,
        id: NodeId,
        visited: &mut BTreeSet<NodeId>,
        visiting: &mut BTreeSet<NodeId>,
        stack: &mut Vec<NodeId>,
        report: &mut ValidationReport,
    ) {
        if visited.contains(&id) || !self.nodes.contains_key(&id) {
            return;
        }
        if !visiting.insert(id) {
            if let Some(position) = stack.iter().position(|item| *item == id) {
                let mut cycle = stack[position..].to_vec();
                cycle.push(id);
                report.violations.push(ForestViolation::Cycle(cycle));
            }
            return;
        }
        stack.push(id);
        if let Some(node) = self.nodes.get(&id) {
            for family in &node.families {
                for child in &family.children {
                    self.visit_validate(*child, visited, visiting, stack, report);
                }
            }
        }
        stack.pop();
        visiting.remove(&id);
        visited.insert(id);
    }
}
