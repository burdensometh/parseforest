//! End-to-end checks for the diagnostic lifecycle ledger contract.
//!
//! These tests exercise the public Rust API and the line-protocol command.
//! They are intentionally behaviour-focused: invalidation on edit-region
//! intersection, span-mapped preservation, fresh identities for semantic
//! change, old-to-new links with revisions and partial roots, and immutable
//! pagination across later edits.

use parseforest::diagnostics::{
    DiagnosticLedgerCursor, DiagnosticLedgerError, DiagnosticLifecycleLedger, LifecycleKind,
};
use parseforest::incremental::{Edit, Engine};
use parseforest::protocol::{Command, ProtocolServer};
use parseforest::DiagnosticCode;

const SEMI_CHAIN: &str = "let a = 1 let b = 2 let c = 3 let d = 4;";

fn page_all(
    ledger: &DiagnosticLifecycleLedger,
    page_size: usize,
) -> Vec<parseforest::diagnostics::DiagnosticLifecycleRow> {
    let mut cursor = DiagnosticLedgerCursor::first(ledger.to_revision);
    let mut rows = Vec::new();
    loop {
        let page = ledger.page(cursor, page_size).expect("page should succeed");
        rows.extend(page.rows.iter().cloned());
        match page.next {
            Some(next) => cursor = next,
            None => break,
        }
    }
    rows
}

#[test]
fn initial_publication_births_every_diagnostic_with_partial_root() {
    let engine = Engine::new("let first = 1 let second = 2;").unwrap();
    let ledger = engine.diagnostic_ledger();
    assert_eq!(ledger.from_revision, 1);
    assert_eq!(ledger.to_revision, 1);
    assert_eq!(ledger.counts.born, 1);
    let row = &ledger.rows[0];
    assert_eq!(row.kind, LifecycleKind::Born);
    assert_eq!(
        row.new.as_ref().unwrap().code(),
        DiagnosticCode::MissingSemicolon
    );
    let diagnostic = &engine.diagnostics()[0];
    assert_eq!(row.related_partial_root, diagnostic.related_root);
    let root = diagnostic
        .related_root
        .expect("missing semicolon owns a partial root");
    assert!(engine.forest().partial_roots.contains(&root));
    assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
}

#[test]
fn outside_shift_preserves_identity_and_carries_revisions_and_roots() {
    let mut engine = Engine::new("let first = 1 let second = 2;").unwrap();
    let initial = engine.diagnostic_ledger().clone();
    let old_diagnostic = &engine.diagnostics()[0].clone();
    let old_root = old_diagnostic.related_root.unwrap();
    let old_id = initial.rows[0].new_id.unwrap();

    engine.apply_edit(1, Edit::new(4, 9, "firstname")).unwrap();

    assert_eq!(engine.revision(), 2);
    assert!(engine.compare_full().equivalent);
    let ledger = engine.diagnostic_ledger();
    assert_eq!(ledger.from_revision, 1);
    assert_eq!(ledger.to_revision, 2);
    assert_eq!(ledger.counts.shifted, 1);
    assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);

    let row = &ledger.rows[0];
    assert_eq!(row.kind, LifecycleKind::Shifted);
    // The thread identity is the one born at revision 1 (threaded through).
    assert_eq!(row.id, old_id);
    assert_eq!(row.old_id, Some(old_id));
    assert_eq!(row.new_id, Some(old_id));
    assert_eq!(row.from_revision, 1);
    assert_eq!(row.to_revision, 2);
    assert_eq!(row.old.as_ref().unwrap().revision(), 1);
    assert_eq!(row.new.as_ref().unwrap().revision(), 2);
    assert_eq!(row.old.as_ref().unwrap().span().start, 13);
    assert_eq!(row.new.as_ref().unwrap().span().start, 17);
    assert_eq!(
        row.mapped_span,
        Some(parseforest::lexicon::Span::new(17, 17))
    );
    // The association exposes the old-to-new link.
    let association = row.association().unwrap();
    assert_eq!(
        association.old_span,
        parseforest::lexicon::Span::new(13, 13)
    );
    assert_eq!(
        association.new_span,
        parseforest::lexicon::Span::new(17, 17)
    );
    // The associated partial root is the NEW revision's recovery root.
    let new_root = engine.diagnostics()[0].related_root.unwrap();
    assert_eq!(row.related_partial_root, Some(new_root));
    assert_ne!(new_root, old_root);
    assert!(engine.forest().partial_roots.contains(&new_root));
    assert_eq!(row.old.as_ref().unwrap().related_root(), Some(old_root));

    // The archive retains the initial period too.
    assert_eq!(
        engine
            .diagnostic_ledger_archive()
            .revisions()
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    let old_period = engine.diagnostic_ledger_archive().get(1).unwrap();
    assert_eq!(old_period.rows[0].kind, LifecycleKind::Born);
}

