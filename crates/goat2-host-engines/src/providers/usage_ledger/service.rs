//! Non-blocking background Usage Ledger service owned by the host.
//!
//! - Zero startup stall: initializes a `watch` channel with an empty snapshot immediately
//!   without touching disk on the calling thread.
//! - Runs all filesystem scans via `tokio::task::spawn_blocking`.
//! - Coalesces concurrent refreshes into a single-flight scan (no scan stampedes).
//! - Refreshes periodically every 60s ONLY while at least one subscriber is active.
//! - Caps `by_session` per bucket to [`MAX_WIRE_SESSIONS`] to keep WebSocket frames bounded.
//! - Caps `by_day` to the latest [`MAX_WIRE_DAYS`] days and `by_hour` to
//!   [`goat2_contracts::MAX_USAGE_LEDGER_HOURLY_ROWS`] rows, for the same reason.
//! - Holds the parsed events in memory only while they are used: with no subscriber, a ledger left
//!   unused for [`DEFAULT_RELEASE_AFTER`] is dropped and reopened from the cursor file by the next
//!   scan (PERF-P0-02; 128K events held ~47 MB live plus allocator retention).
//! - Optionally warms up a cold headless host: with no subscriber and no persisted snapshot, one
//!   scan runs [DEFAULT_COLD_WARMUP_DELAY] after start, so peers reading /mesh/usage get real
//!   totals instead of waiting on a first full scan.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(test)]
use chrono::{SecondsFormat, Utc};
use goat2_contracts::UsageLedgerSnapshot as WireSnapshot;
use tokio::sync::{Notify, watch};

use super::UsageLedger;
use super::pricing_catalog::{CurlPricingFetcher, PricingFetcher};
use super::types::UsageLedgerConfig;
#[cfg(test)]
use super::types::UsageProvider;

mod pricing;
mod scan;
mod wire;

pub use pricing::PRICING_REFRESH_ERROR_BACKOFF;
pub use wire::{
    MAX_WIRE_DAYS, MAX_WIRE_SESSIONS, cap_wire_days, cap_wire_hours, empty_wire_bucket,
    empty_wire_snapshot, snapshot_in_local_tz, to_wire_snapshot,
};

/// Default periodic refresh interval while at least one WS subscriber is active.
pub const DEFAULT_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// How long after start a cold idle host waits before its one warm-up scan ([UsageLedgerService::set_cold_warmup]):
/// long enough to keep the scan off the boot path.
pub const DEFAULT_COLD_WARMUP_DELAY: Duration = Duration::from_secs(2);

/// How long a ledger may sit unused with no subscriber before the service drops its parsed events.
/// The cursor file holds everything needed to reopen it on the next scan.
pub const DEFAULT_RELEASE_AFTER: Duration = Duration::from_secs(120);

/// Maximum time [`UsageLedgerService::shutdown_and_wait`] waits asynchronously for in-flight
/// blocking ledger workers to unwind after cooperative cancellation is signalled.
const SHUTDOWN_WAIT_BUDGET: Duration = Duration::from_secs(2);

/// [Inner::cold_warmup_ms] value for a host that never warms up by itself.
const COLD_WARMUP_OFF: u64 = u64::MAX;

/// Non-blocking host service wrapping [`UsageLedger`].
#[derive(Clone)]
pub struct UsageLedgerService {
    inner: Arc<Inner>,
}

