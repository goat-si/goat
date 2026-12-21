//! L3 (P1-1, core of P0-2): durable appends never park a Tokio worker, and a registration of an
//! approval value never waits for another thread's disk sync. Ordering and durability stay.

use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use crate::test_store::{created, filler};
use std::time::Duration;

fn host_over(dir: &std::path::Path) -> (Host, Arc<LaneAStore>) {
    let lane_a = Arc::new(LaneAStore::open(dir).unwrap().0);
    let store: Arc<dyn crate::store::ThreadStore> = lane_a.clone();
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    let host = Host::open(opts, store, engine, StallRecorder::open(dir).unwrap()).unwrap();
    (host, lane_a)
}

fn two_workers() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Whether a fresh task on `rt` answers a oneshot within the deadline.
fn another_task_runs(rt: &tokio::runtime::Runtime) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let (one_tx, one_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move { one_tx.send(()).unwrap() });
        one_rx.await.unwrap();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(5)).is_ok()
}

/// Two appends wait for a thread's publish order (held here as an append holds it across the store's
/// fsync) on a 2-worker runtime: were they parked on the mutex, no other task could run.
#[test]
fn appends_waiting_for_a_publish_order_leave_the_async_workers_free() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = host_over(dir.path());
    let id = ThreadId::from("t");
    host.create(&id, created()).unwrap();
    let rt = two_workers();
    let order = host.publish_order(&id);
    let held = order.lock().unwrap();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let appends: Vec<_> = (0..2)
        .map(|_| {
            let (host, id, entered) = (host.clone(), id.clone(), entered_tx.clone());
            rt.spawn(async move {
                // No await between this send and the append: the task holds its worker until the
                // append returns unless the append moves the worker's queue away.
                entered.send(()).unwrap();
                host.append(&id, filler(1))
            })
        })
        .collect();
    for _ in 0..2 {
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    let ran = another_task_runs(&rt);
    assert!(
        appends.iter().all(|a| !a.is_finished()),
        "appended past a held publish order"
    );
    drop(held);
    for append in appends {
        rt.block_on(append).unwrap().unwrap();
    }
    assert!(
        ran,
        "a task could not run while two appends waited for the publish order"
    );
    assert_eq!(host.inner.store.card(&id).unwrap().applied_seq, 3);
}

/// An append held inside its disk sync is a publication in flight. A registration of a new value is
/// live for redaction at once but returns only after that append was published; meanwhile another
/// thread's append is redacted and written (it reaches the sync barrier) instead of queueing behind
/// the pending registration on the publication guard, as it did while appends held it across sync.
#[test]
fn a_pending_registration_holds_up_no_other_append() {
    let dir = tempfile::tempdir().unwrap();
    let (host, lane_a) = host_over(dir.path());
    let (a, b) = (ThreadId::from("a"), ThreadId::from("b"));
    host.create(&a, created()).unwrap();
    host.create(&b, created()).unwrap();
    let (mut live, _) = host.watch(&a);
    let hold = goat2_thread_store::testing::hold_log_syncs(lane_a.raw_store());
    let append = |id: &ThreadId| {
        let (host, id) = (host.clone(), id.clone());
        std::thread::spawn(move || host.append(&id, filler(1)))
    };
    let appending_a = append(&a);
    assert!(
        hold.wait_for_waiters(1, Duration::from_secs(10)),
        "the append never reached its sync"
    );
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let registering = {
        let host = host.clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let registration = host.register_approval_value("L3_REGISTRATION_CANARY");
            done_tx.send(()).unwrap();
            registration
        })
    };
    started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let values = host.inner.secrets.approval_values();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while values.redact("L3_REGISTRATION_CANARY") != "[REDACTED]" {
        assert!(
            std::time::Instant::now() < deadline,
            "the registration never became live"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let appending_b = append(&b);
    assert!(
        hold.wait_for_waiters(2, Duration::from_secs(10)),
        "another thread's append queued behind the pending registration"
    );
    assert!(
        done_rx.recv_timeout(Duration::from_millis(50)).is_err(),
        "the registration returned before the held append was published"
    );
    drop(hold);
    done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    // It returned after the held batch went out: the line is already in the live stream.
    let published = std::iter::from_fn(|| live.try_recv().ok())
        .any(|update| matches!(update, ThreadLive::Line(line) if line.seq == 2));
    assert!(
        published,
        "the registration returned before the held batch was published"
    );
    assert_eq!(appending_a.join().unwrap().unwrap().card.applied_seq, 2);
    assert_eq!(appending_b.join().unwrap().unwrap().card.applied_seq, 2);
    assert!(registering.join().unwrap().is_some());
}

/// Many tasks appending to one thread on a 2-worker runtime: every line is published once, in seq
/// order, and the log on disk holds them all.
#[test]
fn concurrent_appends_publish_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let (host, lane_a) = host_over(dir.path());
    let id = ThreadId::from("t");
    host.create(&id, created()).unwrap();
    let (mut live, _) = host.watch(&id);
    let rt = two_workers();
    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let (host, id) = (host.clone(), id.clone());
            rt.spawn(async move {
                for _ in 0..10 {
                    let appended = host.append(&id, filler(1)).unwrap();
                    let seq = appended.card.applied_seq;
                    tokio::task::yield_now().await;
                    assert!(host.inner.store.card(&id).unwrap().applied_seq >= seq);
                }
            })
        })
        .collect();
    for task in tasks {
        rt.block_on(task).unwrap();
    }
    let mut seqs = Vec::new();
    while let Ok(update) = live.try_recv() {
        if let ThreadLive::Line(line) = update {
            seqs.push(line.seq);
        }
    }
    assert_eq!(seqs, (2..=41).collect::<Vec<_>>());
    let on_disk = lane_a.raw_store().read(&id, None).unwrap().lines;
    assert_eq!(on_disk.last().map(|l| l.seq), Some(41));
}
