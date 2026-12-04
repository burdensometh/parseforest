//! Regression tests for content-addressed node identity over the normalized
//! complete family set and for consistent rebinding of every id-bearing
//! structure (parent references, roots, diagnostic associations, reuse ledger).

use parseforest::diagnostics::{remap_diagnostics, Diagnostic, DiagnosticCode, DiagnosticSummary};
use parseforest::forest::{Forest, ForestBuilder, IdRemap, NodeKind};
use parseforest::grammar::minilang;
use parseforest::incremental::{
    audit_reuse, compute_reuse, Edit, ReuseLedger, ReuseRecord, SpanMap,
};
use parseforest::lexicon::{Span, Token, TokenKind};
use parseforest::parser::parse;
use parseforest::Engine;

fn token(kind: TokenKind, text: &str, start: usize, end: usize) -> Token {
    Token::new(kind, text, Span::new(start, end), 1)
}

/// Build the same three-leaf expression slot with two distinct split families
/// in either insertion order. Returns (finished forest, id returned by the
/// first write, id returned by the final write, cumulative remap).
fn build_two_families(add_first: bool) -> (Forest, u64, u64, IdRemap) {
    let grammar = minilang().unwrap();
    let add = grammar.rule_named("expr.add").unwrap().clone();
    let mul = grammar.rule_named("expr.multiply").unwrap().clone();
    let mut builder = ForestBuilder::new(1, 3, grammar.identity());
    let a = builder.leaf(&token(TokenKind::Identifier, "a", 0, 1));
    let plus = builder.leaf(&token(TokenKind::Plus, "+", 1, 2));
    let b = builder.leaf(&token(TokenKind::Identifier, "b", 2, 3));
    let span = Span::new(0, 3);

    let (first_rule, second_rule) = if add_first {
        (&add, &mul)
    } else {
        (&mul, &add)
    };
    let first = builder.branch(
        NodeKind::Expression,
        span,
        first_rule,
        vec![a, plus, b],
        Some(1),
        0,
    );
    let final_id = builder.branch(
        NodeKind::Expression,
        span,
        second_rule,
        vec![a, plus, b],
        Some(1),
        0,
    );
    builder.add_root(final_id, false);
    let (forest, remap) = builder.finish_with_remap();
    (forest, first, final_id, remap)
}

#[test]
fn normalized_family_identity_is_order_independent() {
    let (forest_a, first_a, final_a, _) = build_two_families(true);
    let (forest_b, first_b, final_b, _) = build_two_families(false);

    // The complete normalized family set has one identity regardless of order.
    assert_eq!(final_a, final_b);
    assert_eq!(
        forest_a, forest_b,
        "order-swapped builds must be identical forests"
    );

    let node = forest_a.node(final_a).expect("final id is a live node");
    assert_eq!(node.id, final_a);
    assert_eq!(node.families.len(), 2);
    assert!(forest_a.validate().is_valid());
    assert!(forest_b.validate().is_valid());

    // The first write described the one-family prefix content, so its id was
    // never the identity of the completed node; after rebinding it must not
    // alias the mutated node anymore.
    assert_ne!(first_a, final_a);
    assert_ne!(first_b, final_b);
    assert!(
        !forest_a.contains(first_a),
        "superseded first id must be gone"
    );
    assert!(
        !forest_b.contains(first_b),
        "superseded first id must be gone"
    );
    assert!(!forest_a.contains(first_b));
}

#[test]
fn canonicalization_is_idempotent() {
    let (forest, _, final_id, _) = build_two_families(true);
    let mut again = forest.clone();
    let remap = again.recanonicalize();
    assert!(remap.is_empty(), "canonical forest needs no rebind");
    assert_eq!(again, forest);
    assert!(again.node(final_id).is_some());
}