struct Inner {
    config: UsageLedgerConfig,
    refresh_interval: Duration,
    pricing_fetcher: Arc<dyn PricingFetcher>,
    pricing_auto_refresh: bool,
    ledger: Mutex<Option<UsageLedger>>,
    /// Idle time after which a ledger nobody subscribes to is released (milliseconds).
    release_after_ms: AtomicU64,
    /// Delay before a cold idle host scans once by itself (milliseconds); [COLD_WARMUP_OFF] = off.
    cold_warmup_ms: AtomicU64,
    /// When the resident ledger was last used (opened, scanned, repriced).
    ledger_used_at: Mutex<Instant>,
    /// The last cursor save failed: the resident ledger holds state the cursor file lacks.
    cursor_unsaved: AtomicBool,
    tx: watch::Sender<WireSnapshot>,
    /// Serializes `has_scanned`/`persisted_hydrated` checks and `tx.send_replace` so cold
    /// persisted hydration can never race past and overwrite a fresh scan's published snapshot.
    publish_lock: Mutex<()>,
    has_scanned: AtomicBool,
    persisted_hydrated: AtomicBool,
    /// True whenever the SQLite `cached_wire_snapshot` row may be missing, invalidated (e.g.
    /// pricing change before first scan), or failed a prior save attempt so the next scan
    /// re-persists it even if in-memory snapshot totals are unchanged.
    wire_cache_dirty: AtomicBool,
    last_scan_at: Mutex<Option<Instant>>,
    in_flight: Mutex<ScanSlot>,
    /// Number of scans that have finished; bumped once per started scan after it publishes.
    scan_done_tx: watch::Sender<u64>,
    wake: Notify,
    explicit_wake: AtomicBool,
    bg_task: Mutex<Option<tokio::task::AbortHandle>>,
    bg_pricing_task: Mutex<Option<tokio::task::AbortHandle>>,
    pricing_in_flight: AtomicBool,
    last_pricing_attempt: Mutex<Option<Instant>>,
    /// Set by `shutdown()` so in-flight scans cancel cooperatively and no new scans start.
    shutting_down: AtomicBool,
    /// Number of active ledger-touching `spawn_blocking` workers; reaches 0 when all have unwound.
    active_blocking: AtomicUsize,
    /// Notified whenever `active_blocking` drops to 0.
    workers_done: Notify,
    /// Test hook run once by the next scan after it has read the disk, before it publishes.
    #[cfg(test)]
    scan_gate: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// RAII tracker for an active ledger-touching `spawn_blocking` worker.
struct BlockingGuard(Arc<Inner>);

impl BlockingGuard {
    fn enter(inner: &Arc<Inner>) -> Self {
        inner.active_blocking.fetch_add(1, Ordering::SeqCst);
        Self(inner.clone())
    }
}

impl Drop for BlockingGuard {
    fn drop(&mut self) {
        if self.0.active_blocking.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.workers_done.notify_waiters();
        }
    }
}

impl Inner {
    #[inline]
    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }
}

/// Single-flight scan state: whether a scan runs and how many scans have started.
#[derive(Default)]
struct ScanSlot {
    busy: bool,
    started: u64,
}

impl UsageLedgerService {
    /// Construct a new service with zero disk I/O on the calling thread.
    pub fn new(config: UsageLedgerConfig) -> Self {
        Self::with_refresh_interval(config, DEFAULT_REFRESH_INTERVAL)
    }

    /// Construct a new service with a custom periodic refresh interval (useful in tests).
    pub fn with_refresh_interval(config: UsageLedgerConfig, refresh_interval: Duration) -> Self {
        let pricing_auto_refresh = config.pricing_auto_refresh;
        Self::build(
            config,
            refresh_interval,
            Arc::new(CurlPricingFetcher),
            pricing_auto_refresh,
        )
    }

    /// Construct a new service with a custom periodic refresh interval and injectable
    /// [`PricingFetcher`] (enables background pricing refresh using the supplied fetcher).
    pub fn with_refresh_interval_and_fetcher(
        config: UsageLedgerConfig,
        refresh_interval: Duration,
        pricing_fetcher: Arc<dyn PricingFetcher>,
    ) -> Self {
        Self::build(config, refresh_interval, pricing_fetcher, true)
    }

