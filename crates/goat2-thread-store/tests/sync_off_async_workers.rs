//! L3 (P1-1): a log sync blocked at its barrier never parks a Tokio worker. Two appends held inside
//! the sync barrier on a 2-worker runtime would park both workers if they blocked there; another task
//! on the same runtime must still run. Released, both appends return synced, in order.

mod common;

use common::*;
use goat2_thread_store::testing;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn a_held_log_sync_leaves_the_async_workers_free() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open(dir.path()).0);
    for t in ["a", "b"] {
        store.create_thread(Some(tid(t)), created(t, "/w")).unwrap();
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let hold = testing::hold_log_syncs(&store);
    let appends: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|t| {
            let store = store.clone();
            rt.spawn(async move { store.append(&tid(t), vec![input("i1", t)]) })
        })
        .collect();
    // Both appends wrote their lines and wait at the barrier (bounded wait for the proof).
    assert!(
        hold.wait_for_waiters(2, Duration::from_secs(10)),
        "the appends never reached the sync barrier"
    );
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let (one_tx, one_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move { one_tx.send(()).unwrap() });
        one_rx.await.unwrap();
        let _ = tx.send(());
    });
    let other_task = rx.recv_timeout(Duration::from_secs(5));
    // Nothing returns while the barrier holds: no line is acknowledged before its sync.
    assert!(appends.iter().all(|a| !a.is_finished()));
    drop(hold);
    for append in appends {
        let appended = rt.block_on(append).unwrap().unwrap();
        assert_eq!(appended.lines.len(), 1);
    }
    assert!(
        other_task.is_ok(),
        "a task on the runtime could not run while two appends waited at the sync barrier"
    );
    for t in ["a", "b"] {
        assert_eq!(store.card(&tid(t)).unwrap().unwrap().applied_seq, 2);
    }
    drop(rt);
    drop(store);
    // Reopened from disk: every acknowledged line is there.
    let (store, _) = open(dir.path());
    for t in ["a", "b"] {
        let lines = store.read(&tid(t), None).unwrap().lines;
        assert_eq!(lines.iter().map(|l| l.seq).collect::<Vec<_>>(), vec![1, 2]);
    }
}

/// Readers of a thread whose append is held in its sync wait for the thread's slot: two of them on a
/// 2-worker runtime would park both workers if they waited there.
#[test]
fn readers_waiting_for_a_slot_held_across_a_sync_leave_the_async_workers_free() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open(dir.path()).0);
    store
        .create_thread(Some(tid("a")), created("a", "/w"))
        .unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let hold = testing::hold_log_syncs(&store);
    let appending = {
        let store = store.clone();
        std::thread::spawn(move || store.append(&tid("a"), vec![input("i1", "a")]))
    };
    assert!(
        hold.wait_for_waiters(1, Duration::from_secs(10)),
        "the append never reached its sync"
    );
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (store, entered) = (store.clone(), entered_tx.clone());
            rt.spawn(async move {
                // No await between this send and the read: the task keeps its worker while it
                // waits for the slot unless the wait moves the worker's queue away.
                entered.send(()).unwrap();
                store.card(&tid("a")).unwrap().unwrap().applied_seq
            })
        })
        .collect();
    for _ in 0..2 {
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let _ = tx.send(());
    });
    let other_task = rx.recv_timeout(Duration::from_secs(5));
    // A reader never sees the held batch before its sync.
    assert!(readers.iter().all(|r| !r.is_finished()));
    drop(hold);
    assert_eq!(appending.join().unwrap().unwrap().card.applied_seq, 2);
    for reader in readers {
        assert_eq!(rt.block_on(reader).unwrap(), 2);
    }
    assert!(
        other_task.is_ok(),
        "a task could not run while two readers waited for a slot"
    );
}