#[test]
fn edit_region_intersection_is_invalidated_and_fix_has_no_successor() {
    let mut engine = Engine::new("let first = 1 let second = 2;").unwrap();
    // Insert the missing semicolon exactly at the diagnostic point (13..13).
    engine.apply_edit(1, Edit::new(13, 13, ";")).unwrap();
    assert_eq!(engine.revision(), 2);
    assert!(engine.diagnostics().is_empty());
    assert_eq!(engine.status(), parseforest::ParseStatus::Complete);
    assert!(engine.compare_full().equivalent);

    let ledger = engine.diagnostic_ledger();
    assert_eq!(ledger.counts.invalidated, 1);
    assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
    let row = &ledger.rows[0];
    assert_eq!(row.kind, LifecycleKind::Invalidated);
    assert_eq!(
        row.old.as_ref().unwrap().code(),
        DiagnosticCode::MissingSemicolon
    );
    assert_eq!(row.new, None);
    assert_eq!(row.new_id, None);
    assert!(row.association().is_none());
}

#[test]
fn region_edit_cuts_old_identity_and_births_replacement() {
    let mut engine = Engine::new("let broken = (1 + 2 let kept = 9;").unwrap();
    assert!(engine
        .diagnostics()
        .iter()
        .any(|d| d.code == DiagnosticCode::MissingRightParen));
    // Replace the `2` at bytes 18..19 with `2)`, balancing the group.
    engine.apply_edit(1, Edit::new(18, 19, "2)")).unwrap();
    assert!(engine.compare_full().equivalent);

    let ledger = engine.diagnostic_ledger();
    assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
    assert_eq!(ledger.counts.invalidated, 1);
    assert_eq!(ledger.counts.born, 1);

    let invalidated = ledger.invalidated()[0];
    assert_eq!(
        invalidated.old.as_ref().unwrap().code(),
        DiagnosticCode::MissingRightParen
    );
    assert_eq!(invalidated.new, None);

    let born = ledger.born()[0];
    assert_eq!(
        born.new.as_ref().unwrap().code(),
        DiagnosticCode::MissingSemicolon
    );
    assert!(born.related_partial_root.is_some());
    // The forced-invalidated thread must not be linked to the new identity.
    assert!(invalidated.association().is_none());
}

#[test]
fn same_code_semantic_change_mints_new_identity_through_public_api() {
    use parseforest::diagnostics::{DiagnosticCode as Code, RecoveryAction};
    use parseforest::incremental::SpanMap;
    use parseforest::lexicon::{Span, TokenKind};
    use parseforest::Diagnostic;

    let old = Diagnostic::error(
        Code::EmptyArgument,
        Span::empty(5),
        "a call needs at least one argument",
        1,
    )
    .with_expected(vec![
        TokenKind::Identifier,
        TokenKind::Number,
        TokenKind::LeftParen,
    ]);
    let new = Diagnostic::error(
        Code::EmptyArgument,
        Span::empty(5),
        "an argument is missing between separators",
        2,
    )
    .with_expected(vec![
        TokenKind::Identifier,
        TokenKind::Number,
        TokenKind::LeftParen,
    ]);
    let map = SpanMap::new(Span::new(50, 50), 0);

    // The `DiagnosticLedger` alias must name the same type.
    let ledger: parseforest::DiagnosticLedger =
        DiagnosticLifecycleLedger::reconcile(1, 2, &map, &[old], &[new]);
    assert_eq!(ledger.counts.reidentified, 1);
    let row = &ledger.rows[0];
    assert_eq!(row.kind, LifecycleKind::Reidentified);
    let old_id = row.old_id.unwrap();
    let new_id = row.new_id.unwrap();
    assert_ne!(old_id, new_id);
    assert_eq!(row.id, old_id);
    let link = row.association().unwrap();
    assert_eq!(link.old_id, old_id);
    assert_eq!(link.new_id, new_id);
    assert!(ledger.audit().is_valid());

    // Same semantics (only coordinates differ) keeps one identity.
    let shifted_new = Diagnostic::error(
        Code::MissingSemicolon,
        Span::empty(21),
        "the statement is missing a semicolon",
        2,
    )
    .with_expected(vec![TokenKind::Semicolon])
    .with_action(RecoveryAction::Insert {
        kind: TokenKind::Semicolon,
        at: 21,
    });
    let old_semi = Diagnostic::error(
        Code::MissingSemicolon,
        Span::empty(17),
        "the statement is missing a semicolon",
        1,
    )
    .with_expected(vec![TokenKind::Semicolon])
    .with_action(RecoveryAction::Insert {
        kind: TokenKind::Semicolon,
        at: 17,
    });
    let shift_map = SpanMap::new(Span::new(0, 4), 8); // delta +4 before the point
    let continued =
        DiagnosticLifecycleLedger::reconcile(1, 2, &shift_map, &[old_semi], &[shifted_new]);
    assert_eq!(continued.counts.shifted, 1);
    assert_eq!(continued.rows[0].old_id, continued.rows[0].new_id);
    assert!(continued.audit().is_valid());
}