    fn build(
        config: UsageLedgerConfig,
        refresh_interval: Duration,
        pricing_fetcher: Arc<dyn PricingFetcher>,
        pricing_auto_refresh: bool,
    ) -> Self {
        let (tx, _) = watch::channel(empty_wire_snapshot());
        let (scan_done_tx, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                config,
                refresh_interval,
                pricing_fetcher,
                pricing_auto_refresh,
                ledger: Mutex::new(None),
                release_after_ms: AtomicU64::new(duration_ms(DEFAULT_RELEASE_AFTER)),
                cold_warmup_ms: AtomicU64::new(COLD_WARMUP_OFF),
                ledger_used_at: Mutex::new(Instant::now()),
                cursor_unsaved: AtomicBool::new(false),
                tx,
                publish_lock: Mutex::new(()),
                has_scanned: AtomicBool::new(false),
                persisted_hydrated: AtomicBool::new(false),
                wire_cache_dirty: AtomicBool::new(true),
                last_scan_at: Mutex::new(None),
                in_flight: Mutex::new(ScanSlot::default()),
                scan_done_tx,
                wake: Notify::new(),
                explicit_wake: AtomicBool::new(false),
                bg_task: Mutex::new(None),
                bg_pricing_task: Mutex::new(None),
                pricing_in_flight: AtomicBool::new(false),
                last_pricing_attempt: Mutex::new(None),
                shutting_down: AtomicBool::new(false),
                active_blocking: AtomicUsize::new(0),
                workers_done: Notify::new(),
                #[cfg(test)]
                scan_gate: Mutex::new(None),
            }),
        }
    }

    /// Start the single background refresh loop (idempotent). Must be called inside a tokio runtime.
    pub fn start_background(&self) {
        if self.inner.is_shutting_down() {
            return;
        }
        let mut slot = self.inner.bg_task.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() || self.inner.is_shutting_down() {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let service = self.clone();
        let handle = tokio::spawn(async move {
            service.background_loop().await;
        });
        *slot = Some(handle.abort_handle());
        drop(slot);

        if self.inner.pricing_auto_refresh {
            self.start_pricing_refresh();
        }
    }

    /// Start the non-blocking background LiteLLM pricing refresh task (idempotent).
    ///
    /// Offline hosts degrade gracefully to cached or pinned pricing without failing startup.
    pub fn start_pricing_refresh(&self) {
        if self.inner.is_shutting_down() || self.inner.config.pricing_url.trim().is_empty() {
            return;
        }
        let mut slot = self
            .inner
            .bg_pricing_task
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.is_some() || self.inner.is_shutting_down() {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let service = self.clone();
        let handle = tokio::spawn(async move {
            service.pricing_refresh_loop().await;
        });
        *slot = Some(handle.abort_handle());
    }

    /// Signal cooperative cancellation for any in-flight blocking scan and abort the background
    /// refresh and pricing loops cleanly.
    pub fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        self.inner.wake.notify_waiters();
        if let Some(handle) = self
            .inner
            .bg_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.abort();
        }
        if let Some(handle) = self
            .inner
            .bg_pricing_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.abort();
        }
    }

    /// Signal cooperative cancellation and wait asynchronously (bounded by
    /// [`SHUTDOWN_WAIT_BUDGET`], zero polling) for in-flight blocking ledger workers to unwind,
    /// then drop any resident ledger cleanly off the async worker thread so SQLite records a clean
    /// close before `Host::shutdown` returns.
    pub async fn shutdown_and_wait(&self) {
        self.shutdown();
        let deadline = tokio::time::Instant::now() + SHUTDOWN_WAIT_BUDGET;
        loop {
            let notified = self.inner.workers_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.inner.active_blocking.load(Ordering::SeqCst) == 0 {
                break;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                tracing::warn!(
                    active = self.inner.active_blocking.load(Ordering::SeqCst),
                    "usage ledger blocking workers did not finish within shutdown budget"
                );
                return;
            }
        }
        let resident = match self.inner.ledger.try_lock() {
            Ok(mut guard) => guard.take(),
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner().take(),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        if let Some(ledger) = resident {
            let _ = tokio::time::timeout_at(
                deadline,
                tokio::task::spawn_blocking(move || drop(ledger)),
            )
            .await;
        }
    }

    /// True once [`Self::shutdown`] or [`Self::shutdown_and_wait`] has signalled cancellation.
    #[cfg(any(test, feature = "test-support"))]
    pub fn is_shutting_down(&self) -> bool {
        self.inner.is_shutting_down()
    }

    /// Sets how long a ledger with no subscriber may sit unused before its events are released.
    pub fn set_release_after(&self, after: Duration) {
        self.inner
            .release_after_ms
            .store(duration_ms(after), Ordering::Release);
        self.inner.wake.notify_one();
    }

    /// Turns on the cold-start warm-up: when the background loop starts with no snapshot (no scan
    /// and nothing persisted to hydrate) and nobody subscribes, it scans once by itself after
    /// `delay`, so a headless host has real totals before a peer's /mesh/usage asks. `None` (the
    /// default) keeps a cold idle host unscanned. Call before [Self::start_background].
    pub fn set_cold_warmup(&self, delay: Option<Duration>) {
        self.inner.cold_warmup_ms.store(
            delay.map_or(COLD_WARMUP_OFF, |d| duration_ms(d).min(COLD_WARMUP_OFF - 1)),
            Ordering::Release,
        );
    }

    /// True while the parsed events are held in memory.
    pub fn ledger_resident(&self) -> bool {
        self.inner
            .ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// True once at least one scan has completed.
    pub fn has_scanned(&self) -> bool {
        self.inner.has_scanned.load(Ordering::Acquire)
    }

    /// True when no scan has completed yet or the last completed scan is older than
    /// `refresh_interval`.
    pub fn is_stale(&self) -> bool {
        if !self.has_scanned() {
            return true;
        }
        let guard = self
            .inner
            .last_scan_at
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match *guard {
            Some(at) => at.elapsed() >= self.inner.refresh_interval,
            None => true,
        }
    }

    /// Return the current cached wire snapshot without blocking.
    pub fn snapshot(&self) -> WireSnapshot {
        self.inner.tx.borrow().clone()
    }

    /// Return the cached wire snapshot immediately and trigger a non-blocking background refresh
    /// if the cache is cold or stale. Ideal for latency-bounded peer `/mesh/usage` requests.
    pub fn snapshot_or_trigger_refresh(&self) -> WireSnapshot {
        let cached = self.snapshot();
        if self.is_stale() {
            self.trigger_refresh();
        }
        cached
    }

    /// Subscribe to live wire snapshots. Non-blocking: returns the watch receiver immediately
    /// and wakes the background loop so a cold, idle, or stale loop scans right away and resumes
    /// periodic refreshes while subscribers remain attached.
    pub fn subscribe(&self) -> watch::Receiver<WireSnapshot> {
        let was_idle = self.inner.tx.receiver_count() == 0;
        let rx = self.inner.tx.subscribe();
        self.start_background();
        if was_idle || self.is_stale() {
            self.inner.explicit_wake.store(true, Ordering::Release);
        }
        self.inner.wake.notify_one();
        rx
    }

    /// Trigger a non-blocking background refresh: the background loop runs a scan that starts
    /// after this call (coalesced with other fresh requests).
    pub fn trigger_refresh(&self) {
        self.start_background();
        self.inner.explicit_wake.store(true, Ordering::Release);
        self.inner.wake.notify_one();
    }

    /// True when a persisted snapshot was hydrated from SQLite on cold startup before the first
    /// filesystem scan finished.
    pub fn has_persisted_snapshot(&self) -> bool {
        self.inner.persisted_hydrated.load(Ordering::Acquire)
    }

    /// True once the service holds real totals: a completed scan or a hydrated persisted snapshot
    /// (what a peer's /mesh/usage waits for before it answers).
    pub fn has_snapshot(&self) -> bool {
        self.has_scanned() || self.has_persisted_snapshot()
    }
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
