//! PERF-P1-03: idle live rings stay within the host's byte budget; watched and running threads
//! are never evicted; an evicted thread comes back on its next watch or run event.

use std::collections::HashMap;
use std::sync::{Arc, Barrier};

use goat2_contracts::{ContentStreamKind, ItemId, ThreadId};
use tokio::sync::broadcast::error::TryRecvError;

use super::live_residency::{self, LiveResidency, enforce, ring_bytes};
use super::{Host, HostOptions, LiveThread, ThreadLive, new_live};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn host(dir: &std::path::Path, budget_rings: u64) -> Host {
    let (store, _) = LaneAStore::open_unsynced(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_owned(), 1, "test".into(), dir.display().to_string());
    opts.live_idle_budget_bytes = budget_rings * ring_bytes();
    Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn id(name: &str) -> ThreadId {
    ThreadId::from(name)
}

fn tool_item(thread: &ThreadId) -> Box<goat2_contracts::TurnItem> {
    let now = crate::util::now_rfc3339();
    Box::new(goat2_contracts::TurnItem {
        id: ItemId::new("tool-item"),
        thread_id: thread.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 1,
        status: goat2_contracts::TurnItemStatus::Running,
        title: None,
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: goat2_contracts::TurnItemBody::DynamicTool {
            tool_name: Some("shell".into()),
            input: serde_json::json!({}),
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        },
    })
}

/// Drain `rx` until a `Text` frame with `text` arrives; false if the channel holds none.
fn receives_text(rx: &mut tokio::sync::broadcast::Receiver<ThreadLive>, text: &str) -> bool {
    loop {
        match rx.try_recv() {
            Ok(ThreadLive::Text { text: got, .. }) if got == text => return true,
            Ok(_) | Err(TryRecvError::Lagged(_)) => continue,
            Err(TryRecvError::Empty | TryRecvError::Closed) => return false,
        }
    }
}

/// The ring tokio allocates is the large part of an entry: 1024 slots of a ThreadLive.
#[test]
fn one_live_ring_costs_its_whole_capacity() {
    let slot = std::mem::size_of::<std::sync::Mutex<(usize, u64, Option<ThreadLive>)>>() as u64;
    assert_eq!(ring_bytes(), 1024 * slot);
    assert!(ring_bytes() >= 64 * 1024, "{} bytes", ring_bytes());
    let idle = new_live();
    assert_eq!(live_residency::entry_bytes(&idle), ring_bytes());
}

/// Before PERF-P1-03 every finished thread the host showed kept its ring until deletion. Now at
/// most the budget's worth of idle rings stay, least recently used first out.
#[test]
fn finished_threads_shown_once_keep_only_the_budget_of_idle_rings() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 3);
    for n in 0..40 {
        let (rx, _) = host.watch(&id(&format!("t{n}")));
        drop(rx);
    }
    // The last watch swept before its own viewer left: at most one entry over the budget.
    let after_views = host.live_residency();
    assert_eq!(
        after_views,
        LiveResidency {
            hot_entries: 0,
            hot_bytes: 0,
            idle_entries: 4,
            idle_bytes: 4 * ring_bytes(),
        }
    );
    // The next watch (here a cold reload of t0) puts the idle ones back within the budget.
    let (_rx0, snapshot) = host.watch(&id("t0"));
    assert!(snapshot.is_empty());
    let r = host.live_residency();
    assert_eq!((r.hot_entries, r.idle_entries), (1, 3));
    assert!(r.idle_bytes <= 3 * ring_bytes());
    // Least recently used went first: t37..t39 stay warm, t1..t36 are cold.
    for n in 37..40 {
        assert!(host.has_live_entry(&id(&format!("t{n}"))), "t{n} warm");
    }
    for n in 1..37 {
        assert!(!host.has_live_entry(&id(&format!("t{n}"))), "t{n} cold");
    }
    // 40 rings held before this budget, 4 now (1 hot + 3 warm).
    eprintln!(
        "live rings for 40 shown threads: before {} bytes, after {} bytes",
        40 * ring_bytes(),
        r.hot_bytes + r.idle_bytes
    );
}