#[test]
fn held_ledger_pagination_is_unchanged_by_later_edits() {
    let mut engine = Engine::new(SEMI_CHAIN).unwrap();
    assert_eq!(engine.diagnostics().len(), 3);

    // Take an owned snapshot and page through it with size 1.
    let held = engine.diagnostic_ledger_snapshot();
    let original_rows = held.rows.clone();
    let digest = held.ledger_id;
    assert_eq!(held.counts.born, 3);

    let first_page = held.page(DiagnosticLedgerCursor::first(1), 1).unwrap();
    assert_eq!(first_page.total, 3);
    assert_eq!(first_page.rows.len(), 1);
    assert!(first_page.next.is_some());

    // Edit the first identifier; every diagnostic lies after the edit and
    // shifts by one byte.
    engine.apply_edit(1, Edit::new(4, 5, "aa")).unwrap();
    assert_eq!(engine.revision(), 2);
    assert!(engine.compare_full().equivalent);
    assert_eq!(engine.diagnostic_ledger().counts.shifted, 3);

    // The held ledger is byte-for-byte the same account book.
    assert_eq!(held.ledger_id, digest);
    assert_eq!(held.rows, original_rows);
    let paged = page_all(&held, 1);
    assert_eq!(paged, original_rows);
    for page_cursor in [DiagnosticLedgerCursor::first(1)] {
        let page = held.page(page_cursor, 10).unwrap();
        assert_eq!(page.revision, 1);
        assert_eq!(page.total, 3);
    }

    // The engine archive also serves old cursors from the pre-edit period.
    let old_page = engine
        .diagnostic_ledger_page(DiagnosticLedgerCursor::first(1), 10)
        .unwrap();
    assert_eq!(old_page.revision, 1);
    assert_eq!(old_page.rows, original_rows);

    // A cursor pinned to the new revision cannot page the held old ledger.
    let stale = held.page(DiagnosticLedgerCursor::first(2), 10);
    assert!(matches!(
        stale,
        Err(DiagnosticLedgerError::RevisionChanged {
            cursor: 2,
            ledger: 1
        })
    ));
    assert!(held
        .page(DiagnosticLedgerCursor::first(1), 0)
        .is_err_and(|e| matches!(e, DiagnosticLedgerError::ZeroPageSize)));
}

