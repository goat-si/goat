//! Compaction off the append path: with a background compactor started, `append` decides the
//! compaction under the thread lock and returns; the segment is written and the hot file swapped
//! by the store's compaction worker. A queued compaction never holds up a delete or a recovery
//! check of its thread.

mod common;

use common::*;
use goat2_thread_store::{Faults, Store, StoreOptions, testing};
use std::path::Path;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Barrier};
use std::time::Duration;

fn open_background(dir: &Path) -> Arc<Store> {
    let store = Arc::new(
        Store::open(
            dir,
            StoreOptions {
                // Every run's checkpoint is a compaction cut.
                compact_bytes: 1,
                faults: Faults::default(),
                ..Default::default()
            },
        )
        .unwrap()
        .0,
    );
    assert!(store.start_background_compaction());
    assert!(
        !store.start_background_compaction(),
        "one compaction worker per store"
    );
    store
}

fn segment_count(dir: &Path, name: &str) -> usize {
    std::fs::read_dir(dir.join("threads").join(name))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".jsonl.zst")
        })
        .count()
}

/// Every raw line of thread `t`, sealed segments first.
fn raw_all(store: &Store, t: &goat2_thread_store::contract::ThreadId) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let batch = store.read_raw(t, out.len() as u64, 64).unwrap();
        if batch.is_empty() {
            return out;
        }
        out.extend(batch);
    }
}

/// Runs `f` on its own thread; `Ok` when it finished within `limit`.
fn finishes_within<T: Send + 'static>(
    limit: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RecvTimeoutError> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit)
}

#[test]
fn append_returns_while_its_compaction_runs_on_the_worker() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_background(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store.append(&t, full_run("r0", "i0", "warm")).unwrap();
    store.wait_for_compactions();
    let before = segment_count(dir.path(), "t");

    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    let appended = {
        let (store, t) = (store.clone(), t.clone());
        finishes_within(Duration::from_secs(10), move || {
            store
                .append(&t, full_run("r1", "i1", "go"))
                .map(|a| a.card.applied_seq)
        })
    };
    // The compaction this append planned is paused right before its segment write.
    reached.wait();
    testing::pause_compactions(&store, None);
    let outcome = appended;
    release.wait();
    let seq = outcome
        .expect("append must return while its compaction is still paused")
        .unwrap();

    store.wait_for_compactions();
    assert!(
        segment_count(dir.path(), "t") > before,
        "the worker sealed the history"
    );
    // Every line is still readable in order after the background swap.
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.applied_seq, seq);
    assert_eq!(raw_all(&store, &t).len() as u64, seq);
}

#[test]
fn a_queued_compaction_never_holds_up_a_delete_of_its_thread() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_background(dir.path());
    for name in ["busy", "gone"] {
        store
            .create_thread(Some(tid(name)), created(name, "/w"))
            .unwrap();
    }
    // The worker is held inside the compaction of "busy" ...
    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    // (On its own thread: without a worker the append itself would wait on the barrier.)
    let busy = {
        let store = store.clone();
        std::thread::spawn(move || store.append(&tid("busy"), full_run("r1", "i1", "go")))
    };
    reached.wait();
    testing::pause_compactions(&store, None);
    // ... so the compaction "gone" plans waits in the queue.
    store
        .append(&tid("gone"), full_run("r1", "i1", "go"))
        .unwrap();
    assert_eq!(testing::queued_compactions(&store), 1);
    let deleted = {
        let store = store.clone();
        finishes_within(Duration::from_secs(5), move || {
            store.delete_thread(&tid("gone"))
        })
    };
    release.wait();
    deleted
        .expect("the delete takes the queued compaction back instead of waiting for the worker")
        .unwrap();
    store.wait_for_compactions();
    assert_eq!(testing::queued_compactions(&store), 0);
    busy.join().unwrap().unwrap();
    assert!(!dir.path().join("threads").join("gone").exists());
    assert!(segment_count(dir.path(), "busy") >= 1);
}

#[test]
fn a_queued_compaction_never_blocks_a_recovery_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_background(dir.path());
    for name in ["busy", "t"] {
        store
            .create_thread(Some(tid(name)), created(name, "/w"))
            .unwrap();
    }
    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    // (On its own thread: without a worker the append itself would wait on the barrier.)
    let busy = {
        let store = store.clone();
        std::thread::spawn(move || store.append(&tid("busy"), full_run("r1", "i1", "go")))
    };
    reached.wait();
    testing::pause_compactions(&store, None);
    store.append(&tid("t"), full_run("r1", "i1", "go")).unwrap();
    // The compaction of "t" is only queued: a recovery check takes it back and succeeds.
    let boundary = store.recovery_boundary(&tid("t"));
    release.wait();
    let boundary = boundary.expect("recovery boundary with only a queued compaction");
    assert_eq!(
        boundary.seq,
        store.card(&tid("t")).unwrap().unwrap().applied_seq
    );
    busy.join().unwrap().unwrap();
    store.wait_for_compactions();
}

#[test]
fn a_store_without_a_worker_still_compacts_inline() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        dir.path(),
        StoreOptions {
            compact_bytes: 1,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store.append(&t, full_run("r1", "i1", "go")).unwrap();
    store.append(&t, full_run("r2", "i2", "go")).unwrap();
    assert!(segment_count(dir.path(), "t") >= 1);
    assert_eq!(testing::queued_compactions(&store), 0);
}

#[test]
fn dropping_the_store_ends_the_worker_and_releases_the_data_folder() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open_background(dir.path());
        let t = tid("t");
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
        for n in 0..4 {
            store
                .append(&t, full_run(&format!("r{n}"), &format!("i{n}"), "go"))
                .unwrap();
        }
    }
    // The worker holds no strong reference while idle: the lock is free for a reopen.
    let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    let t = tid("t");
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(raw_all(&store, &t).len() as u64, card.applied_seq);
}
