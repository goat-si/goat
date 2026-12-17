//! Store-level recovery: lazy creation, snapshot checks, tail replay, interrupted compaction and torn
//! journal tails, all through FileBoardStore.

mod common;

use std::fs;

use common::*;
use goat2_board::error::ReadOnlyReason;
use goat2_board::store::BoardStore;
use goat2_board::{AuthenticatedPrincipal, BoardError};
use goat2_contracts::{BoardId, BoardPlanUpdateInput, ThreadId};

fn board_dir(f: &Fixture) -> std::path::PathBuf {
    f.dir.path().join("thr_owner/board")
}

#[test]
fn f16_opening_a_store_over_historical_threads_creates_no_board_folders() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..1_134 {
        fs::create_dir_all(dir.path().join(format!("thr_{i:04}"))).unwrap();
    }
    let clock = std::sync::Arc::new(goat2_board::FixedClock::new(T0));
    let store = open_store(dir.path(), &clock);
    for i in (0..1_134).step_by(97) {
        let board = BoardId::for_owner(&ThreadId::new(format!("thr_{i:04}")));
        assert_eq!(store.summary(&board).unwrap(), None);
        assert_eq!(
            store
                .read(
                    &AuthenticatedPrincipal::Person,
                    &goat2_contracts::BoardReadInput {
                        tail: None,
                        seqs: vec![],
                        channel: None,
                        compact: false,
                        board_id: board,
                        after_seq: None,
                        epoch: None,
                        limit: None,
                        query: None
                    }
                )
                .unwrap_err(),
            BoardError::NotFound
        );
    }
    let boards = fs::read_dir(dir.path())
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().path().join("board").exists())
        .count();
    assert_eq!(boards, 0);
}

