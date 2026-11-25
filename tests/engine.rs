use parseforest::forest::{decode_snapshot, ChoicePolicy, SnapshotError};
use parseforest::grammar::{encode_v1_rule_table, migrate_v1_rule_table, minilang};
use parseforest::incremental::{Edit, EditError, Engine, EngineError, FaultPoint};
use parseforest::{DiagnosticCode, ParseStatus, TokenKind};

#[test]
fn ambiguous_expression_keeps_multiple_families() {
    let engine = Engine::new("a+b*c;").unwrap();
    assert_eq!(engine.status(), ParseStatus::Complete);
    assert!(engine.forest().stats().ambiguous_nodes >= 1);
    let root = *engine.forest().roots.last().unwrap();
    let stable = engine
        .forest()
        .choose(root, ChoicePolicy::FirstStable)
        .unwrap();
    assert!(stable.render().contains("document.append"));
    assert!(engine.compare_full().equivalent);
}

#[test]
fn local_edit_commits_new_revision_and_matches_full() {
    let mut engine = Engine::new("let x = a+b; let y = x*2;").unwrap();
    let before = engine.revision();
    engine.apply_edit(before, Edit::new(8, 9, "alpha")).unwrap();
    assert_eq!(engine.revision(), before + 1);
    assert!(engine.source().contains("alpha+b"));
    assert!(engine.reuse().reused_count() > 0);
    assert!(engine.compare_full().equivalent);
}

#[test]
fn stale_revision_does_not_change_state() {
    let mut engine = Engine::new("a+b;").unwrap();
    let source = engine.source().to_string();
    let error = engine.apply_edit(0, Edit::new(0, 1, "x")).unwrap_err();
    assert!(matches!(
        error,
        EngineError::Edit(EditError::StaleRevision { .. })
    ));
    assert_eq!(engine.source(), source);
    assert_eq!(engine.revision(), 1);
}

#[test]
fn half_code_point_edit_is_atomic() {
    let mut engine = Engine::new("let 变量 = 1;").unwrap();
    let before = engine.source().to_string();
    let error = engine.apply_edit(1, Edit::new(5, 6, "x")).unwrap_err();
    assert!(matches!(
        error,
        EngineError::Edit(EditError::NotCharBoundary { .. })
    ));
    assert_eq!(engine.source(), before);
}

#[test]
fn missing_parenthesis_preserves_following_declaration() {
    let engine = Engine::new("let broken = (1 + 2 let kept = 9;").unwrap();
    assert_eq!(engine.status(), ParseStatus::Recovered);
    assert!(engine
        .diagnostics()
        .iter()
        .any(|item| item.code == DiagnosticCode::MissingRightParen));
    assert!(engine.forest().canonical_signature().contains("kept"));
    assert!(engine.compare_full().equivalent);
}

#[test]
fn missing_semicolon_is_recovered_before_next_let() {
    let engine = Engine::new("let first = 1 let second = 2;").unwrap();
    assert!(engine
        .diagnostics()
        .iter()
        .any(|item| item.code == DiagnosticCode::MissingSemicolon));
    let signature = engine.forest().canonical_signature();
    assert!(signature.contains("first"));
    assert!(signature.contains("second"));
}

#[test]
fn lexer_reports_invalid_unicode_scalar_span() {
    let engine = Engine::new("let x = 1 § 2;").unwrap();
    let diagnostic = engine
        .diagnostics()
        .iter()
        .find(|item| item.code == DiagnosticCode::InvalidCharacter)
        .unwrap();
    assert_eq!(
        &engine.source()[diagnostic.span.start..diagnostic.span.end],
        "§"
    );
}

#[test]
fn fault_before_commit_leaves_previous_revision() {
    let mut engine = Engine::new("a+b;").unwrap();
    engine.fault_schedule_mut().push(FaultPoint::BeforeCommit);
    let error = engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap_err();
    assert!(matches!(error, EngineError::Fault(_)));
    assert_eq!(engine.source(), "a+b;");
    assert_eq!(engine.revision(), 1);
    assert!(engine.compare_full().equivalent);
}

#[test]
fn complete_snapshot_round_trips() {
    let mut engine = Engine::new("let x = a+b*c;").unwrap();
    engine.apply_edit(1, Edit::new(4, 5, "total")).unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let header = decode_snapshot(&snapshot).unwrap();
    assert_eq!(header.revision, 2);
    let mut restored = Engine::new("").unwrap();
    restored.load_text(&snapshot).unwrap();
    assert_eq!(restored.source(), engine.source());
    assert_eq!(restored.revision(), 2);
    assert_eq!(
        restored.forest().canonical_signature(),
        engine.forest().canonical_signature()
    );
}

#[test]
fn truncated_snapshot_is_rejected() {
    let mut engine = Engine::new("a+b;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let truncated = snapshot.lines().take(4).collect::<Vec<_>>().join("\n");
    let error = decode_snapshot(&truncated).unwrap_err();
    assert!(matches!(error, SnapshotError::MissingCommit));
}

#[test]
fn v1_rule_table_migrates_by_signature_not_position() {
    let original = minilang().unwrap();
    let encoded = encode_v1_rule_table(&original);
    let mut reordered = original.clone();
    reordered.rules.reverse();
    let keys = migrate_v1_rule_table(&encoded, &reordered).unwrap();
    assert_eq!(keys.len(), original.rules.len());
    assert_eq!(keys[0], original.rules[0].key);
}

#[test]
fn call_arguments_and_comments_parse() {
    let engine = Engine::new("// lead\nemit(1, a+b, nested(3));").unwrap();
    assert_eq!(engine.status(), ParseStatus::Complete);
    assert!(engine.diagnostics().is_empty());
    assert!(engine.forest().canonical_signature().contains("expr.call"));
}

#[test]
fn token_stream_has_nonoverlapping_byte_spans() {
    let engine = Engine::new("let 名 = 12;").unwrap();
    engine.tokens().validate_coverage(engine.source()).unwrap();
    assert_eq!(engine.tokens().tokens[0].kind, TokenKind::Let);
    assert_eq!(engine.tokens().tokens.last().unwrap().kind, TokenKind::Eof);
}
