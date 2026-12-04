use parseforest::forest::decode_snapshot;
use parseforest::forest::ForestStats;
use parseforest::incremental::{
    base_digest, revision_digest, ChartSummary, Edit, EditJournal, Engine, EngineError, FaultPoint,
    ForestSummary, JournalError, RelexWindowRecord,
};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let unique = format!(
        "{}-{}-{}",
        label,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_engine(source: &str) -> Engine {
    Engine::new(source).unwrap()
}

fn relex_record(engine: &Engine) -> RelexWindowRecord {
    let window = engine.last_relex_window();
    RelexWindowRecord {
        old_start: window.old_span.start,
        old_end: window.old_span.end,
        first_token: window.first_token,
        past_last_token: window.past_last_token,
    }
}

fn chart_summary(engine: &Engine) -> ChartSummary {
    ChartSummary {
        columns: engine.outcome().chart.columns.len(),
        items: engine.stats().chart_items,
    }
}

fn forest_summary(engine: &Engine) -> ForestSummary {
    ForestSummary::from(engine.forest().stats())
}

#[test]
fn journal_publishes_all_four_segments_per_revision() {
    let dir = temp_dir("segments");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("let x = a+b; let y = x*2;");
    engine.open_journal(&path).unwrap();

    engine
        .apply_edit(engine.revision(), Edit::new(8, 9, "alpha"))
        .unwrap();
    engine
        .apply_edit(engine.revision(), Edit::new(0, 3, "var"))
        .unwrap();

    let journal = EditJournal::open(&path).unwrap();
    let records = journal.revisions();
    // Root plus two published revisions.
    assert_eq!(records.len(), 3);
    let head = records.last().unwrap();
    assert_eq!(head.revision, 3);
    assert_eq!(head.parent_revision, Some(2));
    // Every mandatory segment is populated and agrees with a fresh parse.
    assert!(!head.source.is_empty());
    assert_eq!(head.edits.len(), 1);
    assert!(head.relex.past_last_token >= head.relex.first_token);
    assert!(head.chart.items > 0);
    assert!(head.forest.nodes > 0);
    assert_eq!(head.forest, forest_summary(&engine));
    assert_eq!(head.chart, chart_summary(&engine));
    journal.verify_chain().unwrap();
}

#[test]
fn reopen_replays_complete_revisions_and_matches_full() {
    let dir = temp_dir("reopen");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("let x = a+b*c; emit(x);");
    engine.open_journal(&path).unwrap();
    let revisions = vec![
        (1u64, Edit::new(8, 9, "alpha")),
        (2u64, Edit::new(0, 3, "val")),
        (3u64, Edit::new(20, 20, " // tail")),
    ];
    for (expected, edit) in revisions {
        assert_eq!(engine.revision(), expected);
        engine.apply_edit(expected, edit).unwrap();
        assert!(engine.compare_full().equivalent);
    }
    let expected_source = engine.source().to_string();
    let expected_signature = engine.forest().canonical_signature();
    drop(engine);

    let (restored, recovery) = Engine::reopen(&path).unwrap();
    assert_eq!(recovery.replayed, vec![2, 3, 4]);
    assert!(!recovery.torn_frame_discarded);
    assert_eq!(restored.revision(), 4);
    assert_eq!(restored.source(), expected_source);
    assert_eq!(restored.forest().canonical_signature(), expected_signature);
    assert!(restored.compare_full().equivalent);
    assert_eq!(restored.current_digest(), recovery.head_digest);
    restored.journal().unwrap().verify_chain().unwrap();
}

#[test]
fn torn_frame_after_crash_keeps_previous_complete_revision() {
    let dir = temp_dir("torn");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap();
    let good_source = engine.source().to_string();
    assert_eq!(engine.revision(), 2);

    // Simulate a process disappearing while the next revision's intermediate
    // segments are being written: append a partial frame with no FRAME
    // trailer and an incomplete body.
    let partial = b"BEGIN\t3\nLENGTH\t120\nGRAMMAR\t00112233";
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    use std::io::Write;
    file.write_all(partial).unwrap();
    file.sync_all().unwrap();
    drop(file);

    let (restored, recovery) = Engine::reopen(&path).unwrap();
    assert!(recovery.torn_frame_discarded);
    assert_eq!(restored.revision(), 2);
    assert_eq!(restored.source(), good_source);
    assert!(restored.compare_full().equivalent);
    // The torn revision-3 bytes were physically removed; the revision-2
    // frame (which itself starts with BEGIN) remains intact.
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes.windows(7).any(|window| window == b"BEGIN\t3"));
    assert!(bytes.windows(7).any(|window| window == b"BEGIN\t2"));
    assert_eq!(restored.journal().unwrap().head_revision(), Some(2));
}