/// A running thread nobody watches (streaming text) and a watched thread stay hot with a zero
/// budget; the running thread's text survives the sweeps and is in the next watch's snapshot.
#[test]
fn watched_and_running_threads_are_never_evicted() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 0);
    let (mut watched_rx, _) = host.watch(&id("watched"));
    host.stream_text(
        &id("running"),
        &ItemId::from("i1"),
        ContentStreamKind::AssistantText,
        "partial",
    );
    host.item_started(&id("tool"), tool_item(&id("tool")));
    for n in 0..10 {
        drop(host.watch(&id(&format!("other{n}"))).0);
    }
    let r = host.live_residency();
    assert_eq!(r.hot_entries, 3, "{r:?}");
    assert!(r.idle_entries <= 1, "{r:?}");
    for name in ["watched", "running", "tool"] {
        assert!(host.has_live_entry(&id(name)), "{name} evicted");
    }
    let (_rx, snapshot) = host.watch(&id("running"));
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].text, "partial");
    // The watched thread's receiver still gets frames.
    host.stream_text(
        &id("watched"),
        &ItemId::from("w1"),
        ContentStreamKind::AssistantText,
        "hi",
    );
    assert!(receives_text(&mut watched_rx, "hi"));
}

/// A run's end turns an unwatched thread idle and sweeps; the thread reloads on its next watch
/// and its new receiver gets the next run's frames.
#[test]
fn run_end_evicts_an_unwatched_thread_and_it_reloads_on_the_next_watch() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 0);
    let t = id("t");
    host.stream_text(
        &t,
        &ItemId::from("i1"),
        ContentStreamKind::AssistantText,
        "one",
    );
    host.stream_done(&t, &ItemId::from("i1"));
    assert!(
        host.has_live_entry(&t),
        "the run keeps its entry (ended stream recorded)"
    );
    host.stream_clear(&t);
    assert!(
        !host.has_live_entry(&t),
        "idle after the run, zero budget: cold"
    );
    let (mut rx, snapshot) = host.watch(&t);
    assert!(snapshot.is_empty());
    host.stream_text(
        &t,
        &ItemId::from("i2"),
        ContentStreamKind::AssistantText,
        "two",
    );
    assert!(receives_text(&mut rx, "two"));
}

/// enforce alone: hot entries are skipped, idle ones go oldest use first until they fit.
#[test]
fn enforce_drops_idle_entries_least_recently_used_first() {
    let mut live: HashMap<ThreadId, LiveThread> = HashMap::new();
    for n in 0..5 {
        live.insert(id(&format!("t{n}")), new_live());
    }
    let _keep = live.get(&id("t0")).unwrap().tx.subscribe();
    let evicted = enforce(&mut live, 2 * ring_bytes());
    assert_eq!(evicted, vec![id("t1"), id("t2")]);
    let mut left: Vec<_> = live.keys().cloned().collect();
    left.sort();
    assert_eq!(left, vec![id("t0"), id("t3"), id("t4")]);
    assert!(enforce(&mut live, 2 * ring_bytes()).is_empty());
    assert_eq!(enforce(&mut live, 0), vec![id("t3"), id("t4")]);
    assert_eq!(live.len(), 1, "the watched entry stays at a zero budget");
}

/// Cold reloads racing with sweeps, run events and run ends on the same thread never leave a
/// receiver on a dropped entry: after the race every receiver still held gets the next frame.
#[test]
fn watches_racing_sweeps_and_run_events_never_orphan_a_receiver() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 0);
    let t = id("hot");
    for round in 0..50 {
        let barrier = Arc::new(Barrier::new(4));
        let receivers = std::thread::scope(|scope| {
            let watcher = {
                let (host, t, barrier) = (host.clone(), t.clone(), barrier.clone());
                scope.spawn(move || {
                    barrier.wait();
                    (0..20).map(|_| host.watch(&t).0).collect::<Vec<_>>()
                })
            };
            let sweeper = {
                let (host, barrier) = (host.clone(), barrier.clone());
                scope.spawn(move || {
                    barrier.wait();
                    for n in 0..20 {
                        drop(host.watch(&id(&format!("other{n}"))).0);
                    }
                })
            };
            let runner = {
                let (host, t, barrier) = (host.clone(), t.clone(), barrier.clone());
                scope.spawn(move || {
                    barrier.wait();
                    for n in 0..20 {
                        let item = ItemId::from(format!("r{round}-{n}").as_str());
                        host.stream_text(&t, &item, ContentStreamKind::AssistantText, "x");
                        host.stream_done(&t, &item);
                        host.stream_clear(&t);
                    }
                })
            };
            barrier.wait();
            sweeper.join().unwrap();
            runner.join().unwrap();
            watcher.join().unwrap()
        });
        assert_eq!(receivers.len(), 20);
        assert!(
            host.has_live_entry(&t),
            "round {round}: receivers keep the entry hot"
        );
        let marker = format!("after-{round}");
        host.stream_text(
            &t,
            &ItemId::from(marker.as_str()),
            ContentStreamKind::AssistantText,
            &marker,
        );
        for (n, mut rx) in receivers.into_iter().enumerate() {
            assert!(
                receives_text(&mut rx, &marker),
                "round {round}: receiver {n} orphaned"
            );
        }
        host.stream_clear(&t);
        assert!(
            !host.has_live_entry(&t),
            "round {round}: idle once the receivers are gone"
        );
    }
}