#[test]
fn f16_snapshot_lagging_the_journal_is_caught_up_by_tail_replay() {
    let mut f = fixture();
    let (worker, member) = f.child("thr_worker");
    let mut input = f.input(goat2_contracts::BoardEventKind::Instruction, "first", "r0");
    input.to = vec![member.member_id.clone()];
    f.post_input(&AuthenticatedPrincipal::Person, input)
        .unwrap();
    f.store.flush().unwrap();
    let stale = fs::read(board_dir(&f).join("state.json")).unwrap();
    for i in 0..300 {
        f.post(
            &AuthenticatedPrincipal::Person,
            "more",
            &format!("r{}", i + 1),
        )
        .unwrap();
    }
    let joiner = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_late"));
    f.store
        .join(
            &joiner,
            &goat2_contracts::BoardJoinInput {
                alias: None,
                channels: vec![],
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    let before = f.read_all(&AuthenticatedPrincipal::Person);
    // Simulate a crash after the journal moved on but before a snapshot: put the old snapshot back.
    drop(std::mem::replace(
        &mut f.store,
        open_store(&f.dir.path().join("elsewhere"), &f.clock),
    ));
    fs::write(board_dir(&f).join("state.json"), stale).unwrap();
    f.store = open_store(f.dir.path(), &f.clock);
    let after = f.read_all(&AuthenticatedPrincipal::Person);
    assert_eq!(after.high_water, before.high_water);
    assert_eq!(after.events, before.events);
    assert!(
        f.read_all(&joiner)
            .events
            .iter()
            .all(|e| e.seq >= after.high_water)
    );
    assert!(
        f.post(&AuthenticatedPrincipal::Person, "more", "r7")
            .unwrap()
            .result
            .replayed
    );
    assert_eq!(f.read_all(&worker).high_water, before.high_water);
}

#[test]
fn f16_tampered_or_future_snapshot_opens_read_only_without_rewriting() {
    for (label, edit) in [
        ("digest", r#""highWater":1"# as &str),
        ("future", r#""v":2"#),
    ] {
        let mut f = fixture();
        f.post(&AuthenticatedPrincipal::Person, "kept", "k")
            .unwrap();
        f.store.flush().unwrap();
        let path = board_dir(&f).join("state.json");
        let text = fs::read_to_string(&path).unwrap();
        let changed = if label == "digest" {
            text.replace(r#""highWater":2"#, edit)
        } else {
            text.replacen(r#""v":1"#, edit, 1)
        };
        assert_ne!(changed, text, "{label}");
        fs::write(&path, &changed).unwrap();
        let journal_before = fs::read(board_dir(&f).join("board.jsonl")).unwrap();
        f.reopen();
        let summary = f.store.summary(&f.board).unwrap().unwrap();
        assert!(summary.read_only, "{label}");
        let error = f
            .post(&AuthenticatedPrincipal::Person, "x", "y")
            .unwrap_err();
        let expected = if label == "digest" {
            ReadOnlyReason::SnapshotCorrupt
        } else {
            ReadOnlyReason::FutureFormat
        };
        assert_eq!(error, BoardError::ReadOnly(expected), "{label}");
        assert_eq!(fs::read_to_string(&path).unwrap(), changed);
        assert_eq!(
            fs::read(board_dir(&f).join("board.jsonl")).unwrap(),
            journal_before
        );
        assert!(
            f.read_all(&AuthenticatedPrincipal::Person)
                .events
                .iter()
                .any(|e| e.text == "kept")
        );
    }
}

#[test]
fn f16_plan_file_lagging_the_journal_is_rewritten() {
    let mut f = fixture();
    let plan = f
        .store
        .plan_update(
            &AuthenticatedPrincipal::Person,
            &BoardPlanUpdateInput {
                board_id: f.board.clone(),
                expected_revision: 0,
                goal: None,
                outcomes: vec![goat2_contracts::BoardOutcome {
                    channel: None,
                    members: vec![],
                    id: "o1".into(),
                    text: "Done.".into(),
                }],
            },
        )
        .unwrap()
        .plan;
    let path = board_dir(&f).join("plan.json");
    fs::remove_file(&path).unwrap();
    f.reopen();
    f.store.summary(&f.board).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(r#""revision":1"#), "{text}");
    assert_eq!(
        f.store.summary(&f.board).unwrap().unwrap().plan_revision,
        plan.revision
    );
}

#[test]
fn f05_torn_tail_written_by_a_crash_is_cut_and_the_board_keeps_working() {
    let mut f = fixture();
    f.post(&AuthenticatedPrincipal::Person, "whole", "w")
        .unwrap();
    drop(std::mem::replace(
        &mut f.store,
        open_store(&f.dir.path().join("elsewhere"), &f.clock),
    ));
    let journal = board_dir(&f).join("board.jsonl");
    let mut bytes = fs::read(&journal).unwrap();
    bytes.extend_from_slice(br#"{"v":1,"pos":4,"kind":"event","seq":3,"#);
    fs::write(&journal, &bytes).unwrap();
    f.store = open_store(f.dir.path(), &f.clock);
    let read = f.read_all(&AuthenticatedPrincipal::Person);
    assert_eq!(read.events.last().unwrap().text, "whole");
    assert!(!f.store.summary(&f.board).unwrap().unwrap().read_only);
    let next = f
        .post(&AuthenticatedPrincipal::Person, "after repair", "a")
        .unwrap();
    assert_eq!(next.result.event.seq, 3);
    let torn = fs::read_dir(board_dir(&f))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("board.jsonl.torn-")
        })
        .count();
    assert_eq!(torn, 1);
}

#[test]
fn f05_corrupt_complete_line_in_the_middle_opens_read_only_untouched() {
    let mut f = fixture();
    f.post(&AuthenticatedPrincipal::Person, "one", "1").unwrap();
    f.post(&AuthenticatedPrincipal::Person, "two", "2").unwrap();
    drop(std::mem::replace(
        &mut f.store,
        open_store(&f.dir.path().join("elsewhere"), &f.clock),
    ));
    fs::remove_file(board_dir(&f).join("state.json")).unwrap();
    let journal = board_dir(&f).join("board.jsonl");
    let text = fs::read_to_string(&journal).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines[2] = "not json";
    let damaged = format!("{}\n", lines.join("\n"));
    fs::write(&journal, &damaged).unwrap();
    f.store = open_store(f.dir.path(), &f.clock);
    assert!(f.store.summary(&f.board).unwrap().unwrap().read_only);
    assert!(matches!(
        f.post(&AuthenticatedPrincipal::Person, "x", "x")
            .unwrap_err(),
        BoardError::ReadOnly(ReadOnlyReason::CorruptJournal { .. })
    ));
    assert_eq!(fs::read_to_string(&journal).unwrap(), damaged);
}

#[test]
fn f09_interrupted_compaction_rolls_forward_or_back() {
    for committed in [false, true] {
        let mut f = fixture();
        for i in 0..12 {
            f.post(&AuthenticatedPrincipal::Person, "e", &format!("e{i}"))
                .unwrap();
        }
        let before = f.read_all(&AuthenticatedPrincipal::Person);
        f.store.compact(&f.board, 4).unwrap();
        let after = f.read_all(&AuthenticatedPrincipal::Person);
        drop(std::mem::replace(
            &mut f.store,
            open_store(&f.dir.path().join("elsewhere"), &f.clock),
        ));
        let dir = board_dir(&f);
        if committed {
            // Crash after the snapshot named the new journal but before the swap: put the new journal
            // back under .next and an old one in place; open must finish the swap.
            fs::rename(dir.join("board.jsonl"), dir.join("board.jsonl.next")).unwrap();
            fs::write(dir.join("board.jsonl"), b"{\"v\":1,\"kind\":\"header\",\"journalId\":\"old\",\"epoch\":\"e\",\"basePos\":1,\"retainedFromSeq\":1}\n").unwrap();
        } else {
            // Crash before the snapshot: a stray .next must be discarded.
            fs::write(dir.join("board.jsonl.next"), b"{\"v\":1,\"kind\":\"header\",\"journalId\":\"stray\",\"epoch\":\"e\",\"basePos\":1,\"retainedFromSeq\":1}\n").unwrap();
        }
        f.store = open_store(f.dir.path(), &f.clock);
        let reopened = f.read_all(&AuthenticatedPrincipal::Person);
        assert_eq!(reopened.events, after.events, "committed={committed}");
        assert_eq!(reopened.retained_from_seq, 10);
        assert_eq!(reopened.high_water, before.high_water);
        assert!(!dir.join("board.jsonl.next").exists());
        assert!(!f.store.summary(&f.board).unwrap().unwrap().read_only);
        let next = f.post(&AuthenticatedPrincipal::Person, "on", "on").unwrap();
        assert_eq!(next.result.event.seq, before.high_water + 1);
    }
}

#[test]
fn second_store_on_the_same_board_is_busy() {
    let f = fixture();
    let other = open_store(f.dir.path(), &f.clock);
    assert_eq!(other.summary(&f.board).unwrap_err(), BoardError::Busy);
}

#[test]
fn f09_compaction_that_fails_at_its_commit_point_leaves_the_board_unchanged() {
    let mut f = fixture();
    for i in 0..12 {
        f.post(&AuthenticatedPrincipal::Person, "e", &format!("e{i}"))
            .unwrap();
    }
    let before = f.read_all(&AuthenticatedPrincipal::Person);
    // The snapshot's temporary file cannot be created: the commit point fails.
    let blocker = board_dir(&f).join("state.json.next");
    fs::create_dir(&blocker).unwrap();
    assert!(f.store.compact(&f.board, 4).is_err());
    fs::remove_dir(&blocker).unwrap();
    assert!(!board_dir(&f).join("board.jsonl.next").exists());
    let next = f
        .post(&AuthenticatedPrincipal::Person, "after", "after")
        .unwrap();
    assert_eq!(next.result.event.seq, before.high_water + 1);
    f.reopen();
    let reopened = f.read_all(&AuthenticatedPrincipal::Person);
    assert!(!f.store.summary(&f.board).unwrap().unwrap().read_only);
    assert_eq!(reopened.retained_from_seq, 1);
    assert_eq!(reopened.high_water, before.high_water + 1);
    let seqs: Vec<u64> = reopened.events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=before.high_water + 1).collect::<Vec<_>>());
}

#[test]
fn f16_unreadable_snapshot_beside_a_pending_swap_keeps_both_journals_read_only() {
    let mut f = fixture();
    for i in 0..6 {
        f.post(&AuthenticatedPrincipal::Person, "e", &format!("e{i}"))
            .unwrap();
    }
    f.store.flush().unwrap();
    drop(std::mem::replace(
        &mut f.store,
        open_store(&f.dir.path().join("elsewhere"), &f.clock),
    ));
    let dir = board_dir(&f);
    let candidate = b"{\"v\":1,\"kind\":\"header\",\"journalId\":\"candidate\",\"epoch\":\"e\",\"basePos\":1,\"retainedFromSeq\":1}\n";
    fs::write(dir.join("board.jsonl.next"), candidate).unwrap();
    let snapshot = fs::read_to_string(dir.join("state.json")).unwrap();
    fs::write(
        dir.join("state.json"),
        snapshot.replacen("\"v\":1", "\"v\":2", 1),
    )
    .unwrap();
    let journal = fs::read(dir.join("board.jsonl")).unwrap();
    f.store = open_store(f.dir.path(), &f.clock);
    assert!(f.store.summary(&f.board).unwrap().unwrap().read_only);
    assert_eq!(fs::read(dir.join("board.jsonl.next")).unwrap(), candidate);
    assert_eq!(fs::read(dir.join("board.jsonl")).unwrap(), journal);
    assert!(f.post(&AuthenticatedPrincipal::Person, "x", "x").is_err());
}

#[test]
fn periodic_snapshot_failure_never_fails_a_committed_post() {
    let mut f = fixture();
    let blocker = board_dir(&f).join("state.json.next");
    fs::create_dir(&blocker).unwrap();
    for i in 0..300 {
        f.post(&AuthenticatedPrincipal::Person, "e", &format!("e{i}"))
            .unwrap();
    }
    fs::remove_dir(&blocker).unwrap();
    f.reopen();
    assert_eq!(f.read_all(&AuthenticatedPrincipal::Person).high_water, 301);
}
