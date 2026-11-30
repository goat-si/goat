mod common;

use common::*;
use goat2_thread_store::contract::ThreadCursor;

#[test]
fn recovery_scan_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let lower = store.recovery_boundary(&id).unwrap();
    store.append(&id, vec![renamed("b")]).unwrap();
    drop(store);

    let (store, _) = open(dir.path());
    let (upper, lines) = store.recovery_scan(&id, &lower).unwrap();
    assert_eq!(upper.seq, lower.seq + 1);
    assert_eq!(upper.epoch, lower.epoch);
    assert_eq!(lines.len(), 1);
}

#[test]
fn fresh_boundary_accepts_large_history_but_recovery_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    store
        .append(&id, (0..513).map(|_| renamed("b")).collect())
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    assert!(store.recovery_scan(&id, &boundary).is_err());
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("c")])
        .unwrap();
}

#[test]
fn checked_append_survives_compaction_and_concurrent_swap() {
    use goat2_thread_store::{Store, StoreOptions, testing};
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(
        Store::open(
            dir.path(),
            StoreOptions {
                compact_bytes: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .0,
    );
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    let reached = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    let worker = {
        let store = store.clone();
        let id = id.clone();
        std::thread::spawn(move || store.append(&id, full_run("r", "i", "text")).unwrap())
    };
    reached.wait();
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("during")])
        .unwrap();
    release.wait();
    worker.join().unwrap();
    testing::pause_compactions(&store, None);
    let compacted_boundary = store.recovery_boundary(&id).unwrap();
    assert!(store.recovery_scan(&id, &compacted_boundary).is_err());
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("after")])
        .unwrap();
    assert_eq!(store.card(&id).unwrap().unwrap().title, "after");
}

#[test]
fn checked_decision_uses_current_card_and_serializes_writers() {
    use std::sync::{Arc, mpsc};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let store = Arc::new(store);
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    store.append(&id, vec![renamed("intervening")]).unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let deciding_store = store.clone();
    let deciding_id = id.clone();
    let decision = std::thread::spawn(move || {
        deciding_store
            .append_recovery_decided(&deciding_id, &boundary, |card| {
                assert_eq!(card.title, "intervening");
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                vec![renamed("decided")]
            })
            .unwrap()
            .unwrap()
    });
    entered_rx.recv().unwrap();
    let writing_store = store.clone();
    let writing_id = id.clone();
    let writer = std::thread::spawn(move || {
        writing_store
            .append(&writing_id, vec![renamed("after")])
            .unwrap()
    });
    release_tx.send(()).unwrap();
    let decided = decision.join().unwrap();
    let after = writer.join().unwrap();
    assert_eq!(after.lines[0].seq, decided.lines[0].seq + 1);
    assert_eq!(store.card(&id).unwrap().unwrap().title, "after");
}

#[test]
fn checked_decision_refuses_recreation_before_calling_builder() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    store.delete_thread(&id).unwrap();
    store
        .create_thread(Some(id.clone()), created("new", "/w"))
        .unwrap();
    let result = store.append_recovery_decided(&id, &boundary, |_| panic!("stale decision ran"));
    assert!(result.is_err());
    assert_eq!(store.card(&id).unwrap().unwrap().title, "new");
}

#[test]
fn recovery_checked_bounds_and_recreated_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let lower = store.recovery_boundary(&id).unwrap();
    assert!(store.recovery_scan(&id, &lower).unwrap().1.is_empty());
    store.append(&id, vec![renamed("b")]).unwrap();
    let appended = store
        .append_recovery_checked(&id, &lower, vec![renamed("c")])
        .unwrap();
    assert_eq!(appended.lines[0].seq, lower.seq + 2);
    let (upper, lines) = store.recovery_scan(&id, &lower).unwrap();
    assert_eq!(upper.seq, lower.seq + 2);
    assert_eq!(lines.len(), 2);
    let future = ThreadCursor {
        epoch: lower.epoch.clone(),
        seq: upper.seq + 1,
    };
    assert!(store.recovery_scan(&id, &future).is_err());
    store.delete_thread(&id).unwrap();
    store
        .create_thread(Some(id.clone()), created("new", "/w"))
        .unwrap();
    assert!(
        store
            .append_recovery_checked(&id, &lower, vec![renamed("bad")])
            .is_err()
    );
}

#[test]
fn recovery_checked_refuses_replaced_log() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    let path = dir.path().join("threads/t/goat.jsonl");
    let bytes = std::fs::read(&path).unwrap();
    let replacement = dir.path().join("replacement");
    std::fs::write(&replacement, bytes).unwrap();
    std::fs::rename(replacement, path).unwrap();
    assert!(
        store
            .append_recovery_checked(&id, &boundary, vec![renamed("bad")])
            .is_err()
    );
}

#[test]
fn recovery_checked_owner_retained_by_pending_writer() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};
    use std::sync::{Arc, mpsc};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let store = Arc::new(store);
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    let (release, wait) = mpsc::channel();
    let worker_store = store.clone();
    let worker = std::thread::spawn(move || {
        wait.recv().unwrap();
        worker_store
            .append_recovery_checked(&id, &boundary, vec![renamed("b")])
            .unwrap();
    });
    drop(store);
    assert!(matches!(
        Store::open(dir.path(), StoreOptions::default()),
        Err(StoreError::Locked)
    ));
    release.send(()).unwrap();
    worker.join().unwrap();
    assert!(Store::open(dir.path(), StoreOptions::default()).is_ok());
}

#[test]
fn recovery_checked_refuses_gap_and_invalid_utf8() {
    for invalid_utf8 in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let id = tid("t");
        store
            .create_thread(Some(id.clone()), created("a", "/w"))
            .unwrap();
        let boundary = store.recovery_boundary(&id).unwrap();
        let path = dir.path().join("threads/t/goat.jsonl");
        let mut bytes = std::fs::read(&path).unwrap();
        if invalid_utf8 {
            let pos = bytes.iter().position(|&b| b == b'a').unwrap();
            bytes[pos] = 0xff;
        } else {
            let pos = bytes.windows(7).position(|w| w == b"\"seq\":1").unwrap();
            bytes[pos + 6] = b'9';
        }
        std::fs::write(path, bytes).unwrap();
        assert!(store.recovery_scan(&id, &boundary).is_err());
        assert!(
            store
                .append_recovery_checked(&id, &boundary, vec![renamed("bad")])
                .is_err()
        );
    }
}
