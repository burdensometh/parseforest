use parseforest::forest::{
    decode_snapshot, decode_verified_snapshot, encode_snapshot, forest_digest, ChoicePolicy,
    LoadMode, SnapshotError, SnapshotHeader,
};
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
fn verified_snapshot_round_trips_by_restore() {
    let mut engine = Engine::new("let x = a+b*c;").unwrap();
    engine.apply_edit(1, Edit::new(4, 5, "total")).unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    assert!(snapshot.starts_with("PARSEFOREST\t3\n"));
    let payload = decode_verified_snapshot(&snapshot).unwrap();
    assert_eq!(payload.revision, 2);
    assert_eq!(payload.status, "complete");
    assert!(!payload.nodes.is_empty());
    assert_eq!(payload.forest_digest, forest_digest(engine.forest()));

    let mut restored = Engine::new("").unwrap();
    restored.load_text(&snapshot).unwrap();
    assert_eq!(restored.source(), engine.source());
    assert_eq!(restored.revision(), 2);
    assert_eq!(restored.status(), ParseStatus::Complete);
    assert_eq!(
        restored.forest().canonical_signature(),
        engine.forest().canonical_signature()
    );
    assert_eq!(restored.forest(), engine.forest());
}

#[test]
fn verified_snapshot_round_trips_by_recompute() {
    let mut engine = Engine::new("let broken = (1 + 2 let kept = 9;").unwrap();
    assert_eq!(engine.status(), ParseStatus::Recovered);
    let snapshot = engine.snapshot_text().unwrap();

    let mut restored = Engine::new("").unwrap();
    restored
        .load_text_with(&snapshot, LoadMode::Recompute)
        .unwrap();
    assert_eq!(restored.source(), engine.source());
    assert_eq!(restored.status(), ParseStatus::Recovered);
    assert_eq!(
        restored.forest().canonical_signature(),
        engine.forest().canonical_signature()
    );
    let mut before: Vec<_> = engine
        .diagnostics()
        .iter()
        .map(|item| item.semantic_key())
        .collect();
    before.sort();
    let mut after: Vec<_> = restored
        .diagnostics()
        .iter()
        .map(|item| item.semantic_key())
        .collect();
    after.sort();
    assert_eq!(before, after);
    assert!(restored.compare_full().equivalent);
}

#[test]
fn legacy_source_only_v2_snapshot_still_loads() {
    let grammar = minilang().unwrap();
    let header = SnapshotHeader {
        version: 2,
        grammar_identity: grammar.identity(),
        revision: 7,
        source: "a+b;".into(),
    };
    let legacy = encode_snapshot(&header);
    assert!(legacy.starts_with("PARSEFOREST\t2\n"));
    // The v2 decoder itself is unchanged.
    let decoded = decode_snapshot(&legacy).unwrap();
    assert_eq!(decoded.revision, 7);

    let mut engine = Engine::with_grammar("", grammar).unwrap();
    // A source-only snapshot is always rebuilt by re-parsing.
    engine.load_text(&legacy).unwrap();
    assert_eq!(engine.source(), "a+b;");
    assert_eq!(engine.revision(), 7);
    assert!(engine.compare_full().equivalent);
}

#[test]
fn new_saves_always_use_verified_format() {
    let mut engine = Engine::new("emit(1);").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    assert!(snapshot.contains("\nNODE\t"));
    assert!(snapshot.contains("\nFAMILY\t"));
    assert!(snapshot.contains("\nSUMMARY\t"));
    assert!(snapshot.contains("\nDIAG\t") || snapshot.contains("\nSOURCE\t"));
    assert!(decode_verified_snapshot(&snapshot).is_ok());
    assert!(matches!(
        decode_snapshot(&snapshot).unwrap_err(),
        SnapshotError::UnsupportedVersion(3)
    ));
}

