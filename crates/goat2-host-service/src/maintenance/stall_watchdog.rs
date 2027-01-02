//! Zero-busy-spin Tokio event-loop stall watchdog.
//!
//! Schedules a periodic `tokio::time::interval_at` with [`tokio::time::MissedTickBehavior::Skip`]
//! and measures actual monotonic wakeup lag against the expected tick instant. Counters live in
//! lock-free atomics and recent stall timestamps with call-site attribution are stored in a
//! fixed-capacity ring buffer that is only locked when a stall breaches the threshold.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_host_kit::cancel::CancellationToken;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

/// Default periodic probe interval (500 ms; 2 Hz without busy spinning).
pub const DEFAULT_WATCHDOG_INTERVAL: Duration = Duration::from_millis(500);
/// Floor on the probe interval so misconfiguration can never spin a Tokio worker.
pub const MIN_WATCHDOG_INTERVAL: Duration = Duration::from_millis(50);
/// Default wakeup lag threshold above which a stall is recorded and logged (>100 ms).
pub const DEFAULT_STALL_THRESHOLD: Duration = Duration::from_millis(100);
/// Default capacity of the bounded recent-stall ring buffer.
pub const DEFAULT_RECENT_CAPACITY: usize = 32;
/// Hard upper bound on the recent-stall ring buffer to keep memory strictly bounded.
pub const MAX_RECENT_CAPACITY: usize = 256;
/// Default attribution label attached when no custom attribution provider overrides it.
pub const DEFAULT_PROBE_NAME: &str = "tokio_event_loop";