#[test]
fn journal_write_fault_publishes_nothing_and_reopens_unchanged() {
    let dir = temp_dir("writefault");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap();

    engine.fault_schedule_mut().push(FaultPoint::JournalWrite);
    let error = engine.apply_edit(2, Edit::new(2, 3, "q")).unwrap_err();
    assert!(
        matches!(error, EngineError::Fault(_)),
        "expected injected fault, got {error:?}"
    );
    // In-memory state stays on the old revision because publication failed.
    assert_eq!(engine.revision(), 2);
    assert_eq!(engine.source(), "z+b;");
    drop(engine);

    let (restored, recovery) = Engine::reopen(&path).unwrap();
    assert!(!recovery.torn_frame_discarded);
    assert_eq!(restored.revision(), 2);
    assert_eq!(restored.source(), "z+b;");
    assert_eq!(recovery.replayed, vec![2]);
}

#[test]
fn journal_sync_fault_leaves_torn_frame_truncated_on_reopen() {
    let dir = temp_dir("syncfault");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();

    engine.fault_schedule_mut().push(FaultPoint::JournalSync);
    let error = engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap_err();
    assert!(
        matches!(error, EngineError::Fault(_)),
        "expected injected fault, got {error:?}"
    );
    assert_eq!(engine.revision(), 1);
    assert_eq!(engine.source(), "a+b;");
    // Bytes reached the file but were never acknowledged as a revision.
    let on_disk = fs::read(&path).unwrap();
    assert!(on_disk.windows(5).any(|window| window == b"BEGIN"));
    drop(engine);

    let (restored, recovery) = Engine::reopen(&path).unwrap();
    assert!(recovery.torn_frame_discarded);
    assert_eq!(restored.revision(), 1);
    assert_eq!(restored.source(), "a+b;");
    assert!(recovery.replayed.is_empty());
}

