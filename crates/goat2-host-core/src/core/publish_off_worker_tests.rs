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

/// A batch refresh never waits for a publish order while it holds others: the free threads go out
/// at once, a deleted one never, and the busy one follows when its order is free.
#[test]
fn a_batch_refresh_goes_out_past_a_busy_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = host_over(dir.path());
    let ids: Vec<ThreadId> = ["a", "busy", "c", "gone"].map(ThreadId::from).to_vec();
    for id in &ids {
        host.create(id, created()).unwrap();
    }
    assert!(host.delete_published(&ids[3]).1.is_ok());
    let mut updates = host.inner.cards_tx.subscribe();
    let order = host.publish_order(&ids[1]);
    let held = order.lock().unwrap();
    let (batch_host, batch) = (host.clone(), ids.clone());
    let refresh = std::thread::spawn(move || batch_host.publish_refreshed_many(&batch));
    // A refresh of these threads, whatever else the relay still sends.
    let mut refreshed = || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match updates.try_recv() {
                Ok(CardUpdate::RefreshedMany(cards)) => {
                    break cards.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
                }
                Ok(CardUpdate::Refreshed(card)) => break vec![card.id.clone()],
                Ok(_) => {}
                // discipline-allow: test-fixed-sleep bounded poll (10 s) for the refresh
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
            // discipline-allow: test-wall-clock deadline of the bounded poll above
            assert!(std::time::Instant::now() < deadline, "no refresh");
        }
    };
    assert_eq!(refreshed(), [ids[0].clone(), ids[2].clone()]);
    assert!(
        !refresh.is_finished(),
        "the busy thread waits for its order"
    );
    drop(held);
    refresh.join().unwrap();
    assert_eq!(refreshed(), [ids[1].clone()]);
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
        std::thread::yield_now();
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

/// Arm `hold_log_syncs` on a dedicated OS thread so `current_thread` tests can await the sync
/// barrier via a deterministic `oneshot` without borrowing across `spawn_blocking` or sleeping.
fn hold_sync_until_released(
    lane_a: &Arc<LaneAStore>,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<()>,
) {
    let (armed_tx, armed_rx) = std::sync::mpsc::channel();
    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let store = Arc::clone(lane_a);
    let handle = std::thread::spawn(move || {
        let hold = goat2_thread_store::testing::hold_log_syncs(store.raw_store());
        armed_tx.send(()).unwrap();
        assert!(
            hold.wait_for_waiters(1, Duration::from_secs(10)),
            "append never reached the sync barrier"
        );
        let _ = reached_tx.send(());
        let _ = release_rx.recv();
        drop(hold);
    });
    armed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    (reached_rx, release_tx, handle)
}

/// Regression (Audit #9 P0-2 / Audit #6 P1-1): an actor's hot log append (e.g., `send_input` ->
/// `write_accepted`) must offload disk/store I/O onto `tokio::task::spawn_blocking` so:
/// (a) even on a single-threaded `current_thread` Tokio runtime, concurrent Tokio timers/tasks
///     make progress while a slow/held disk sync executes in `spawn_blocking`, and
/// (b) the actor's `PollMeter` does not record an `actor` poll stall (`>= 100ms`) for the disk wait.
#[test]
fn actor_write_does_not_block_tokio_worker_or_trigger_actor_poll_stall() {
    let dir = tempfile::tempdir().unwrap();
    let (host, lane_a) = host_over(dir.path());
    let id = ThreadId::from("t-actor-stall");
    host.create(&id, created()).unwrap();

    // Single-threaded runtime: `block_in_place` is a no-op here, so any synchronous disk/mutex wait
    // inside `Future::poll()` starves concurrent timers until the test times out.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let before = std::time::Instant::now();
        let (reached_rx, release_tx, holder) = hold_sync_until_released(&lane_a);
        let send_host = host.clone();
        let send_id = id.clone();
        let send_task = tokio::spawn(async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            send_host.send(
                &send_id,
                actor::Msg::Input(
                    actor::NewInput {
                        from: goat2_contracts::InputSource::User,
                        mode: Some(goat2_contracts::InputMode::Followup),
                        ..actor::NewInput::system(
                            "hello non-blocking actor".into(),
                            "req-nonblock-1".into(),
                        )
                    },
                    tx,
                ),
            );
            rx.await.unwrap()
        });

        tokio::time::timeout(Duration::from_secs(5), reached_rx)
            .await
            .expect("actor append never reached the sync barrier")
            .unwrap();

        let timer_progressed = tokio::time::timeout(Duration::from_secs(2), async {
            for _ in 0..8 {
                // discipline-allow: test-fixed-sleep holds sync barrier past STALL_THRESHOLD (100ms) while ticking Tokio timers on current_thread
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            release_tx.send(()).unwrap();
        })
        .await;
        holder.join().unwrap();

        assert!(
            timer_progressed.is_ok(),
            "Tokio runtime stalled while actor append waited at the sync barrier"
        );
        let ack = tokio::time::timeout(Duration::from_secs(5), send_task)
            .await
            .expect("send task timed out")
            .unwrap()
            .expect("input accepted");
        assert!(!ack.repeated);
        assert!(host.inner.store.card(&id).unwrap().applied_seq >= 2);
        // Send a no-op actor message so the actor loop finishes `record_polled` for the first
        // message before answering this barrier.
        let (barrier_tx, barrier_rx) = tokio::sync::oneshot::channel();
        host.send(&id, actor::Msg::ResumeQueue(barrier_tx));
        tokio::time::timeout(Duration::from_secs(5), barrier_rx)
            .await
            .expect("actor barrier timed out")
            .unwrap()
            .expect("resume_queue barrier");
        assert_eq!(
            host.inner.stall.stalled_ms_since(before),
            0,
            "actor write triggered a poll stall despite offloading disk I/O"
        );
        host.shutdown().await;
    });
}