/// Optional callback invoked only on detected stalls to attach call-site or workload attribution.
pub type AttributionProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Configuration for [`StallWatchdog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StallWatchdogConfig {
    pub interval: Duration,
    pub stall_threshold: Duration,
    pub recent_capacity: usize,
    pub probe_name: &'static str,
}

impl Default for StallWatchdogConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_WATCHDOG_INTERVAL,
            stall_threshold: DEFAULT_STALL_THRESHOLD,
            recent_capacity: DEFAULT_RECENT_CAPACITY,
            probe_name: DEFAULT_PROBE_NAME,
        }
    }
}

impl StallWatchdogConfig {
    /// Clamp interval, threshold, and ring capacity into safe non-spinning bounds.
    #[must_use]
    pub fn normalized(self) -> Self {
        Self {
            interval: self.interval.max(MIN_WATCHDOG_INTERVAL),
            stall_threshold: self.stall_threshold.max(Duration::from_millis(1)),
            recent_capacity: self.recent_capacity.clamp(1, MAX_RECENT_CAPACITY),
            probe_name: if self.probe_name.is_empty() {
                DEFAULT_PROBE_NAME
            } else {
                self.probe_name
            },
        }
    }
}

/// One recorded stall entry in the bounded recent-stall ring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StallSample {
    pub observed_at_unix_ms: u64,
    pub lag_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
}

/// Point-in-time read-only snapshot of the event-loop stall watchdog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StallWatchdogSnapshot {
    pub interval_ms: u64,
    pub threshold_ms: u64,
    pub probe_ticks: u64,
    pub stall_count: u64,
    pub max_stall_ms: u64,
    pub last_stall_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_stalls: Vec<StallSample>,
}

/// Clock source used by [`StallWatchdog`] to measure monotonic lag and timestamp stall samples.
pub trait WatchdogClock: Send + Sync + 'static {
    fn now_monotonic(&self) -> Instant;
    fn now_unix_ms(&self) -> u64;
}

/// Production OS clock backed by monotonic [`Instant`] and wall-clock [`SystemTime`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemWatchdogClock;

impl WatchdogClock for SystemWatchdogClock {
    fn now_monotonic(&self) -> Instant {
        Instant::now()
    }

    fn now_unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

/// Lock-free counters, active call-site stack, and bounded recent-stall ring shared between the
/// watchdog task and readers.
pub struct StallWatchdogMetrics {
    interval: Duration,
    threshold: Duration,
    recent_capacity: usize,
    probe_name: &'static str,
    attribution_provider: Option<AttributionProvider>,
    active_sites: Mutex<Vec<&'static str>>,
    /// Most recent slow async-worker section that finished right before a watchdog wakeup.
    last_slow_site: Mutex<Option<(Instant, &'static str, u64)>>,
    probe_ticks: AtomicU64,
    stall_count: AtomicU64,
    max_stall_ms: AtomicU64,
    last_stall_ms: AtomicU64,
    recent: Mutex<VecDeque<StallSample>>,
}

/// RAII guard registering an active call-site label for stall attribution while in scope.
#[must_use = "the call-site stays attributed only while the guard is held"]
pub struct StallSiteGuard {
    metrics: Arc<StallWatchdogMetrics>,
    site: &'static str,
}

impl Drop for StallSiteGuard {
    fn drop(&mut self) {
        let mut sites = self
            .metrics
            .active_sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(pos) = sites.iter().rposition(|&s| s == self.site) {
            sites.remove(pos);
        }
    }
}

impl std::fmt::Debug for StallWatchdogMetrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StallWatchdogMetrics")
            .field("interval_ms", &duration_ms(self.interval))
            .field("threshold_ms", &duration_ms(self.threshold))
            .field("probe_name", &self.probe_name)
            .field("probe_ticks", &self.probe_ticks())
            .field("stall_count", &self.stall_count())
            .field("max_stall_ms", &self.max_stall_ms())
            .field("last_stall_ms", &self.last_stall_ms())
            .finish()
    }
}

impl StallWatchdogMetrics {
    #[must_use]
    pub fn new(config: StallWatchdogConfig) -> Self {
        Self::with_attribution(config, None)
    }

    #[must_use]
    pub fn with_attribution(
        config: StallWatchdogConfig,
        attribution_provider: Option<AttributionProvider>,
    ) -> Self {
        let cfg = config.normalized();
        Self {
            interval: cfg.interval,
            threshold: cfg.stall_threshold,
            recent_capacity: cfg.recent_capacity,
            probe_name: cfg.probe_name,
            attribution_provider,
            active_sites: Mutex::new(Vec::new()),
            last_slow_site: Mutex::new(None),
            probe_ticks: AtomicU64::new(0),
            stall_count: AtomicU64::new(0),
            max_stall_ms: AtomicU64::new(0),
            last_stall_ms: AtomicU64::new(0),
            recent: Mutex::new(VecDeque::with_capacity(cfg.recent_capacity)),
        }
    }

    pub fn probe_ticks(&self) -> u64 {
        self.probe_ticks.load(Ordering::Relaxed)
    }

    pub fn stall_count(&self) -> u64 {
        self.stall_count.load(Ordering::Relaxed)
    }

    pub fn max_stall_ms(&self) -> u64 {
        self.max_stall_ms.load(Ordering::Relaxed)
    }

    pub fn last_stall_ms(&self) -> u64 {
        self.last_stall_ms.load(Ordering::Relaxed)
    }

    /// Measure a synchronous section executing on a Tokio worker thread, attributing any active
    /// or newly completed slow section (`took >= threshold`) to `site`.
    pub fn measure_worker_site<T>(
        self: &Arc<Self>,
        site: &'static str,
        f: impl FnOnce() -> T,
    ) -> T {
        let _guard = self.enter_site(site);
        let started = Instant::now();
        let out = f();
        let took = started.elapsed();
        if took >= self.threshold {
            self.record_completed_site(site, took, Instant::now());
        }
        out
    }

    /// Record an active async-worker call-site label for the lifetime of the returned guard.
    /// Only instrument code executing on Tokio worker threads (never `spawn_blocking` tasks).
    pub fn enter_site(self: &Arc<Self>, site: &'static str) -> StallSiteGuard {
        self.active_sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(site);
        StallSiteGuard {
            metrics: self.clone(),
            site,
        }
    }

    /// Record a synchronous section on an async worker thread that exceeded the stall threshold
    /// and completed before the next watchdog tick, so the ensuing late wakeup attributes it.
    pub fn record_completed_site(&self, site: &'static str, took: Duration, completed_at: Instant) {
        if took < self.threshold {
            return;
        }
        *self
            .last_slow_site
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            Some((completed_at, site, duration_ms(took)));
    }

    /// Observe one interval wakeup at monotonic instant `now` when `expected` was scheduled.
    ///
    /// Returns `(next_expected, Some(lag_ms))` when lag met or exceeded the threshold, or
    /// `(next_expected, None)` for a healthy wakeup.
    pub fn observe_wakeup(
        &self,
        now: Instant,
        expected: Instant,
        observed_at_unix_ms: u64,
    ) -> (Instant, Option<u64>) {
        self.probe_ticks.fetch_add(1, Ordering::Relaxed);
        let lag = now.saturating_duration_since(expected);
        let next_expected = next_expected_after(expected, now, self.interval);

        if lag < self.threshold {
            return (next_expected, None);
        }

        let lag_ms = duration_ms(lag);
        let stall_count = self.stall_count.fetch_add(1, Ordering::Relaxed) + 1;
        let max_stall_ms = self
            .max_stall_ms
            .fetch_max(lag_ms, Ordering::Relaxed)
            .max(lag_ms);
        self.last_stall_ms.store(lag_ms, Ordering::Relaxed);

        let active_site = self
            .active_sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last()
            .copied();
        let recent_completed_site = if active_site.is_none() {
            let mut slot = self
                .last_slow_site
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let matched = slot.and_then(|(at, site, ms)| {
                let within_window =
                    now.saturating_duration_since(at) <= self.interval.saturating_add(lag);
                within_window.then(|| format!("{site}({ms}ms)"))
            });
            if matched.is_some() {
                *slot = None;
            }
            matched
        } else {
            None
        };
        let attribution = active_site
            .map(str::to_owned)
            .or(recent_completed_site)
            .or_else(|| {
                self.attribution_provider
                    .as_ref()
                    .and_then(|provider| provider())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| self.probe_name.to_owned());

        {
            let mut ring = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
            if ring.len() >= self.recent_capacity {
                ring.pop_front();
            }
            ring.push_back(StallSample {
                observed_at_unix_ms,
                lag_ms,
                attribution: Some(attribution.clone()),
            });
        }

        tracing::warn!(
            target: "goat2::maintenance::stall_watchdog",
            lag_ms,
            threshold_ms = duration_ms(self.threshold),
            interval_ms = duration_ms(self.interval),
            stall_count,
            max_stall_ms,
            observed_at_unix_ms,
            attribution = %attribution,
            "tokio event-loop stall detected"
        );

        (next_expected, Some(lag_ms))
    }

    /// Capture a read-only snapshot of all atomic counters and bounded recent stall timestamps.
    #[must_use]
    pub fn snapshot(&self) -> StallWatchdogSnapshot {
        let recent_stalls = self
            .recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect();
        StallWatchdogSnapshot {
            interval_ms: duration_ms(self.interval),
            threshold_ms: duration_ms(self.threshold),
            probe_ticks: self.probe_ticks(),
            stall_count: self.stall_count(),
            max_stall_ms: self.max_stall_ms(),
            last_stall_ms: self.last_stall_ms(),
            recent_stalls,
        }
    }
}

/// Handle to a running [`StallWatchdog`] task.
pub struct StallWatchdogHandle {
    metrics: Arc<StallWatchdogMetrics>,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl StallWatchdogHandle {
    /// Shared read-only metrics handle suitable for attaching to host diagnostics probes.
    #[must_use]
    pub fn metrics(&self) -> Arc<StallWatchdogMetrics> {
        self.metrics.clone()
    }

    #[must_use]
    pub fn snapshot(&self) -> StallWatchdogSnapshot {
        self.metrics.snapshot()
    }

    pub fn probe_ticks(&self) -> u64 {
        self.metrics.probe_ticks()
    }

    pub fn stall_count(&self) -> u64 {
        self.metrics.stall_count()
    }

    pub fn max_stall_ms(&self) -> u64 {
        self.metrics.max_stall_ms()
    }

    pub fn last_stall_ms(&self) -> u64 {
        self.metrics.last_stall_ms()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Cancel the watchdog task and await its clean exit.
    pub async fn stop(mut self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.await
        } else {
            Ok(())
        }
    }
}

impl Drop for StallWatchdogHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Entrypoint for spawning the Tokio event-loop stall watchdog.
pub struct StallWatchdog;

impl StallWatchdog {
    /// Spawn the watchdog on the current Tokio runtime using the system monotonic clock.
    #[must_use]
    pub fn spawn(config: StallWatchdogConfig, cancel: CancellationToken) -> StallWatchdogHandle {
        Self::spawn_with_clock_and_attribution(config, cancel, Arc::new(SystemWatchdogClock), None)
    }

    /// Spawn the watchdog on the current Tokio runtime with an optional stall attribution probe.
    #[must_use]
    pub fn spawn_with_attribution(
        config: StallWatchdogConfig,
        cancel: CancellationToken,
        attribution_provider: Option<AttributionProvider>,
    ) -> StallWatchdogHandle {
        Self::spawn_with_clock_and_attribution(
            config,
            cancel,
            Arc::new(SystemWatchdogClock),
            attribution_provider,
        )
    }

    /// Spawn the watchdog with an injected clock (deterministic tests).
    #[must_use]
    pub fn spawn_with_clock(
        config: StallWatchdogConfig,
        cancel: CancellationToken,
        clock: Arc<dyn WatchdogClock>,
    ) -> StallWatchdogHandle {
        Self::spawn_with_clock_and_attribution(config, cancel, clock, None)
    }

    /// Spawn the watchdog with both an injected clock and an optional attribution probe.
    #[must_use]
    pub fn spawn_with_clock_and_attribution(
        config: StallWatchdogConfig,
        cancel: CancellationToken,
        clock: Arc<dyn WatchdogClock>,
        attribution_provider: Option<AttributionProvider>,
    ) -> StallWatchdogHandle {
        let normalized = config.normalized();
        let metrics = Arc::new(StallWatchdogMetrics::with_attribution(
            normalized,
            attribution_provider,
        ));
        let task_metrics = metrics.clone();
        let task_cancel = cancel.clone();
        let interval = normalized.interval;

        // Anchor the timer schedule and expected monotonic deadline from the same start point.
        let mut expected = clock.now_monotonic() + interval;
        let first_tick = tokio::time::Instant::now() + interval;

        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(first_tick, interval);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    biased;
                    _ = task_cancel.cancelled() => break,
                    _ = ticker.tick() => {
                        let now = clock.now_monotonic();
                        let unix_ms = clock.now_unix_ms();
                        let (next_expected, _) = task_metrics.observe_wakeup(now, expected, unix_ms);
                        expected = next_expected;
                    }
                }
            }
        });

        StallWatchdogHandle {
            metrics,
            cancel,
            task: Some(task),
        }
    }
}

/// Advance `expected` in exact phase-aligned `period` steps matching `MissedTickBehavior::Skip`.
fn next_expected_after(expected: Instant, now: Instant, period: Duration) -> Instant {
    let period_nanos = period.as_nanos().max(1);
    let steps = if now >= expected {
        let lag_nanos = now.saturating_duration_since(expected).as_nanos();
        (lag_nanos / period_nanos).saturating_add(1)
    } else {
        1
    };
    let delta_nanos = steps.saturating_mul(period_nanos);
    if let Ok(secs) = u64::try_from(delta_nanos / 1_000_000_000) {
        let sub_nanos = (delta_nanos % 1_000_000_000) as u32;
        if let Some(next) = expected.checked_add(Duration::new(secs, sub_nanos)) {
            return next;
        }
    }
    now + period
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "stall_watchdog_tests.rs"]
mod tests;
