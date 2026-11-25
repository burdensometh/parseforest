use super::{Grammar, Nonterminal, RuleKey, Symbol};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GrammarViolation {
    UnreachableNonterminal(Nonterminal),
    UnproductiveNonterminal(Nonterminal),
    DirectNullableCycle(Vec<Nonterminal>),
    DuplicateSignature { first: RuleKey, second: RuleKey },
    OperatorRuleShape(RuleKey),
    MissingDisplayName(crate::lexicon::TokenKind),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GrammarAnalysis {
    pub nullable: BTreeSet<Nonterminal>,
    pub productive: BTreeSet<Nonterminal>,
    pub reachable: BTreeSet<Nonterminal>,
    pub first: BTreeMap<Nonterminal, BTreeSet<crate::lexicon::TokenKind>>,
    pub violations: Vec<GrammarViolation>,
}

impl GrammarAnalysis {
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }
}

pub fn analyze_grammar(grammar: &Grammar) -> GrammarAnalysis {
    let nullable = compute_nullable(grammar);
    let productive = compute_productive(grammar);
    let reachable = compute_reachable(grammar);
    let first = compute_first(grammar, &nullable);
    let all_nonterminals: BTreeSet<_> = grammar.rules.iter().map(|rule| rule.left).collect();
    let mut violations = Vec::new();
    for nonterminal in all_nonterminals.iter().copied() {
        if !reachable.contains(&nonterminal) {
            violations.push(GrammarViolation::UnreachableNonterminal(nonterminal));
        }
        if !productive.contains(&nonterminal) {
            violations.push(GrammarViolation::UnproductiveNonterminal(nonterminal));
        }
    }
    violations.extend(
        find_nullable_cycles(grammar, &nullable)
            .into_iter()
            .map(GrammarViolation::DirectNullableCycle),
    );
    let mut signatures = BTreeMap::new();
    for rule in &grammar.rules {
        if let Some(first) = signatures.insert(rule.signature(), rule.key) {
            violations.push(GrammarViolation::DuplicateSignature {
                first,
                second: rule.key,
            });
        }
        if rule.name.starts_with("expr.")
            && matches!(
                rule.name.as_str(),
                "expr.add" | "expr.subtract" | "expr.multiply" | "expr.divide"
            )
        {
            let operator_count = rule
                .right
                .iter()
                .filter(|symbol| matches!(symbol, Symbol::Terminal(kind) if kind.is_operator()))
                .count();
            let expression_count = rule
                .right
                .iter()
                .filter(|symbol| **symbol == Symbol::Nonterminal(Nonterminal::Expression))
                .count();
            if operator_count != 1 || expression_count != 2 {
                violations.push(GrammarViolation::OperatorRuleShape(rule.key));
            }
        }
        for symbol in &rule.right {
            if let Symbol::Terminal(kind) = symbol {
                if !grammar.display_names.contains_key(kind) {
                    violations.push(GrammarViolation::MissingDisplayName(*kind));
                }
            }
        }
    }
    violations.sort_by_key(|violation| format!("{violation:?}"));
    GrammarAnalysis {
        nullable,
        productive,
        reachable,
        first,
        violations,
    }
}

fn compute_nullable(grammar: &Grammar) -> BTreeSet<Nonterminal> {
    let mut nullable = BTreeSet::new();
    loop {
        let before = nullable.len();
        for rule in &grammar.rules {
            if rule.right.iter().all(
                |symbol| matches!(symbol, Symbol::Nonterminal(value) if nullable.contains(value)),
            ) {
                nullable.insert(rule.left);
            }
        }
        if nullable.len() == before {
            break;
        }
    }
    nullable
}

fn compute_productive(grammar: &Grammar) -> BTreeSet<Nonterminal> {
    let mut productive = BTreeSet::new();
    loop {
        let before = productive.len();
        for rule in &grammar.rules {
            if rule.right.iter().all(|symbol| match symbol {
                Symbol::Terminal(_) => true,
                Symbol::Nonterminal(value) => productive.contains(value),
            }) {
                productive.insert(rule.left);
            }
        }
        if productive.len() == before {
            break;
        }
    }
    productive
}

fn compute_reachable(grammar: &Grammar) -> BTreeSet<Nonterminal> {
    let mut reachable = BTreeSet::from([grammar.start]);
    let mut queue = VecDeque::from([grammar.start]);
    while let Some(current) = queue.pop_front() {
        for rule in grammar.rules_for(current) {
            for symbol in &rule.right {
                if let Symbol::Nonterminal(next) = symbol {
                    if reachable.insert(*next) {
                        queue.push_back(*next);
                    }
                }
            }
        }
    }
    reachable
}

fn compute_first(
    grammar: &Grammar,
    nullable: &BTreeSet<Nonterminal>,
) -> BTreeMap<Nonterminal, BTreeSet<crate::lexicon::TokenKind>> {
    let mut first: BTreeMap<_, BTreeSet<_>> = grammar
        .rules
        .iter()
        .map(|rule| (rule.left, BTreeSet::new()))
        .collect();
    loop {
        let before: usize = first.values().map(BTreeSet::len).sum();
        for rule in &grammar.rules {
            for symbol in &rule.right {
                match symbol {
                    Symbol::Terminal(kind) => {
                        first.entry(rule.left).or_default().insert(*kind);
                        break;
                    }
                    Symbol::Nonterminal(value) => {
                        let inherited = first.get(value).cloned().unwrap_or_default();
                        first.entry(rule.left).or_default().extend(inherited);
                        if !nullable.contains(value) {
                            break;
                        }
                    }
                }
            }
        }
        if first.values().map(BTreeSet::len).sum::<usize>() == before {
            break;
        }
    }
    first
}

fn find_nullable_cycles(
    grammar: &Grammar,
    nullable: &BTreeSet<Nonterminal>,
) -> Vec<Vec<Nonterminal>> {
    let mut edges: BTreeMap<Nonterminal, BTreeSet<Nonterminal>> = BTreeMap::new();
    for rule in &grammar.rules {
        if rule
            .right
            .iter()
            .all(|symbol| matches!(symbol, Symbol::Nonterminal(value) if nullable.contains(value)))
        {
            for symbol in &rule.right {
                if let Symbol::Nonterminal(value) = symbol {
                    edges.entry(rule.left).or_default().insert(*value);
                }
            }
        }
    }
    let mut cycles = Vec::new();
    for start in edges.keys().copied() {
        let mut path = Vec::new();
        let mut visiting = BTreeSet::new();
        find_cycle_from(start, start, &edges, &mut visiting, &mut path, &mut cycles);
    }
    cycles.sort();
    cycles.dedup();
    cycles
}

fn find_cycle_from(
    start: Nonterminal,
    current: Nonterminal,
    edges: &BTreeMap<Nonterminal, BTreeSet<Nonterminal>>,
    visiting: &mut BTreeSet<Nonterminal>,
    path: &mut Vec<Nonterminal>,
    cycles: &mut Vec<Vec<Nonterminal>>,
) {
    if !visiting.insert(current) {
        return;
    }
    path.push(current);
    for next in edges.get(&current).into_iter().flatten().copied() {
        if next == start {
            let mut cycle = path.clone();
            cycle.push(start);
            cycles.push(cycle);
        } else if path.len() <= edges.len() {
            find_cycle_from(start, next, edges, visiting, path, cycles);
        }
    }
    path.pop();
    visiting.remove(&current);
}