#[test]
fn truncated_snapshot_is_rejected() {
    let mut engine = Engine::new("a+b;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let truncated = snapshot.lines().take(4).collect::<Vec<_>>().join("\n");
    assert!(matches!(
        decode_verified_snapshot(&truncated).unwrap_err(),
        SnapshotError::MissingCommit
    ));
    let legacy = encode_snapshot(&SnapshotHeader {
        version: 2,
        grammar_identity: engine.grammar().identity(),
        revision: 1,
        source: "a+b;".into(),
    });
    let legacy_truncated = legacy.lines().take(3).collect::<Vec<_>>().join("\n");
    assert!(matches!(
        decode_snapshot(&legacy_truncated).unwrap_err(),
        SnapshotError::MissingCommit
    ));
}

#[test]
fn tampered_commit_tail_is_rejected() {
    let mut engine = Engine::new("let x = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    // Replace the commit value rather than prefixing it, so the trailer parses
    // but no longer matches the body digest.
    let commit_pos = snapshot.find("COMMIT\t").unwrap();
    let tampered = format!("{}COMMIT\t{:016x}\n", &snapshot[..commit_pos], 0u64);
    assert!(matches!(
        decode_verified_snapshot(&tampered).unwrap_err(),
        SnapshotError::DigestMismatch { .. }
    ));
}

#[test]
fn trailing_garbage_after_commit_is_rejected() {
    let mut engine = Engine::new("let x = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let corrupt = [
        format!("{snapshot}NODE\t0\n"),
        format!("{snapshot} "),
        format!("{snapshot}\n"),
        format!("{snapshot}\t"),
    ];
    for candidate in corrupt {
        assert!(
            decode_verified_snapshot(&candidate).is_err(),
            "tail corruption was accepted"
        );
        let mut engine = Engine::new("keep;").unwrap();
        assert!(engine.load_text(&candidate).is_err());
        assert_eq!(engine.source(), "keep;");
    }
    // The exact canonical text (single trailing newline) remains valid.
    assert!(decode_verified_snapshot(&snapshot).is_ok());
}

#[test]
fn tampered_node_drift_is_detected() {
    let mut engine = Engine::new("let x = a+b;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    // Corrupt a byte inside a NODE line but keep the COMMIT line structurally
    // present; the body digest must fail first.
    let node_pos = snapshot.find("\nNODE\t").unwrap() + 1;
    let mut bytes = snapshot.into_bytes();
    bytes[node_pos + 8] = if bytes[node_pos + 8] == b'0' {
        b'1'
    } else {
        b'0'
    };
    let corrupted = String::from_utf8(bytes).unwrap();
    assert!(matches!(
        decode_verified_snapshot(&corrupted).unwrap_err(),
        SnapshotError::DigestMismatch { .. }
    ));
}

#[test]
fn forged_body_with_matching_commit_still_fails_identity_check() {
    // Re-trailing a tampered body cannot bypass content verification: the
    // saved node ids are recomputed and must match their content hashes.
    let mut engine = Engine::new("let x = a+b;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let commit_pos = snapshot.find("COMMIT\t").unwrap();
    let body = &snapshot[..commit_pos];
    let line_start = body.find("\nNODE\t").unwrap() + 1;
    let line_end = body[line_start..].find('\n').unwrap() + line_start;
    let line = &body[line_start..line_end];
    let mut fields: Vec<&str> = line.split('\t').collect();
    // NODE layout: tag, id, content-digest, kind, start, end, recovered, text.
    let original_id = fields[1].to_string();
    fields[1] = "ffffffffffffffff";
    let forged_line = fields.join("\t");
    let forged_body = format!(
        "{}{}{}",
        &body[..line_start],
        forged_line,
        &body[line_end..]
    );
    let digest = parseforest::stable_hash(&[forged_body.as_bytes()]);
    let forged = format!("{forged_body}COMMIT\t{digest:016x}\n");
    let error = decode_verified_snapshot(&forged).unwrap_err();
    // Renaming a node id breaks the graph in at least one way: its FAMILY rows
    // can no longer attach (FAMILY.node), the roots can no longer resolve it
    // (MissingRoot), or the fresh id collides with another entry
    // (DuplicateNode). Every variant rejects the snapshot before commit.
    assert!(
        matches!(error, SnapshotError::MissingRoot(_))
            || matches!(error, SnapshotError::DuplicateNode(_))
            || matches!(error, SnapshotError::InvalidField("FAMILY.node")),
        "got {error:?}"
    );
    let _ = original_id;
}

#[test]
fn family_referencing_missing_child_is_rejected() {
    let snapshot = verified_snapshot_with_family_child("00000000000000ff");
    assert!(matches!(
        decode_verified_snapshot(&snapshot).unwrap_err(),
        SnapshotError::MissingChild { .. }
    ));
}

#[test]
fn two_node_cycle_is_rejected() {
    // Rewire two branch nodes so each points at the other. The decoder must
    // refuse the graph either at span nesting or at the explicit cycle check.
    let mut engine = Engine::new("let x = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let commit_pos = snapshot.find("COMMIT\t").unwrap();
    let body = &snapshot[..commit_pos];

    let mut branch_ids: Vec<String> = body
        .lines()
        .filter(|line| line.starts_with("NODE\t"))
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            // NODE: tag(0), id(1), digest(2), kind(3), start(4), end(5),
            // recovered(6), text(7). Branches carry empty token text.
            (fields[7].is_empty()).then(|| fields[1].to_string())
        })
        .collect();
    branch_ids.sort();
    let first = branch_ids[0].clone();
    let second = branch_ids[1].clone();

    let mut forged = String::new();
    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("FAMILY\t") {
            let mut fields: Vec<&str> = rest.split('\t').collect();
            // FAMILY rest: node(0) fid(1) rule(2) ... children(7).
            if fields[0] == first {
                fields[7] = &second;
            } else if fields[0] == second {
                fields[7] = &first;
            }
            forged.push_str("FAMILY\t");
            forged.push_str(&fields.join("\t"));
            forged.push('\n');
        } else {
            forged.push_str(line);
            forged.push('\n');
        }
    }
    let snapshot = retrail(&forged);
    let error = decode_verified_snapshot(&snapshot).unwrap_err();
    assert!(
        matches!(error, SnapshotError::Cycle(_))
            || matches!(error, SnapshotError::ChildOutsideParent { .. }),
        "got {error:?}"
    );
}

#[test]
fn unknown_rule_key_is_rejected_by_engine() {
    use parseforest::forest::{Node, NodeKind, PackedFamily, SnapshotPayload};
    use parseforest::lexicon::Span;

    // A decoded payload whose single family references a rule key absent from
    // the engine grammar. The snapshot decoder cannot produce this through
    // text alone (family ids are content-addressed over the rule and would
    // fail the family identity check first), so the engine-level grammar
    // guard is exercised against a hand-built payload.
    let family = PackedFamily::new(0x0000_0000_0000_00ff, Vec::new(), None, 0, 0, "ghost.rule");
    let node = Node {
        id: 0x0000_0000_0000_0001,
        kind: NodeKind::Document,
        span: Span::new(0, 0),
        token_text: None,
        families: vec![family],
        recovered: false,
    };
    let payload = SnapshotPayload {
        version: 3,
        grammar_identity: minilang().unwrap().identity(),
        revision: 1,
        status: "complete".into(),
        source: String::new(),
        source_hash: parseforest::stable_hash(&[b""]),
        source_len: 0,
        forest_digest: 0,
        diagnostic_digest: 0,
        roots: vec![node.id],
        partial_roots: Vec::new(),
        nodes: vec![node],
        diagnostics: Vec::new(),
    };
    let engine = Engine::new("").unwrap();
    let error = engine.verify_snapshot_grammar(&payload).unwrap_err();
    assert!(
        matches!(error, EngineError::Snapshot(SnapshotError::UnknownRule(_))),
        "got {error:?}"
    );
}

#[test]
fn grammar_mismatch_does_not_replace_state() {
    let mut engine = Engine::new("a+b;").unwrap();
    let header = SnapshotHeader {
        version: 2,
        grammar_identity: 0xdead_beef,
        revision: 3,
        source: "a+b;".into(),
    };
    let legacy = encode_snapshot(&header);
    let error = engine.load_text(&legacy).unwrap_err();
    assert!(matches!(error, EngineError::GrammarMismatch { .. }));
    assert_eq!(engine.source(), "a+b;");
    assert_eq!(engine.revision(), 1);
}

#[test]
fn corrupted_snapshot_never_replaces_current_state() {
    let mut engine = Engine::new("let keep = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let truncated = snapshot.lines().take(2).collect::<Vec<_>>().join("\n");
    let error = engine.load_text(&truncated).unwrap_err();
    assert!(matches!(error, EngineError::Snapshot(_)));
    assert_eq!(engine.source(), "let keep = 1;");
    assert_eq!(engine.revision(), 1);
}

#[test]
fn recompute_mode_detects_saved_forest_digest_drift() {
    // Rewrite the forest digest in SUMMARY to a wrong value but re-trailer the
    // COMMIT so the body passes; the cross-digest verification must reject it.
    let snapshot = retrail_with_summary_field(3, "ffffffffffffffff");
    let error = decode_verified_snapshot(&snapshot).unwrap_err();
    assert!(matches!(error, SnapshotError::ForestDigestMismatch { .. }));
}

#[test]
fn node_content_digest_drift_is_rejected() {
    // A forged NODE content digest with a recomputed COMMIT cannot hide a
    // changed node from the per-node content verification.
    let snapshot = verified_snapshot_with_node_digest("ffffffffffffffff");
    let error = decode_verified_snapshot(&snapshot).unwrap_err();
    assert!(matches!(error, SnapshotError::IdentityMismatch { .. }));
}

#[test]
fn source_digest_drift_is_rejected() {
    // Rewrite the source hash in SUMMARY while keeping the body committed.
    let snapshot = retrail_with_summary_field(2, "ffffffffffffffff");
    let error = decode_verified_snapshot(&snapshot).unwrap_err();
    assert!(matches!(error, SnapshotError::SourceDigestMismatch { .. }));
}

#[test]
fn restored_forest_survives_independent_validation() {
    let mut engine = Engine::new("let broken = (1 let kept = 2;").unwrap();
    assert_eq!(engine.status(), ParseStatus::Recovered);
    let snapshot = engine.snapshot_text().unwrap();
    let mut restored = Engine::new("").unwrap();
    restored.load_text(&snapshot).unwrap();
    assert!(restored.forest().validate().is_valid());
    assert_eq!(restored.forest(), engine.forest());
    assert_eq!(restored.diagnostics(), engine.diagnostics());
}

#[test]
fn save_writes_temporary_then_renames() {
    let dir = std::env::temp_dir().join(format!("parseforest-snap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("round.pf");
    let mut engine = Engine::new("a+b*c;").unwrap();
    engine.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("PARSEFOREST\t3\n"));
    let mut other = Engine::new("").unwrap();
    other.load(&path).unwrap();
    assert_eq!(other.forest(), engine.forest());
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------------
// Snapshot mutation helpers. Each rebuilds the COMMIT trailer so the body
// digest passes, forcing the decoder to reach the deeper content checks.
// ---------------------------------------------------------------------------

fn split_body_commit(snapshot: &str) -> (&str, &str) {
    let pos = snapshot.find("COMMIT\t").unwrap();
    (&snapshot[..pos], &snapshot[pos..])
}

fn retrail(body: &str) -> String {
    let digest = parseforest::stable_hash(&[body.as_bytes()]);
    format!("{body}COMMIT\t{digest:016x}\n")
}

fn verified_snapshot_with_family_child(child_hex: &str) -> String {
    let mut engine = Engine::new("let x = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let (body, _) = split_body_commit(&snapshot);
    let family_pos = body.find("\nFAMILY\t").unwrap() + 1;
    let family_end = body[family_pos..].find('\n').unwrap() + family_pos;
    let line = &body[family_pos..family_end];
    let mut fields: Vec<&str> = line.split('\t').collect();
    // Full FAMILY line: tag(0) node(1) fid(2) rule(3) split(4) prec(5)
    // cost(6) label(7) children(8).
    assert_eq!(fields[0], "FAMILY");
    fields[8] = child_hex;
    let forged = fields.join("\t");
    retrail(&format!(
        "{}{}{}",
        &body[..family_pos],
        forged,
        &body[family_end..]
    ))
}

fn verified_snapshot_with_node_digest(digest_hex: &str) -> String {
    let mut engine = Engine::new("let x = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let (body, _) = split_body_commit(&snapshot);
    let node_pos = body.find("\nNODE\t").unwrap() + 1;
    let node_end = body[node_pos..].find('\n').unwrap() + node_pos;
    let line = &body[node_pos..node_end];
    let mut fields: Vec<&str> = line.split('\t').collect();
    // Full NODE line: tag(0) id(1) content-digest(2) kind(3) ...
    assert_eq!(fields[0], "NODE");
    fields[2] = digest_hex;
    let forged = fields.join("\t");
    retrail(&format!(
        "{}{}{}",
        &body[..node_pos],
        forged,
        &body[node_end..]
    ))
}

fn retrail_with_summary_field(field: usize, value: &str) -> String {
    let mut engine = Engine::new("let x = 1;").unwrap();
    let snapshot = engine.snapshot_text().unwrap();
    let (body, _) = split_body_commit(&snapshot);
    let summary_pos = body.find("SUMMARY\t").unwrap();
    let summary_end = body[summary_pos..].find('\n').unwrap() + summary_pos;
    let line = &body[summary_pos..summary_end];
    let mut fields: Vec<&str> = line.split('\t').collect();
    // Full SUMMARY line: tag(0) len(1) source-hash(2) forest-digest(3)
    // diagnostic-digest(4).
    assert_eq!(fields[0], "SUMMARY");
    fields[field] = value;
    let forged = fields.join("\t");
    retrail(&format!(
        "{}{}{}",
        &body[..summary_pos],
        forged,
        &body[summary_end..]
    ))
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
