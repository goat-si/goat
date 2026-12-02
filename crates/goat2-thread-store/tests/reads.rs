mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Store, StoreError, ThreadRead};

fn renames(store: &Store, t: &ThreadId, n: usize) {
    for chunk in (0..n).collect::<Vec<_>>().chunks(50) {
        let events = chunk
            .iter()
            .map(|i| renamed(&format!("title {i}")))
            .collect();
        store.append(t, events).unwrap();
    }
}

fn fold_suffix(read: &ThreadRead) -> (ThreadCard, Fold) {
    let snap = read.snapshot.as_ref().expect("snapshot");
    let mut card = snap.card.clone();
    let mut fold = snap.fold.clone();
    for line in &read.lines {
        goat2_thread_store::fold::apply(&mut card, &mut fold, line);
    }
    (card, fold)
}

#[test]
fn initial_read_of_a_short_thread_returns_every_line() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("r", "/w"))
        .unwrap();
    renames(&store, &t, 5);
    let read = store.read(&t, None).unwrap();
    assert!(read.reset.is_none() && read.snapshot.is_none());
    assert_eq!(read.lines.first().unwrap().seq, 1);
    assert_eq!(read.lines.last().unwrap().seq, 6);
    assert_eq!(read.cursor.unwrap().seq, 6);
}

#[test]
fn cursor_reads_follow_the_contract() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    let card = store
        .create_thread(Some(t.clone()), created("r", "/w"))
        .unwrap();
    renames(&store, &t, 300);
    let head = 301;
    let at = |seq| ThreadCursor {
        epoch: card.epoch.clone(),
        seq,
    };
    // At the head: nothing.
    let read = store.read(&t, Some(&at(head))).unwrap();
    assert!(read.reset.is_none() && read.lines.is_empty() && read.snapshot.is_none());
    // Exactly 128 behind: lines, no reset.
    let read = store.read(&t, Some(&at(head - 128))).unwrap();
    assert!(read.reset.is_none());
    assert_eq!(read.lines.len(), 128);
    assert_eq!(read.lines[0].seq, head - 127);
    // 129 behind: too far, snapshot instead.
    let read = store.read(&t, Some(&at(head - 129))).unwrap();
    assert_eq!(read.reset, Some(ResetReason::TooFarBehind));
    assert!(read.snapshot.is_some());
    // Past the head.
    let read = store.read(&t, Some(&at(head + 1))).unwrap();
    assert_eq!(read.reset, Some(ResetReason::InvalidCursor));
    // Another epoch.
    let other = ThreadCursor {
        epoch: Epoch::new("other"),
        seq: 3,
    };
    assert_eq!(
        store.read(&t, Some(&other)).unwrap().reset,
        Some(ResetReason::EpochChanged)
    );
    // Missing thread.
    let read = store.read(&tid("nope"), Some(&at(1))).unwrap();
    assert_eq!(read.reset, Some(ResetReason::ThreadMissing));
    assert!(read.cursor.is_none());
}

#[test]
fn a_reader_more_than_one_mebibyte_behind_gets_a_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    let card = store
        .create_thread(Some(t.clone()), created("r", "/w"))
        .unwrap();
    let text = "y".repeat(60_000);
    for i in 0..20 {
        store
            .append(&t, vec![notified(&format!("{i}{text}"))])
            .unwrap();
    }
    let at = |seq| ThreadCursor {
        epoch: card.epoch.clone(),
        seq,
    };
    let near = store.read(&t, Some(&at(21 - 15))).unwrap();
    assert!(near.reset.is_none(), "15 lines of ~60 KB are under 1 MiB");
    let far = store.read(&t, Some(&at(21 - 19))).unwrap();
    assert_eq!(far.reset, Some(ResetReason::TooFarBehind));
}

#[test]
fn snapshots_come_from_complete_checkpoints_or_the_current_state() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("r", "/w"))
        .unwrap();
    renames(&store, &t, 200);
    store.append(&t, full_run("r1", "i1", "x")).unwrap();
    store
        .append(&t, vec![input("i2", "held"), renamed("after")])
        .unwrap();
    let read = store.read(&t, None).unwrap();
    let snap = read.snapshot.as_ref().unwrap();
    assert!(snap.from_checkpoint);
    let (card, fold) = fold_suffix(&read);
    let (rcard, rfold) = replay(dir.path(), "t");
    assert!(same_card(&card, &rcard));
    assert_eq!(fold, rfold);

    // Without any checkpoint and over the limits: the current state, history via read_page.
    let u = tid("u");
    store
        .create_thread(Some(u.clone()), created("u", "/w"))
        .unwrap();
    renames(&store, &u, 200);
    let read = store.read(&u, None).unwrap();
    let snap = read.snapshot.as_ref().unwrap();
    assert!(!snap.from_checkpoint);
    assert!(read.lines.is_empty());
    assert_eq!(snap.seq, 201);
    assert_eq!(snap.fold, replay(dir.path(), "u").1);
}