/// Both `Host::append_async` and `Host::append_decided_async` offload redaction, sealing, and
/// disk/SQLite I/O onto `spawn_blocking`, so a `current_thread` Tokio runtime keeps driving
/// concurrent tasks while disk sync is held.
#[test]
fn host_append_async_and_append_decided_async_do_not_block_current_thread_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let (host, lane_a) = host_over(dir.path());
    let id = ThreadId::from("t-host-async");
    host.create(&id, created()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        // 1. `append_async`
        let (reached_rx, release_tx, holder) = hold_sync_until_released(&lane_a);
        let h1 = host.clone();
        let id1 = id.clone();
        let t1 = tokio::spawn(async move { h1.append_async(&id1, filler(1)).await });
        tokio::time::timeout(Duration::from_secs(5), reached_rx)
            .await
            .expect("append_async never reached sync barrier")
            .unwrap();
        let (ping_tx, ping_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move { ping_tx.send(()).unwrap() });
        tokio::time::timeout(Duration::from_secs(2), ping_rx)
            .await
            .expect("append_async stalled current_thread runtime")
            .unwrap();
        assert!(!t1.is_finished(), "append_async returned past sync barrier");
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(t1.await.unwrap().unwrap().card.applied_seq, 2);

        // 2. `append_decided_async`
        let (reached_rx, release_tx, holder) = hold_sync_until_released(&lane_a);
        let h2 = host.clone();
        let id2 = id.clone();
        let t2 =
            tokio::spawn(async move { h2.append_decided_async(&id2, |_card| filler(1)).await });
        tokio::time::timeout(Duration::from_secs(5), reached_rx)
            .await
            .expect("append_decided_async never reached sync barrier")
            .unwrap();
        let (ping_tx, ping_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move { ping_tx.send(()).unwrap() });
        tokio::time::timeout(Duration::from_secs(2), ping_rx)
            .await
            .expect("append_decided_async stalled current_thread runtime")
            .unwrap();
        assert!(
            !t2.is_finished(),
            "append_decided_async returned past sync barrier"
        );
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(t2.await.unwrap().unwrap().unwrap().card.applied_seq, 3);
        host.shutdown().await;
    });
}

