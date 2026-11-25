use super::{parse, ParseOutcome};
use crate::grammar::Grammar;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FullComparison {
    pub equivalent: bool,
    pub forest_equal: bool,
    pub diagnostics_equal: bool,
    pub expected_forest: String,
    pub actual_forest: String,
    pub expected_diagnostics: Vec<String>,
    pub actual_diagnostics: Vec<String>,
}

pub fn compare_with_full(source: &str, grammar: &Grammar, actual: &ParseOutcome) -> FullComparison {
    let expected = parse(source, grammar, actual.revision);
    let expected_forest = expected.forest.canonical_signature();
    let actual_forest = actual.forest.canonical_signature();
    let mut expected_diagnostics: Vec<_> = expected
        .diagnostics
        .iter()
        .map(|item| item.semantic_key())
        .collect();
    let mut actual_diagnostics: Vec<_> = actual
        .diagnostics
        .iter()
        .map(|item| item.semantic_key())
        .collect();
    expected_diagnostics.sort();
    actual_diagnostics.sort();
    let forest_equal = expected_forest == actual_forest;
    let diagnostics_equal = expected_diagnostics == actual_diagnostics;
    FullComparison {
        equivalent: forest_equal && diagnostics_equal,
        forest_equal,
        diagnostics_equal,
        expected_forest,
        actual_forest,
        expected_diagnostics,
        actual_diagnostics,
    }
}