#[test]
fn a_checkpoint_missing_fold_keys_is_rejected_by_the_v1_format() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let epoch;
    {
        let (store, _) = open(dir.path());
        epoch = store
            .create_thread(Some(t.clone()), created("r", "/w"))
            .unwrap()
            .epoch;
        store
            .create_thread(Some(tid("kid")), child_created("kid", "t"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", "x"),
                    started("r1", &["i1"]),
                    child_started("kid"),
                    finished("r1", RunOutcome::KnownUnknown),
                ],
            )
            .unwrap();
        renames(&store, &t, 150);
    }
    // Format v1 requires every Fold key; a checkpoint missing them is not a valid v1 line.
    let (card, _) = replay(dir.path(), "t");
    let seq = card.applied_seq + 1;
    let mut old_card = serde_json::to_value(&card).unwrap();
    old_card["appliedSeq"] = seq.into();
    let line = serde_json::json!({
        "v": 1, "seq": seq, "at": "2026-11-28T10:00:00Z", "type": "checkpoint",
        "card": old_card,
        "fold": { "activeRunId": null, "queuedInputs": [], "openRequests": [], "counters": {"inputs": 0, "runs": 0, "items": 0} }
    });
    let mut bytes = serde_json::to_vec(&line).unwrap();
    bytes.push(b'\n');
    append_raw(dir.path(), "t", &bytes);
    let _ = epoch;
    let (store, _) = open(dir.path());
    assert!(matches!(
        store.read(&t, None),
        Err(StoreError::CorruptLog { .. })
    ));
    assert!(matches!(
        store.append(&t, vec![renamed("x")]),
        Err(StoreError::CorruptLog { .. })
    ));
    assert!(store.read_raw(&t, seq - 1, 5).unwrap()[0].contains("\"checkpoint\""));
}

#[test]
fn pages_walk_back_to_the_first_line() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("p", "/w"))
        .unwrap();
    renames(&store, &t, 299);
    let mut before = 301;
    let mut seen = Vec::new();
    loop {
        let page = store.read_page(&t, before, 100).unwrap();
        let seqs: Vec<u64> = page.lines.iter().map(|l| l.seq).collect();
        assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1));
        seen.splice(0..0, seqs.iter().copied());
        before = seqs[0];
        if !page.has_more {
            break;
        }
    }
    assert_eq!(seen, (1..=300).collect::<Vec<_>>());
    assert!(matches!(
        store.read_page(&t, 10, 0),
        Err(StoreError::InvalidLimit(0))
    ));
    assert!(matches!(
        store.read_page(&t, 10, 513),
        Err(StoreError::InvalidLimit(513))
    ));
    assert!(matches!(
        store.read_page(&t, 302, 10),
        Err(StoreError::InvalidCursor(_))
    ));
}

#[test]
fn a_page_stops_at_one_mebibyte() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("p", "/w"))
        .unwrap();
    let text = "z".repeat(60_000);
    for _ in 0..30 {
        store.append(&t, vec![notified(&text)]).unwrap();
    }
    let page = store.read_page(&t, 32, 100).unwrap();
    assert!(
        page.lines.len() < 30 && page.lines.len() >= 15,
        "{}",
        page.lines.len()
    );
    assert!(page.has_more);
}

#[test]
fn subscriptions_replay_then_go_live_without_a_gap() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    renames(&store, &t, 3);
    let (read, rx) = store.subscribe_thread(&t, None).unwrap();
    assert_eq!(read.lines.last().unwrap().seq, 4);
    store.append(&t, vec![renamed("live")]).unwrap();
    let update = rx.try_recv().unwrap();
    assert_eq!(update.lines[0].seq, 5);
}

