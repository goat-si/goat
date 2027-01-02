use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goat2_host_kit::cancel::CancellationToken;

use super::*;

struct FakeWatchdogClock {
    base: Instant,
    monotonic_ms: AtomicU64,
    unix_ms: AtomicU64,
}

impl FakeWatchdogClock {
    fn new(start_unix_ms: u64) -> Self {
        Self {
            base: Instant::now(),
            monotonic_ms: AtomicU64::new(0),
            unix_ms: AtomicU64::new(start_unix_ms),
        }
    }

    fn advance_ms(&self, delta_ms: u64) {
        self.monotonic_ms.fetch_add(delta_ms, Ordering::SeqCst);
        self.unix_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

impl WatchdogClock for FakeWatchdogClock {
    fn now_monotonic(&self) -> Instant {
        self.base + Duration::from_millis(self.monotonic_ms.load(Ordering::SeqCst))
    }

    fn now_unix_ms(&self) -> u64 {
        self.unix_ms.load(Ordering::SeqCst)
    }
}

#[test]
fn observe_wakeup_detects_stalls_records_attribution_and_bounds_ring() {
    let config = StallWatchdogConfig {
        interval: Duration::from_millis(500),
        stall_threshold: Duration::from_millis(100),
        recent_capacity: 3,
        probe_name: "host_runtime",
    };
    let metrics = Arc::new(StallWatchdogMetrics::with_attribution(
        config,
        Some(Arc::new(|| Some("host_runtime:fallback".to_owned()))),
    ));
    let origin = Instant::now();
    let mut expected = origin + Duration::from_millis(500);

    let (next, stall) =
        metrics.observe_wakeup(expected + Duration::from_millis(99), expected, 1000);
    assert_eq!(stall, None);
    assert_eq!(next, origin + Duration::from_millis(1000));
    assert_eq!(metrics.probe_ticks(), 1);
    assert_eq!(metrics.stall_count(), 0);
    expected = next;

    // 700ms lag crosses a full 500ms period; next expected aligns with MissedTickBehavior::Skip.
    let (next, stall) =
        metrics.observe_wakeup(expected + Duration::from_millis(700), expected, 2000);
    assert_eq!(stall, Some(700));
    assert_eq!(next, origin + Duration::from_millis(2000));
    expected = next;

    let (next, stall) = {
        let _guard = metrics.enter_site("server::collect_snapshot");
        metrics.observe_wakeup(expected + Duration::from_millis(100), expected, 3000)
    };
    assert_eq!(stall, Some(100));
    expected = next;

    // A slow blocking call on a Tokio worker that finishes right before the next tick wakes.
    metrics.record_completed_site(
        "actor::serialize_payload",
        Duration::from_millis(410),
        expected + Duration::from_millis(410),
    );
    let (next, stall) =
        metrics.observe_wakeup(expected + Duration::from_millis(420), expected, 4000);
    assert_eq!(stall, Some(420));
    expected = next;

    let (next, stall) =
        metrics.observe_wakeup(expected + Duration::from_millis(310), expected, 5000);
    assert_eq!(stall, Some(310));
    let _ = next;

    let snap = metrics.snapshot();
    assert_eq!(snap.threshold_ms, 100);
    assert_eq!(snap.probe_ticks, 5);
    assert_eq!(snap.stall_count, 4);
    assert_eq!(snap.max_stall_ms, 700);
    assert_eq!(snap.last_stall_ms, 310);
    let fallback_attr = Some("host_runtime:fallback".to_owned());
    assert_eq!(
        snap.recent_stalls,
        vec![
            StallSample {
                observed_at_unix_ms: 3000,
                lag_ms: 100,
                attribution: Some("server::collect_snapshot".to_owned()),
            },
            StallSample {
                observed_at_unix_ms: 4000,
                lag_ms: 420,
                attribution: Some("actor::serialize_payload(410ms)".to_owned()),
            },
            StallSample {
                observed_at_unix_ms: 5000,
                lag_ms: 310,
                attribution: fallback_attr,
            },
        ]
    );
}

#[test]
fn config_defaults_to_100ms_threshold_and_normalization_prevents_busy_spin() {
    let default_cfg = StallWatchdogConfig::default();
    assert_eq!(default_cfg.stall_threshold, Duration::from_millis(100));
    assert_eq!(default_cfg.probe_name, DEFAULT_PROBE_NAME);

    let cfg = StallWatchdogConfig {
        interval: Duration::ZERO,
        stall_threshold: Duration::ZERO,
        recent_capacity: 10_000,
        probe_name: "",
    }
    .normalized();
    assert_eq!(cfg.interval, MIN_WATCHDOG_INTERVAL);
    assert_eq!(cfg.stall_threshold, Duration::from_millis(1));
    assert_eq!(cfg.recent_capacity, MAX_RECENT_CAPACITY);
    assert_eq!(cfg.probe_name, DEFAULT_PROBE_NAME);

    let min_cap = StallWatchdogConfig {
        recent_capacity: 0,
        ..StallWatchdogConfig::default()
    }
    .normalized();
    assert_eq!(min_cap.recent_capacity, 1);
}

#[tokio::test(start_paused = true)]
async fn spawned_watchdog_records_deterministic_stalls_and_stops_cleanly() {
    let fake_clock = Arc::new(FakeWatchdogClock::new(1_800_000_000_000));
    let cancel = CancellationToken::new();
    let handle = StallWatchdog::spawn_with_clock_and_attribution(
        StallWatchdogConfig {
            interval: Duration::from_millis(500),
            stall_threshold: Duration::from_millis(100),
            recent_capacity: 4,
            probe_name: "tokio_event_loop",
        },
        cancel.clone(),
        fake_clock.clone(),
        Some(Arc::new(|| Some("tokio_event_loop:runs=1".to_owned()))),
    );

    tokio::task::yield_now().await;
    assert_eq!(handle.probe_ticks(), 0);

    // Healthy wakeup: 500ms virtual advance + 510ms fake monotonic clock (10ms lag < 100ms).
    fake_clock.advance_ms(510);
    tokio::time::advance(Duration::from_millis(500)).await;
    tokio::task::yield_now().await;
    assert_eq!(handle.probe_ticks(), 1);
    assert_eq!(handle.stall_count(), 0);

    // Stalled wakeup: virtual interval fires, fake monotonic clock shows 380ms late wakeup.
    fake_clock.advance_ms(500 + 380);
    tokio::time::advance(Duration::from_millis(500)).await;
    tokio::task::yield_now().await;

    let snap = handle.snapshot();
    assert_eq!(snap.probe_ticks, 2);
    assert_eq!(snap.stall_count, 1);
    assert_eq!(snap.max_stall_ms, 390);
    assert_eq!(snap.last_stall_ms, 390);
    assert_eq!(snap.recent_stalls.len(), 1);
    assert_eq!(
        snap.recent_stalls[0].attribution.as_deref(),
        Some("tokio_event_loop:runs=1")
    );

    handle.stop().await.expect("watchdog task exits cleanly");
}
