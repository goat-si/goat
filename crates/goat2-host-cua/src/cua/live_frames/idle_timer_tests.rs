//! Perf-R7: the hub's run loop arms a timer only while it has timed work (a viewer to reconcile
//! for, or a failed capture to retry), so an idle hub takes no timer wakeups at all
//! (docs/design/devlog/2026-12-12-perf-r7-host-idle-timers.md).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use super::tests::{MockProvider, MockSource, open_snapshot, sample_watch};
use super::*;

const MINUTE: Duration = Duration::from_secs(60);

/// Lets the paused clock run `d` forward, firing every timer due on the way.
async fn run_for(d: Duration) {
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
    tokio::time::sleep(d).await;
}

fn wakes(hub: &LiveFramesHub) -> u64 {
    hub.timer_wakes.load(Ordering::Relaxed)
}

fn hub_with(source: Arc<MockSource>) -> Arc<LiveFramesHub> {
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: LiveStateSignal::new(),
    });
    LiveFramesHub::new(provider, source)
}

#[tokio::test(start_paused = true)]
async fn an_idle_hub_takes_no_timer_wakeups_and_a_viewer_is_served_at_once() {
    let source = MockSource::new();
    let hub = hub_with(source.clone());

    // Before Perf-R7 the fixed 1 s retry tick and 5 s reconcile tick woke an idle hub 72 times a minute.
    run_for(MINUTE).await;
    assert_eq!(wakes(&hub), 0, "an idle hub woke on a timer");

    let start = Instant::now();
    let sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    source.wait_calls(1).await;
    assert_eq!(
        start.elapsed(),
        Duration::ZERO,
        "a new viewer waits for no timer"
    );

    // While a viewer watches, the periodic reconcile keeps its 5 s cadence and nothing else ticks.
    let before = wakes(&hub);
    run_for(MINUTE).await;
    let watching = wakes(&hub) - before;
    assert!(
        (11..=12).contains(&watching),
        "{watching} timer wakeups in a watched minute"
    );

    drop(sub);
    run_for(Duration::from_secs(1)).await;
    let before = wakes(&hub);
    run_for(MINUTE).await;
    assert_eq!(
        wakes(&hub) - before,
        0,
        "the last viewer left but a timer still runs"
    );
    hub.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_capture_retries_after_retry_ms_and_then_the_retry_timer_stops() {
    let source = MockSource::new();
    source.fail_next_calls.store(1, Ordering::SeqCst);
    let hub = hub_with(source.clone());

    let _sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (failed_id, _) = source.wait_calls(1).await;
    let start = Instant::now();
    let (retry_id, _) = source.wait_calls(2).await;
    assert!(retry_id > failed_id);
    assert_eq!(start.elapsed(), Duration::from_millis(RETRY_MS));

    // The retry succeeded: only the viewer's 5 s reconcile remains.
    let before = wakes(&hub);
    run_for(MINUTE).await;
    let watching = wakes(&hub) - before;
    assert!(
        (11..=12).contains(&watching),
        "{watching} timer wakeups in a watched minute after the retry"
    );
    hub.shutdown().await;
}