/// Review R1 P1: viewers of many finished threads leave together after the last watch. Their rings
/// turn idle with no watch or run end to sweep them; the periodic sweep brings them back within
/// the budget.
#[test]
fn viewers_leaving_together_are_swept_back_within_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 3);
    let held: Vec<_> = (0..30)
        .map(|n| host.watch(&id(&format!("t{n}"))).0)
        .collect();
    assert_eq!(host.live_residency().hot_entries, 30);
    drop(held);
    let before = host.live_residency();
    assert_eq!((before.hot_entries, before.idle_entries), (0, 30));
    assert_eq!(host.sweep_live().len(), 27);
    let after = host.live_residency();
    assert_eq!(
        (after.idle_entries, after.idle_bytes),
        (3, 3 * ring_bytes())
    );
    for n in 27..30 {
        assert!(host.has_live_entry(&id(&format!("t{n}"))), "t{n} warm");
    }
}

/// The host's sweep task runs [Host::sweep_live] every LIVE_SWEEP_INTERVAL (paused clock: no
/// waiting).
#[tokio::test(start_paused = true)]
async fn the_sweep_task_trims_idle_rings_within_one_interval() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 1);
    let held: Vec<_> = (0..5)
        .map(|n| host.watch(&id(&format!("t{n}"))).0)
        .collect();
    host.spawn_live_sweep();
    drop(held);
    let interval = live_residency::LIVE_SWEEP_INTERVAL;
    // Let the task start and arm its first tick (current-thread runtime, paused clock).
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(interval - std::time::Duration::from_millis(1)).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        host.live_residency().idle_entries,
        5,
        "no sweep before the interval"
    );
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    for _ in 0..100 {
        if host.live_residency().idle_entries == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(host.live_residency().idle_entries, 1);
}

/// Perf-R8: with no viewers and idle rings within the budget the sweep task sleeps: an idle host
/// never wakes it, however long it runs.
#[tokio::test(start_paused = true)]
async fn an_idle_host_never_wakes_the_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 3);
    // Idle entries within the budget: what a host keeps after its viewers left.
    drop(
        (0..3)
            .map(|n| host.watch(&id(&format!("t{n}"))).0)
            .collect::<Vec<_>>(),
    );
    host.spawn_live_sweep();
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    let before = host.inner.pressure.live_sweep.passes();
    for _ in 0..10 {
        tokio::time::advance(live_residency::LIVE_SWEEP_INTERVAL).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        host.inner.pressure.live_sweep.passes(),
        before,
        "no sweep while nothing can go over the budget"
    );
    assert_eq!(host.live_residency().idle_entries, 3);
}

/// Perf-R8: once the viewers that armed it left and their rings were trimmed, the task sleeps again.
#[tokio::test(start_paused = true)]
async fn the_sweep_sleeps_again_after_trimming_the_rings_viewers_left() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 1);
    host.spawn_live_sweep();
    let held: Vec<_> = (0..5)
        .map(|n| host.watch(&id(&format!("t{n}"))).0)
        .collect();
    drop(held);
    for _ in 0..3 {
        tokio::time::advance(live_residency::LIVE_SWEEP_INTERVAL).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(host.live_residency().idle_entries, 1);
    let settled = host.inner.pressure.live_sweep.passes();
    for _ in 0..10 {
        tokio::time::advance(live_residency::LIVE_SWEEP_INTERVAL).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        host.inner.pressure.live_sweep.passes(),
        settled,
        "asleep again"
    );
}

/// Review R1 P2: a run's items and ended ids leave no table allocation behind, so an idle entry
/// costs its ring only (with `clear()` the tables kept their capacity).
#[test]
fn a_finished_run_leaves_no_table_capacity_in_its_idle_entry() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path(), 100);
    let t = id("t");
    for n in 0..200 {
        let item = ItemId::from(format!("i{n}").as_str());
        host.stream_text(&t, &item, ContentStreamKind::AssistantText, "x");
        host.stream_done(&t, &item);
    }
    host.item_started(&t, tool_item(&t));
    assert!(host.live_residency().hot_bytes > ring_bytes());
    host.stream_clear(&t);
    let r = host.live_residency();
    assert_eq!((r.idle_entries, r.idle_bytes), (1, ring_bytes()), "{r:?}");
}