#[test]
fn repeated_recovery_does_not_reapply_edits() {
    let dir = temp_dir("idempotent");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("let x = 1; let y = 2;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(6, 7, "9")).unwrap();
    engine.apply_edit(2, Edit::new(0, 3, "set")).unwrap();
    drop(engine);

    let (first, first_recovery) = Engine::reopen(&path).unwrap();
    let source_after_first = first.source().to_string();
    assert_eq!(first_recovery.replayed, vec![2, 3]);
    drop(first);

    let (second, second_recovery) = Engine::reopen(&path).unwrap();
    // Frames are verified against the head again; no edit is applied twice.
    assert_eq!(second_recovery.replayed, vec![2, 3]);
    assert_eq!(second.source(), source_after_first);
    assert_eq!(second.revision(), 3);
    assert!(second.compare_full().equivalent);
    second.journal().unwrap().verify_chain().unwrap();
}

#[test]
fn corrupted_complete_frame_is_rejected_not_silently_replayed() {
    let dir = temp_dir("corrupt");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap();
    drop(engine);

    // Flip a byte inside a completed frame. The frame checksum must fail.
    let mut bytes = fs::read(&path).unwrap();
    let source_pos = bytes
        .windows(7)
        .position(|window| window == b"SOURCE\t")
        .unwrap();
    let target = source_pos + 7;
    bytes[target] = if bytes[target] == b'0' { b'1' } else { b'0' };
    fs::write(&path, &bytes).unwrap();

    let error = Engine::reopen(&path).unwrap_err();
    assert!(matches!(
        error,
        EngineError::Journal(JournalError::FrameChecksumMismatch { .. })
            | EngineError::Journal(JournalError::DigestMismatch { .. })
    ));
}

#[test]
fn broken_parent_digest_chain_is_rejected() {
    let dir = temp_dir("chain");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap();
    let journal = engine.journal().unwrap();
    let head = journal.head().unwrap().clone();

    // Forge a would-be successor that claims the right parent revision but
    // carries the wrong parent digest; the chain guard must reject it.
    let mut forged = head.clone();
    forged.revision = head.revision + 1;
    forged.parent_revision = Some(head.revision);
    forged.parent_digest ^= 0xffff_ffff_ffff_ffff;
    let mut second = EditJournal::open(&path).unwrap();
    let error = second.append(forged).unwrap_err();
    assert!(matches!(error, JournalError::DigestMismatch { .. }));
    // The rejected append did not move the journal head.
    assert_eq!(second.head_revision(), Some(head.revision));
}

#[test]
fn snapshot_and_journal_prove_a_common_parent_revision() {
    let dir = temp_dir("parent");
    let journal_path = dir.join("edits.pfj");
    let snapshot_path = dir.join("state.pf");
    let mut engine = build_engine("let x = a+b*c;");
    engine.open_journal(&journal_path).unwrap();
    engine.apply_edit(1, Edit::new(8, 9, "alpha")).unwrap();
    engine.save(&snapshot_path).unwrap();
    let snapshot_text = fs::read_to_string(&snapshot_path).unwrap();

    let proof = engine
        .snapshot_shares_parent_with_journal(&snapshot_text)
        .unwrap();
    assert_eq!(proof.revision, 2);
    assert_eq!(proof.parent_revision, Some(1));
    assert_eq!(proof.grammar_identity, engine.grammar().identity());

    // The journal digest at the parent revision is independently derivable.
    let root = engine
        .journal()
        .unwrap()
        .revisions()
        .first()
        .unwrap()
        .clone();
    let expected_parent = base_digest(root.grammar_identity, root.revision, &root.source);
    assert_eq!(root.digest(), expected_parent);
    let child = engine.journal().unwrap().head().unwrap();
    assert_eq!(child.parent_digest, expected_parent);

    // A snapshot of different content cannot claim the same parent.
    let header = decode_snapshot(&snapshot_text).unwrap();
    let mut tampered = header.clone();
    tampered.source.push(';');
    let tampered_text = parseforest::forest::encode_snapshot(&tampered);
    let error = engine
        .snapshot_shares_parent_with_journal(&tampered_text)
        .unwrap_err();
    assert!(matches!(
        error,
        EngineError::Journal(_) | EngineError::Snapshot(_)
    ));
}

#[test]
fn journal_revision_digest_is_stable_and_content_addressed() {
    let grammar = 0x0123_4567_89ab_cdefu64;
    let digest_a = revision_digest(grammar, 7, "let x = 1;");
    let digest_b = revision_digest(grammar, 7, "let x = 1;");
    assert_eq!(digest_a, digest_b);
    assert_ne!(digest_a, revision_digest(grammar, 8, "let x = 1;"));
    assert_ne!(digest_a, revision_digest(grammar, 7, "let x = 2;"));
    assert_ne!(digest_a, revision_digest(grammar ^ 1, 7, "let x = 1;"));
}

#[test]
fn batch_edit_is_one_atomic_journal_revision() {
    let dir = temp_dir("batch");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("let a = 1; let b = 2; let c = 3;");
    engine.open_journal(&path).unwrap();
    let edits = vec![Edit::new(6, 7, "9"), Edit::new(18, 19, "8")];
    engine.apply_batch(1, &edits).unwrap();

    let journal = EditJournal::open(&path).unwrap();
    assert_eq!(journal.revisions().len(), 2);
    let head = journal.head().unwrap();
    assert_eq!(head.revision, 2);
    assert_eq!(head.edits.len(), 2);
    assert!(head.chart.items > 0);
    assert!(head.forest.nodes > 0);
    assert!(engine.compare_full().equivalent);

    let (restored, _) = Engine::reopen(&path).unwrap();
    assert_eq!(restored.source(), engine.source());
    assert_eq!(restored.revision(), 2);
}

#[test]
fn partial_line_torn_frame_is_truncated_without_a_corrupt_error() {
    let dir = temp_dir("partial-line");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap();
    let good_len = fs::metadata(&path).unwrap().len();

    // Append bytes that do not even form one complete frame line.
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    use std::io::Write;
    file.write_all(b"BEGIN\t").unwrap();
    drop(file);

    let (restored, recovery) = Engine::reopen(&path).unwrap();
    assert!(recovery.torn_frame_discarded);
    assert_eq!(restored.revision(), 2);
    assert_eq!(fs::metadata(&path).unwrap().len(), good_len);
}

#[test]
fn empty_source_journal_round_trips_through_reopen() {
    let dir = temp_dir("empty");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 0, "let x = 1;")).unwrap();
    drop(engine);

    let (restored, recovery) = Engine::reopen(&path).unwrap();
    assert_eq!(restored.revision(), 2);
    assert_eq!(restored.source(), "let x = 1;");
    assert!(restored.compare_full().equivalent);
    assert_eq!(recovery.replayed, vec![2]);
    restored.journal().unwrap().verify_chain().unwrap();
}