#[test]
fn rebind_updates_parents_roots_diagnostics_and_ledger() {
    let grammar = minilang().unwrap();
    let add = grammar.rule_named("expr.add").unwrap().clone();
    let mul = grammar.rule_named("expr.multiply").unwrap().clone();
    let statement = grammar.rule_named("expr.statement").unwrap().clone();

    let mut builder = ForestBuilder::new(1, 3, grammar.identity());
    let a = builder.leaf(&token(TokenKind::Identifier, "a", 0, 1));
    let plus = builder.leaf(&token(TokenKind::Plus, "+", 1, 2));
    let b = builder.leaf(&token(TokenKind::Identifier, "b", 2, 3));
    let span = Span::new(0, 3);

    // E starts with one family and already has a parent, a root and a
    // diagnostic association before the equivalent split is appended.
    let e_old = builder.branch(
        NodeKind::Expression,
        span,
        &add,
        vec![a, plus, b],
        Some(1),
        0,
    );
    let p_old = builder.branch(
        NodeKind::ExpressionStatement,
        span,
        &statement,
        vec![e_old],
        None,
        0,
    );
    builder.add_root(p_old, false);
    let mut diagnostic = Diagnostic::error(
        DiagnosticCode::UnexpectedToken,
        Span::new(1, 2),
        "synthetic association",
        1,
    )
    .with_root(p_old);

    // A reuse ledger held against the pre-rebind id space.
    let stale_ledger = ReuseLedger {
        records: vec![ReuseRecord {
            old: e_old,
            new: p_old,
            exact_identity: true,
            shifted: false,
            structural_key: "synthetic-key".into(),
        }],
        invalidated: vec![p_old],
        created: vec![e_old],
    };

    // Appending the equivalent split rebinds E and cascades to P.
    let e_new = builder.branch(
        NodeKind::Expression,
        span,
        &mul,
        vec![a, plus, b],
        Some(1),
        0,
    );

    // The live map evicts superseded ids immediately; a stale handle only
    // reaches the rebound node through the explicit remap resolution.
    assert!(builder.node(e_old).is_none());
    assert!(builder.node(p_old).is_none());
    assert!(builder.node(e_new).is_some());
    let p_live = builder.resolve(p_old);
    assert!(builder.node(p_live).is_some());

    let (forest, remap) = builder.finish_with_remap();

    let p_new = remap.resolve(p_old);
    assert_eq!(p_new, p_live);
    assert_ne!(e_old, e_new);
    assert_ne!(p_old, p_new);
    assert_eq!(remap.resolve(e_old), e_new);

    // Old ids no longer point at content-changed nodes.
    assert!(!forest.contains(e_old));
    assert!(!forest.contains(p_old));
    let e_node = forest.node(e_new).expect("rebound E is live");
    assert_eq!(e_node.families.len(), 2);
    assert_eq!(e_node.id, e_new);

    // Parent references were rewritten and the parent family committed to the
    // rebound child (its id was recomputed through the canonical child id).
    let p_node = forest.node(p_new).expect("rebound parent P is live");
    assert_eq!(p_node.id, p_new);
    assert_eq!(p_node.families.len(), 1);
    assert_eq!(p_node.families[0].children, vec![e_new]);
    assert!(
        forest.validate().is_valid(),
        "{:?}",
        forest.validate().violations
    );

    // Root lists moved with the rebind.
    assert_eq!(forest.roots, vec![p_new]);
    assert!(forest.partial_roots.is_empty());

    // Diagnostic associations move through the same remap; the aggregate view
    // derives its related roots from the rebound diagnostics.
    remap_diagnostics(std::slice::from_mut(&mut diagnostic), &remap);
    assert_eq!(diagnostic.related_root, Some(p_new));
    let summary = DiagnosticSummary::from_diagnostics(std::slice::from_ref(&diagnostic));
    assert_eq!(summary.groups[0].related_roots, vec![p_new]);

    // The reuse ledger follows the rebind and its identity flag is recomputed.
    let updated = stale_ledger.remap_ids(&remap);
    assert_eq!(updated.records.len(), 1);
    assert_eq!(updated.records[0].old, e_new);
    assert_eq!(updated.records[0].new, p_new);
    assert!(!updated.records[0].exact_identity);
    assert_eq!(updated.invalidated, vec![p_new]);
    assert_eq!(updated.created, vec![e_new]);
    let live_ids: Vec<u64> = updated
        .records
        .iter()
        .flat_map(|record| [record.old, record.new])
        .chain(updated.invalidated.iter().copied())
        .chain(updated.created.iter().copied())
        .collect();
    for id in live_ids {
        assert!(forest.contains(id), "ledger id {id:016x} must be live");
    }
}

#[test]
fn engine_ambiguous_forest_keeps_every_reference_consistent() {
    let engine = Engine::new("a+b*c;").unwrap();
    let forest = engine.forest();
    let report = forest.validate();
    assert!(report.is_valid(), "{}", format!("{:?}", report.violations));

    for (key, node) in &forest.nodes {
        assert_eq!(key, &node.id, "map key must equal node id");
    }
    for diagnostic in engine.diagnostics() {
        if let Some(root) = diagnostic.related_root {
            assert!(forest.contains(root), "diagnostic root must resolve");
        }
    }

    // The canonical signature and full-reference comparison stay equivalent.
    assert!(engine.compare_full().equivalent);
    let manifest = parseforest::forest::build_manifest(forest);
    assert!(manifest.validate_against(forest).is_ok());
}

#[test]
fn reuse_audit_stays_valid_across_a_real_edit() {
    let grammar = minilang().unwrap();
    let before_source = "a+b;";
    let after_source = "a+c;";
    let edit = Edit::new(2, 3, "c"); // replace the `b` leaf with `c`, same width
    let previous = parse(before_source, &grammar, 1);
    let current = parse(after_source, &grammar, 2);
    let map = SpanMap::new(edit.old_span(), edit.replacement.len());
    let ledger = compute_reuse(&previous.forest, &current.forest, &map);
    let audit = audit_reuse(&previous.forest, &current.forest, &map, &ledger);
    assert!(audit.is_valid(), "audit violations: {:?}", audit.violations);

    // Every old node is classified exactly once as a reuse record or invalidated.
    assert_eq!(
        ledger.reused_count() + ledger.invalidated.len(),
        previous.forest.nodes.len()
    );
}

#[test]
fn repeated_parses_produce_identical_canonical_forests() {
    // Deterministic content addressing: the same source rebuilt independently
    // yields the same node ids and an equal forest.
    let grammar = minilang().unwrap();
    let first = parse("emit(1, a+b*c);", &grammar, 1);
    let second = parse("emit(1, a+b*c);", &grammar, 1);
    assert_eq!(first.forest, second.forest);
    assert!(first.forest.validate().is_valid());
}

#[test]
fn remap_resolves_through_chains_of_rebinds() {
    let mut remap = IdRemap::new();
    remap.insert_alias(1, 2);
    remap.insert_alias(2, 3);
    remap.insert_alias(3, 4);
    assert_eq!(remap.resolve(1), 4);
    assert_eq!(remap.resolve(2), 4);
    assert_eq!(remap.resolve(3), 4);
    assert_eq!(remap.resolve(4), 4);
    assert_eq!(remap.resolve(99), 99);
}