#[test]
fn an_overflowing_subscriber_is_dropped_and_resumes_from_its_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    let card = store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let (_, rx) = store.subscribe_thread(&t, None).unwrap();
    for i in 0..1100 {
        store.append(&t, vec![renamed(&format!("{i}"))]).unwrap();
    }
    let got: Vec<u64> = rx
        .iter()
        .flat_map(|u| u.lines.into_iter().map(|l| l.seq))
        .collect();
    assert_eq!(got.len(), 1024, "channel closes after it fills");
    let last = *got.last().unwrap();
    let cursor = ThreadCursor {
        epoch: card.epoch.clone(),
        seq: last,
    };
    let (resumed, _rx) = store.subscribe_thread(&t, Some(&cursor)).unwrap();
    assert!(resumed.reset.is_none());
    assert_eq!(resumed.lines.first().unwrap().seq, last + 1);
    assert_eq!(resumed.lines.last().unwrap().seq, 1101);
}

#[test]
fn a_page_of_only_skipped_lines_still_moves_the_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("k", "/w"))
            .unwrap();
        store.append(&t, vec![renamed("before")]).unwrap();
    }
    // seq 3..=12: event types this build does not know.
    let raw: String = (3..=12)
        .map(|seq| {
            format!("{{\"v\":1,\"seq\":{seq},\"at\":\"2026-11-28T10:00:00Z\",\"type\":\"future.event\"}}\n")
        })
        .collect();
    append_raw(dir.path(), "t", raw.as_bytes());
    let (store, _) = open(dir.path());
    let page = store.read_page(&t, 13, 5).unwrap();
    assert!(page.lines.is_empty());
    assert!(page.has_more);
    assert_eq!(page.first_seq, Some(8));
    let page = store.read_page(&t, 8, 10).unwrap();
    assert_eq!(page.first_seq, Some(1));
    assert!(!page.has_more);
    assert_eq!(
        page.lines.iter().map(|l| l.seq).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[test]
fn a_log_replaced_outside_the_store_reads_as_corrupt_not_io() {
    // Lane E: a test removed goat.jsonl and wrote its old bytes back while the store kept
    // appending through its open file, so the store's length ran past the new file's end and
    // reads failed with a bare Io(UnexpectedEof). Name it instead.
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("c");
    store
        .create_thread(Some(t.clone()), created("c", "/w"))
        .unwrap();
    store.append(&t, vec![input("i1", "x")]).unwrap();
    let log = log_path(dir.path(), "c");
    let saved = std::fs::read(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    store.append(&t, vec![input("i2", "y")]).unwrap();
    std::fs::write(&log, saved).unwrap();
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    let shorter = |out: &std::result::Result<_, StoreError>| match out {
        Err(StoreError::CorruptLog { detail, .. }) => {
            detail.contains("shorter than the store wrote")
        }
        _ => false,
    };
    let page = store.read_page(&t, head + 1, 512).map(|_| ());
    assert!(shorter(&page), "{page:?}");
    let read = store.read(&t, None).map(|_| ());
    assert!(shorter(&read), "{read:?}");
    let raw = store.read_raw(&t, 0, 10).map(|_| ());
    assert!(shorter(&raw), "{raw:?}");
}

#[test]
fn delete_thread_seq_answers_the_removal_card_seq() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("d", "/w"))
        .unwrap();
    let card = store.append(&t, vec![renamed("x")]).unwrap().card;
    let (seq, result) = store.delete_thread_seq(&t);
    result.unwrap();
    assert!(seq.unwrap() > card.card_seq);
    assert!(matches!(store.card(&t), Ok(None)));
    // Nothing to delete: no removal, the error says so.
    let (seq, result) = store.delete_thread_seq(&t);
    assert_eq!(seq, None);
    assert!(matches!(result, Err(StoreError::ThreadMissing(_))));
}