#[test]
fn reopen_rejects_a_frame_whose_source_was_tampered() {
    let dir = temp_dir("tamper");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(0, 1, "z")).unwrap();
    drop(engine);

    // Tamper with a SOURCE payload byte. The content digest must fail even if
    // the surrounding frame structure is untouched.
    let mut bytes = fs::read(&path).unwrap();
    let source_pos = bytes
        .windows(7)
        .position(|window| window == b"SOURCE\t")
        .unwrap()
        + 7;
    bytes[source_pos] = if bytes[source_pos] == b'6' {
        b'7'
    } else {
        b'6'
    };
    fs::write(&path, &bytes).unwrap();

    let error = Engine::reopen(&path).unwrap_err();
    assert!(
        matches!(
            error,
            EngineError::Journal(JournalError::DigestMismatch { .. })
                | EngineError::Journal(JournalError::FrameChecksumMismatch { .. })
        ),
        "got {error:?}"
    );
}

#[test]
fn recovered_engine_continues_with_a_properly_chained_edit() {
    let dir = temp_dir("continue");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("let x = a+b;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(8, 9, "alpha")).unwrap();
    drop(engine);

    let (mut restored, recovery) = Engine::reopen(&path).unwrap();
    assert_eq!(restored.revision(), 2);
    assert_eq!(recovery.replayed, vec![2]);
    assert!(!recovery.torn_frame_discarded);
    // A post-recovery edit must chain onto the replayed head, not restart.
    restored.apply_edit(2, Edit::new(0, 3, "var")).unwrap();
    assert_eq!(restored.revision(), 3);
    assert!(restored.compare_full().equivalent);
    drop(restored);

    let (again, second_recovery) = Engine::reopen(&path).unwrap();
    assert_eq!(again.revision(), 3);
    assert_eq!(second_recovery.replayed, vec![2, 3]);
    assert!(again.source().starts_with("var "));
    let journal = again.journal().unwrap();
    journal.verify_chain().unwrap();
    let head = journal.head().unwrap();
    assert_eq!(head.parent_revision, Some(2));
    assert_eq!(head.edits.len(), 1);
}

#[test]
fn journal_records_match_live_engine_summaries() {
    let dir = temp_dir("summaries");
    let path = dir.join("edits.pfj");
    let mut engine = build_engine("emit(1, a+b); let z = 2*3;");
    engine.open_journal(&path).unwrap();
    engine.apply_edit(1, Edit::new(5, 6, "9")).unwrap();

    let record = engine.journal().unwrap().head().unwrap().clone();
    let stats: ForestStats = engine.forest().stats();
    assert_eq!(record.forest, ForestSummary::from(stats));
    assert_eq!(record.chart, chart_summary(&engine));
    assert_eq!(record.relex, relex_record(&engine));
    assert_eq!(record.source, engine.source());
}