/// Cancellation safety + strict per-thread FIFO ordering under concurrent bursts:
/// dropping an in-flight `append_async` future keeps its per-thread `async_publish_order` gate
/// held inside `spawn_blocking` until commit+publish finish, so a follow-up `append_async`
/// strictly lands after it; and a concurrent burst of 30 appends publishes contiguous seqs.
#[test]
fn concurrent_append_async_preserves_order_and_cancellation_safety() {
    let dir = tempfile::tempdir().unwrap();
    let (host, lane_a) = host_over(dir.path());
    let id = ThreadId::from("t-cancel-order");
    host.create(&id, created()).unwrap();
    let (mut live, _) = host.watch(&id);
    let rt = two_workers();

    rt.block_on(async {
        let hold = goat2_thread_store::testing::hold_log_syncs(lane_a.raw_store());
        let h1 = host.clone();
        let id1 = id.clone();
        let first = tokio::spawn(async move {
            h1.append_async(
                &id1,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        title: Some("first-cancelled".into()),
                        ..Default::default()
                    },
                ))],
            )
            .await
        });
        assert!(
            hold.wait_for_waiters(1, Duration::from_secs(10)),
            "first append never reached sync barrier"
        );
        // Cancel the first caller future mid-flight!
        first.abort();
        let _ = first.await;

        // Immediately start a second append on the same thread; it must queue behind the
        // in-flight blocking task's `OwnedMutexGuard` and MUST NOT reach the sync barrier yet.
        let h2 = host.clone();
        let id2 = id.clone();
        let second = tokio::spawn(async move {
            h2.append_async(
                &id2,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        title: Some("second-after-cancel".into()),
                        ..Default::default()
                    },
                ))],
            )
            .await
        });
        tokio::task::yield_now().await;
        assert!(
            !hold.wait_for_waiters(2, Duration::from_millis(50)),
            "second append overtook a cancelled-but-in-flight append on the same thread"
        );
        drop(hold);
        let second_appended = second.await.unwrap().unwrap();
        assert_eq!(second_appended.card.applied_seq, 3);
        assert_eq!(second_appended.card.title, "second-after-cancel");

        // Concurrent burst of 30 async appends on the same thread.
        let tasks: Vec<_> = (0..30)
            .map(|_| {
                let (h, tid) = (host.clone(), id.clone());
                tokio::spawn(async move { h.append_async(&tid, filler(1)).await.unwrap() })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        host.shutdown().await;
    });

    let mut seqs = Vec::new();
    while let Ok(update) = live.try_recv() {
        if let ThreadLive::Line(line) = update {
            seqs.push(line.seq);
        }
    }
    assert_eq!(seqs, (2..=33).collect::<Vec<_>>());
    let on_disk = lane_a.raw_store().read(&id, None).unwrap().lines;
    assert_eq!(on_disk.last().map(|l| l.seq), Some(33));
    assert!(matches!(
        &on_disk[1].event,
        LogEvent::ThreadChanged(c) if c.title.as_deref() == Some("first-cancelled")
    ));
    assert!(matches!(
        &on_disk[2].event,
        LogEvent::ThreadChanged(c) if c.title.as_deref() == Some("second-after-cancel")
    ));
}

/// Rapid queue-touching appends advance in-memory `queue_revision` immediately and monotonically
/// while coalescing `queue-revisions.json` disk writes and persisting cleanly across restart.
#[test]
fn queue_revision_burst_coalesces_disk_writes_and_persists_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::from("t-rev-burst");
    let rt = two_workers();
    let rev_path = dir.path().join("queue-revisions.json");

    rt.block_on(async {
        let (host, _) = host_over(dir.path());
        host.create(&id, created()).unwrap();
        assert!(!rev_path.exists());

        for i in 1..=25u64 {
            let input_id = goat2_contracts::InputId::new(format!("in_{i}"));
            host.append_async(
                &id,
                vec![LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                    input_id,
                    client_request_id: format!("req_{i}"),
                    from: goat2_contracts::InputSource::User,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: format!("msg {i}"),
                    quoted_message: None,
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    mode: goat2_contracts::InputMode::Followup,
                    kind: None,
                    source: None,
                    model_override: None,
                    request_hash: None,
                    starts_run: false,
                    trigger: None,
                })],
            )
            .await
            .unwrap();
            assert_eq!(host.queue_revision(&id), i);
        }
        // Wait past the 50 ms debounce window and verify disk caught up cleanly.
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let loaded =
                    goat2_host_ports::core::queue_revision::QueueHoldStore::load(dir.path());
                if loaded.current_revision(&id, 0) == 25 {
                    break;
                }
                // discipline-allow: test-fixed-sleep bounded poll waiting for 50ms debounced queue-revisions.json flush
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("debounced queue-revisions.json never flushed to 25");
        // One more bump right before shutdown+drop must persist via Drop fallback too.
        host.append_async(
            &id,
            vec![LogEvent::InputChanged(goat2_contracts::InputChanged {
                input_id: goat2_contracts::InputId::new("in_25"),
                text: Some("edited".into()),
                mode: None,
                cancelled: None,
                position: None,
                starts_run: None,
            })],
        )
        .await
        .unwrap();
        assert_eq!(host.queue_revision(&id), 26);
        host.shutdown().await;
        drop(host);
    });

    let reloaded = goat2_host_ports::core::queue_revision::QueueHoldStore::load(dir.path());
    assert_eq!(reloaded.current_revision(&id, 0), 26);
}