#[test]
fn a_thread_whose_log_was_replaced_stops_taking_appends() {
    // Review LOW on 0bc245e: after a read finds goat.jsonl shorter than the store wrote, the
    // store must not keep appending through its handle to the removed file (those lines would be
    // lost at the next start). The thread is corrupt until the store is reopened.
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("c");
    store
        .create_thread(Some(t.clone()), created("c", "/w"))
        .unwrap();
    store.append(&t, vec![input("i1", "x")]).unwrap();
    let log = log_path(dir.path(), "c");
    let saved = std::fs::read(&log).unwrap();
    let (_, live) = store.subscribe_thread(&t, None).unwrap();
    std::fs::remove_file(&log).unwrap();
    store.append(&t, vec![input("i2", "y")]).unwrap();
    std::fs::write(&log, &saved).unwrap();
    assert!(store.read(&t, None).is_err());
    // The live reader is disconnected rather than left on a stream that went quiet.
    while live.try_recv().is_ok() {}
    assert!(
        matches!(
            live.recv_timeout(std::time::Duration::from_millis(500)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ),
        "subscriber still connected"
    );
    let out = store.append(&t, vec![input("i3", "z")]);
    assert!(matches!(out, Err(StoreError::CorruptLog { .. })), "{out:?}");
    assert_eq!(
        std::fs::read(&log).unwrap(),
        saved,
        "nothing written anywhere"
    );
    // A restart reads the file as it is: the two lines in it, nothing the old handle wrote.
    drop(store);
    let (store, _) = open(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.applied_seq, 2);
    store.append(&t, vec![input("i4", "w")]).unwrap();
}

#[test]
fn read_raw_reports_a_shortened_log_of_an_unsupported_thread() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("u");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("u", "/w"))
            .unwrap();
        store.append(&t, vec![input("i1", "x")]).unwrap();
    }
    append_raw(
        dir.path(),
        "u",
        br#"{"v":2,"seq":3,"at":"2026-11-28T10:00:00Z","type":"thread.changed"}
"#,
    );
    let (store, _) = open(dir.path());
    // First touch checks the tail: the thread is unsupported from seq 3 on.
    assert!(matches!(
        store.read(&t, None),
        Err(StoreError::UnsupportedEvent { .. })
    ));
    assert_eq!(store.read_raw(&t, 0, 10).unwrap().len(), 3);
    let log = log_path(dir.path(), "u");
    let bytes = std::fs::read(&log).unwrap();
    let cut = bytes[..bytes.len() - 1]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap()
        + 1;
    std::fs::write(&log, &bytes[..cut]).unwrap();
    let raw = store.read_raw(&t, 0, 10);
    assert!(
        matches!(&raw, Err(StoreError::CorruptLog { detail, .. }) if detail.contains("shorter than the store wrote")),
        "{raw:?}"
    );
}

#[test]
fn read_page_quarantines_the_thread_it_read() {
    // The page read reports the replaced log and stops appends on that thread (the same slot,
    // looked up once, so a thread recreated under the id in between is never marked).
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("p");
    store
        .create_thread(Some(t.clone()), created("p", "/w"))
        .unwrap();
    store.append(&t, vec![input("i1", "x")]).unwrap();
    let log = log_path(dir.path(), "p");
    let saved = std::fs::read(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    store.append(&t, vec![input("i2", "y")]).unwrap();
    std::fs::write(&log, &saved).unwrap();
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    assert!(matches!(
        store.read_page(&t, head + 1, 10),
        Err(StoreError::CorruptLog { .. })
    ));
    assert!(matches!(
        store.append(&t, vec![input("i3", "z")]),
        Err(StoreError::CorruptLog { .. })
    ));
}

#[test]
fn read_page_sized_reports_exact_raw_jsonl_bytes_across_hot_and_compacted_segments() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(
        dir.path(),
        goat2_thread_store::StoreOptions {
            fsync: false,
            compact_bytes: 2 * 1024,
            ..goat2_thread_store::StoreOptions::default()
        },
    )
    .unwrap();
    let t = tid("sized");
    store
        .create_thread(Some(t.clone()), created("sized", "/w"))
        .unwrap();
    for n in 0..8 {
        let run = format!("r{n}");
        let inp = format!("i{n}");
        store
            .append(
                &t,
                vec![
                    input(&inp, &"x".repeat(400)),
                    started(&run, &[&inp]),
                    finished(&run, RunOutcome::Completed),
                ],
            )
            .unwrap();
    }
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    // Wait briefly for background compaction if it kicked off, or verify regardless of segment count.
    let mut all_lines = Vec::new();
    let mut all_bytes = Vec::new();
    let mut before = head + 1;
    loop {
        let page = store.read_page_sized(&t, before, 7).unwrap();
        assert_eq!(page.lines.len(), page.line_bytes.len());
        for (line, &raw_bytes) in page.lines.iter().zip(page.line_bytes.iter()) {
            let reencoded = serde_json::to_vec(line).unwrap().len() + 1;
            assert_eq!(
                raw_bytes, reencoded,
                "seq {} raw byte length mismatch",
                line.seq
            );
        }
        all_lines.push(page.lines);
        all_bytes.push(page.line_bytes);
        if !page.has_more {
            break;
        }
        before = page.first_seq.unwrap();
    }
    let flat_seqs: Vec<u64> = all_lines
        .into_iter()
        .rev()
        .flatten()
        .map(|l| l.seq)
        .collect();
    let flat_bytes: Vec<usize> = all_bytes.into_iter().rev().flatten().collect();
    assert_eq!(flat_seqs, (1..=head).collect::<Vec<_>>());
    assert_eq!(flat_bytes.len(), head as usize);
}