#[test]
fn protocol_ledger_pagination_survives_an_intervening_edit() {
    let mut server = ProtocolServer::new().unwrap();
    let parsed = server.execute(Command::parse(&format!("PARSE {SEMI_CHAIN}")).unwrap());
    assert!(parsed.ok, "{:?}", parsed.fields);

    let first = server.execute(Command::parse("DIAG_LEDGER 1").unwrap());
    assert!(first.ok, "{:?}", first.fields);
    assert!(first.fields.iter().any(|f| f == "total=3"));
    assert!(first.fields.iter().any(|f| f == "returned=1"));
    let next_field = first
        .fields
        .iter()
        .find_map(|f| f.strip_prefix("next="))
        .expect("page reports a next cursor");
    assert_ne!(next_field, "-");

    // Advance the engine while pagination of the first ledger is in flight.
    let edited = server.execute(Command::parse("EDIT 1 4 5 aa").unwrap());
    assert!(edited.ok, "{:?}", edited.fields);

    // Walk the OLD ledger's pages using cursors issued before the edit.
    let mut cursor = next_field.to_string();
    let mut old_rows_seen = 0;
    loop {
        let response = server.execute(Command::parse(&format!("DIAG_LEDGER 1 {cursor}")).unwrap());
        assert!(
            response.ok,
            "old cursor page must stay valid: {:?}",
            response.fields
        );
        assert!(response.fields.iter().any(|f| f == "revision=1"));
        old_rows_seen += response
            .fields
            .iter()
            .filter(|f| f.starts_with("row id="))
            .count();
        let next = response
            .fields
            .iter()
            .find_map(|f| f.strip_prefix("next="))
            .unwrap();
        if next == "-" {
            break;
        }
        cursor = next.to_string();
    }
    assert_eq!(old_rows_seen, 2, "first page already consumed one row");

    // A fresh query sees the new revision ledger.
    let current = server.execute(Command::parse("DIAG_LEDGER").unwrap());
    assert!(current.ok, "{:?}", current.fields);
    assert!(current.fields.iter().any(|f| f == "revision=2"));
    assert!(current
        .fields
        .iter()
        .any(|f| f.contains("counts=preserved=0,shifted=3")));

    // Unknown cursors are rejected as errors, not silently rewritten.
    let bad = server.execute(Command::parse("DIAG_LEDGER 1 1:deadbeef").unwrap());
    assert!(!bad.ok);

    // Command aliases are accepted.
    assert!(Command::parse("LEDGER").is_ok());
    let alias = server.execute(Command::parse("DIAGNOSTIC_LEDGER 5").unwrap());
    assert!(alias.ok, "{:?}", alias.fields);
}

#[test]
fn repeated_edits_keep_every_ledger_auditable_and_full_equivalent() {
    let mut engine = Engine::new("let value_0 = a0 + b0;\nlet value_1 = c1 * d1;").unwrap();

    let a0 = engine.source().find("a0").unwrap();
    engine
        .apply_edit(1, Edit::new(a0, a0 + 2, "alpha"))
        .unwrap();
    assert_eq!(engine.revision(), 2);

    // The second coordinate is recomputed against the shifted source.
    let c1 = engine.source().find("c1").unwrap();
    engine
        .apply_edit(2, Edit::new(c1, c1 + 2, "gamma"))
        .unwrap();
    assert_eq!(engine.revision(), 3);

    for ledger in engine.diagnostic_ledger_archive().iter() {
        assert!(ledger.audit().is_valid(), "{:?}", ledger.audit().violations);
    }
    assert!(engine.compare_full().equivalent);
    // The archive contains the initial period plus both transitions.
    assert_eq!(engine.diagnostic_ledger_archive().len(), 3);
}

#[test]
fn all_public_entry_paths_and_aliases_resolve() {
    use parseforest::diagnostics::diagnostic_ledger::DiagnosticLedger as LedgerA;
    use parseforest::diagnostics::ledger::DiagnosticLedgerCursor as CursorA;
    use parseforest::diagnostics::lifecycle::LifecycleKind as KindA;
    use parseforest::diagnostics::lifecycle_ledger::DiagnosticLifecycleRow as RowA;
    use parseforest::incremental::SpanMap;
    use parseforest::lexicon::Span;

    let diagnostic = parseforest::Diagnostic::error(
        DiagnosticCode::MissingSemicolon,
        Span::empty(3),
        "missing",
        1,
    )
    .with_expected(vec![parseforest::TokenKind::Semicolon]);
    let map = SpanMap::new(Span::new(0, 0), 0);

    // Free-function entry points and the `new` constructor all agree.
    let via_free = parseforest::diagnostics::reconcile_diagnostic_lifecycle(
        1,
        1,
        &map,
        &[],
        &[diagnostic.clone()],
    );
    let via_alias =
        parseforest::diagnostics::build_diagnostic_ledger(1, 1, &map, &[], &[diagnostic.clone()]);
    let via_new = LedgerA::new(1, 1, &map, &[], &[diagnostic]);
    assert_eq!(via_free.ledger_id, via_alias.ledger_id);
    assert_eq!(via_free.ledger_id, via_new.ledger_id);
    assert_eq!(via_free.counts.born, 1);

    let cursor = CursorA::first(1);
    let page = via_free.page(cursor, 10).unwrap();
    assert_eq!(page.total, 1);
    let _row: &RowA = &page.rows[0];
    assert_eq!(_row.kind, KindA::Born);

    // Cursor wire round trip through the Forest-style encoding.
    let decoded = CursorA::decode(&cursor.encode()).unwrap();
    assert_eq!(decoded, cursor);
}
