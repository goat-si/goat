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

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
use goat2_contracts::{
    UsageLedgerAggregate as WireAggregate, UsageLedgerBucket as WireBucket,
    UsageLedgerDailyRow as WireDailyRow, UsageLedgerHourlyRow as WireHourlyRow,
    UsageLedgerModelRow as WireModelRow, UsageLedgerProvider as WireProvider,
    UsageLedgerProviderRow as WireProviderRow, UsageLedgerSessionRow as WireSessionRow,
    UsageLedgerSnapshot as WireSnapshot, UsageLedgerWindow as WireWindow,
};
use serde_json::Value;
use tokio::sync::{Notify, watch};

use super::UsageLedger;
use super::pricing_catalog::{
    CurlPricingFetcher, ModelPriceOverride, PricingCatalog, PricingCatalogStatus, PricingFetcher,
    PricingOverridesFile, parse_litellm_catalog,
};
use super::types::{
    DailyUsageRow, HourlyUsageRow, ModelUsageRow, ProviderUsageRow, SessionUsageRow,
    UsageAggregate, UsageBucketReport, UsageEvent, UsageLedgerConfig, UsageLedgerSnapshot,
    UsageProvider, UsageWindow,
};

/// Default periodic refresh interval while at least one WS subscriber is active.
pub const DEFAULT_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// How long after start a cold idle host waits before its one warm-up scan ([UsageLedgerService::set_cold_warmup]):
/// long enough to keep the scan off the boot path.
pub const DEFAULT_COLD_WARMUP_DELAY: Duration = Duration::from_secs(2);

/// Minimum retry backoff after a failed remote pricing catalog fetch (avoids tight offline retries).
pub const PRICING_REFRESH_ERROR_BACKOFF: Duration = Duration::from_secs(60 * 60);

/// Maximum sessions included per window bucket on the wire to keep WS frames small and bounded.
pub const MAX_WIRE_SESSIONS: usize = 50;

/// Most distinct days a bucket's `by_day` carries on the wire: two years and a day, enough for the
/// all-time calendar while a long history keeps frames bounded. Totals still cover every day.
pub const MAX_WIRE_DAYS: usize = 731;

/// Keeps the rows of the latest [MAX_WIRE_DAYS] distinct days. `rows` is sorted by day.
pub fn cap_wire_days(mut rows: Vec<WireDailyRow>) -> Vec<WireDailyRow> {
    let mut seen = 0usize;
    let mut previous: Option<&str> = None;
    let mut first_kept = 0usize;
    for (index, row) in rows.iter().enumerate().rev() {
        if previous != Some(row.day.as_str()) {
            seen += 1;
            previous = Some(row.day.as_str());
        }
        if seen > MAX_WIRE_DAYS {
            first_kept = index + 1;
            break;
        }
    }
    rows.drain(..first_kept);
    rows
}

/// Keeps the latest [goat2_contracts::MAX_USAGE_LEDGER_HOURLY_ROWS] rows. `rows` is sorted by hour.
pub fn cap_wire_hours(mut rows: Vec<WireHourlyRow>) -> Vec<WireHourlyRow> {
    let excess = rows
        .len()
        .saturating_sub(goat2_contracts::MAX_USAGE_LEDGER_HOURLY_ROWS);
    rows.drain(..excess);
    rows
}

/// How long a ledger may sit unused with no subscriber before the service drops its parsed events.
/// The cursor file holds everything needed to reopen it on the next scan.
pub const DEFAULT_RELEASE_AFTER: Duration = Duration::from_secs(120);

/// Maximum time [`UsageLedgerService::shutdown_and_wait`] waits asynchronously for in-flight
/// blocking ledger workers to unwind after cooperative cancellation is signalled.
const SHUTDOWN_WAIT_BUDGET: Duration = Duration::from_secs(2);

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

    /// Marks the resident ledger used now. With no subscriber this also wakes the idle background
    /// loop, which may be parked with nothing resident and must arm the release timer (a peer's
    /// fresh query or a pricing change opens the ledger without subscribing).
    fn touch_ledger(&self) {
        *self
            .ledger_used_at
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        if self.tx.receiver_count() == 0 {
            self.wake.notify_one();
        }
    }

    /// Everything a released ledger holds must be on disk to reopen: its events (cursor file),
    /// fetched prices (pricing cache) and price overrides. Without any of the three it stays.
    fn releasable(&self) -> bool {
        self.config.cursor_path.is_some()
            && self.config.pricing_cache_path.is_some()
            && self.config.pricing_overrides_path.is_some()
    }

    fn release_after(&self) -> Duration {
        Duration::from_millis(self.release_after_ms.load(Ordering::Acquire))
    }

    fn cold_warmup_delay(&self) -> Option<Duration> {
        match self.cold_warmup_ms.load(Ordering::Acquire) {
            COLD_WARMUP_OFF => None,
            ms => Some(Duration::from_millis(ms)),
        }
    }

    fn idle_for(&self) -> Duration {
        self.ledger_used_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    /// How long the idle background loop waits before trying to release the resident ledger, or
    /// `None` when there is nothing it may release. A ledger already idle past the delay (a
    /// release was refused) waits a full delay again, so a refusal never spins.
    fn release_delay(&self) -> Option<Duration> {
        if !self.releasable() {
            return None;
        }
        let resident = match self.ledger.try_lock() {
            Ok(guard) => guard.is_some(),
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner().is_some(),
            Err(std::sync::TryLockError::WouldBlock) => true,
        };
        if !resident {
            return None;
        }
        let after = self.release_after();
        let remaining = after.saturating_sub(self.idle_for());
        let wait = if remaining.is_zero() {
            after
        } else {
            remaining
        };
        Some(wait.max(Duration::from_millis(10)))
    }

    /// Drops the parsed events when nothing subscribes and the ledger sat unused for the release
    /// delay; the next scan reopens it from the cursor file. A ledger without a cursor file, or
    /// holding state the cursor file lacks and cannot take, stays. Blocking: run off the runtime.
    fn release_if_idle(&self) -> bool {
        if !self.releasable() {
            return false;
        }
        let mut guard = match self.ledger.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return false,
        };
        if self.tx.receiver_count() > 0 || self.idle_for() < self.release_after() {
            return false;
        }
        let Some(ledger) = guard.as_ref() else {
            return false;
        };
        if ledger.is_read_only() {
            return false;
        }
        if self.cursor_unsaved.load(Ordering::Acquire) {
            if let Err(err) = ledger.save_cursor() {
                tracing::debug!(error = %err, "usage ledger kept in memory: cursor save failed");
                return false;
            }
            self.cursor_unsaved.store(false, Ordering::Release);
        }
        let released = guard.take();
        drop(guard);
        drop(released);
        goat2_host_kit::heap::release_free_heap();
        tracing::debug!("usage ledger released: no subscriber and idle");
        true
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

    /// Reads the persisted wire snapshot from SQLite `meta` (< 1ms, no cursor/file scan) and
    /// publishes it to `tx` if the service has not scanned yet. Returns `Some(wire)` when hydrated.
    async fn hydrate_persisted_if_cold(&self) -> Option<WireSnapshot> {
        if self.has_scanned() {
            return Some(self.snapshot());
        }
        if self.inner.persisted_hydrated.load(Ordering::Acquire) {
            return Some(self.snapshot());
        }
        self.inner.config.cursor_path.as_ref()?;
        let blocking_guard = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return None;
        }
        let inner = self.inner.clone();
        let cached = tokio::task::spawn_blocking(move || {
            let _blocking = blocking_guard;
            if inner.is_shutting_down() {
                return None;
            }
            UsageLedger::read_cached_wire_snapshot_fast(&inner.config)
        })
        .await
        .ok()
        .flatten()?;
        // Serialize check + publish against `run_single_flight_scan` and `record_direct_event`
        // so two concurrent hydrations or a direct update can never overwrite newer data with a
        // stale persisted cache.
        let _pub_guard = self
            .inner
            .publish_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !self.has_scanned() && !self.inner.persisted_hydrated.load(Ordering::Acquire) {
            let changed = {
                let prev = self.inner.tx.borrow();
                !snapshots_data_equal(&prev, &cached)
            };
            if changed {
                self.inner.tx.send_replace(cached.clone());
            }
            self.inner.persisted_hydrated.store(true, Ordering::Release);
            Some(cached)
        } else {
            Some(self.snapshot())
        }
    }

    /// Return the multi-window usage snapshot.
    /// - With `refresh: true`, awaits a full-sweep scan that started after this call.
    /// - With `refresh: false`, serves the in-memory snapshot immediately if already scanned, or
    ///   hydrates the persisted SQLite snapshot in < 1ms and kicks off a background incremental
    ///   tail (stale-while-revalidate 0ms first paint); only awaits an initial disk scan when no
    ///   persisted snapshot exists yet.
    pub async fn query(&self, refresh: bool) -> WireSnapshot {
        if refresh {
            self.run_single_flight_scan(true).await
        } else if self.has_scanned() {
            self.snapshot()
        } else if let Some(cached) = self.hydrate_persisted_if_cold().await {
            self.trigger_refresh();
            cached
        } else {
            self.run_single_flight_scan(false).await
        }
    }

    /// Record a completed run's token usage for providers without local session logs (e.g. custom
    /// ACP or `fx` engines), persisting it to SQLite so host restarts never lose it.
    pub fn record_run_token_usage(
        &self,
        driver: &str,
        instance_id: &str,
        thread_id: &str,
        run_id: &str,
        model: &str,
        usage: &goat2_contracts::ThreadTokenUsageSnapshot,
    ) {
        let has_local_log_scanner = matches!(
            driver,
            "codex"
                | "claude"
                | "claudeAgent"
                | "gemini"
                | "antigravity"
                | "opencode"
                | "cursor"
                | "grok"
                | "pi"
                | "omo"
                | "mhc"
                | "muse"
                | "replay"
                | "mock"
                | "fake"
        );
        if has_local_log_scanner {
            return;
        }
        let raw_in = usage.last_input_tokens.or(usage.input_tokens).unwrap_or(0);
        let cache_read = usage
            .last_cached_input_tokens
            .or(usage.cached_input_tokens)
            .unwrap_or(0);
        let raw_out = usage
            .last_output_tokens
            .or(usage.output_tokens)
            .unwrap_or(0);
        let reasoning = usage
            .last_reasoning_output_tokens
            .or(usage.reasoning_output_tokens)
            .unwrap_or(0);
        let input_tokens = raw_in.saturating_sub(cache_read);
        let reasoning_tokens = raw_out.min(reasoning);
        let output_tokens = raw_out.saturating_sub(reasoning_tokens);
        let fallback_input = if input_tokens == 0
            && cache_read == 0
            && output_tokens == 0
            && reasoning_tokens == 0
        {
            usage.last_used_tokens.unwrap_or(0)
        } else {
            input_tokens
        };
        let reported_cost_usd = usage.cost.as_ref().and_then(|c| {
            c.currency
                .eq_ignore_ascii_case("USD")
                .then(|| c.amount.as_f64())
                .flatten()
                .filter(|v| v.is_finite() && *v >= 0.0)
        });
        let tokens = super::types::TokenCounts {
            input_tokens: fallback_input,
            cache_read_tokens: cache_read,
            cache_write_tokens: 0,
            cache_write_5m_tokens: None,
            cache_write_1h_tokens: None,
            output_tokens,
            reasoning_tokens,
        };
        if tokens.is_zero() && reported_cost_usd.is_none() {
            return;
        }
        let model = model.trim();
        let model = if model.is_empty() {
            "unknown".to_owned()
        } else {
            model.to_owned()
        };
        self.record_direct_event(UsageEvent {
            provider: UsageProvider::Other,
            model,
            session_id: thread_id.to_owned(),
            dedup_key: Some(format!("host-run:{thread_id}:{run_id}")),
            timestamp: Some(Utc::now()),
            tokens,
            reported_cost_usd,
            accepted: true,
            credential_header_id: super::refused::credential_header_id(driver, instance_id),
        });
    }

    /// Record a direct engine-emitted usage event (for providers without local session logs),
    /// persisting it to SQLite and refreshing the resident wire snapshot in the background.
    pub fn record_direct_event(&self, event: UsageEvent) {
        if !event.accepted
            || (event.tokens.is_zero() && event.reported_cost_usd.is_none())
            || self.inner.is_shutting_down()
        {
            return;
        }
        let inner = self.inner.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let blocking_guard = BlockingGuard::enter(&self.inner);
            if self.inner.is_shutting_down() {
                return;
            }
            handle.spawn_blocking(move || {
                let _blocking = blocking_guard;
                if inner.is_shutting_down() {
                    return;
                }
                let mut guard = inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
                if inner.is_shutting_down() {
                    return;
                }
                let ledger = guard.get_or_insert_with(|| UsageLedger::open(inner.config.clone()));
                ledger.record_event(event);
                inner.touch_ledger();
                if inner.has_scanned.load(Ordering::Acquire)
                    || inner.persisted_hydrated.load(Ordering::Acquire)
                {
                    let wire = to_wire_snapshot(&ledger.snapshot_local());
                    ledger.save_cached_wire_snapshot(&wire);
                    let _pub_guard = inner.publish_lock.lock().unwrap_or_else(|e| e.into_inner());
                    inner.persisted_hydrated.store(true, Ordering::Release);
                    inner.tx.send_replace(wire);
                }
            });
        } else {
            let mut guard = inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
            let ledger = guard.get_or_insert_with(|| UsageLedger::open(inner.config.clone()));
            ledger.record_event(event);
            inner.touch_ledger();
        }
    }

    /// Bounded usage query for latency-sensitive callers (such as peer `/mesh/usage`):
    /// - When `refresh` is `false`, immediately returns the cached snapshot and kicks off a
    ///   non-blocking background refresh if cold or stale.
    /// - When `refresh` is `true`, awaits a single-flight scan up to `timeout`; if the scan does
    ///   not finish in time, ensures background refresh continues and returns the cached snapshot.
    pub async fn query_bounded(&self, refresh: bool, timeout: Duration) -> WireSnapshot {
        if !refresh {
            return self.snapshot_or_trigger_refresh();
        }
        match tokio::time::timeout(timeout, self.run_single_flight_scan(true)).await {
            Ok(fresh) => fresh,
            Err(_) => {
                self.trigger_refresh();
                self.snapshot()
            }
        }
    }

    /// Validate, persist (when configured), and apply per-host model price overrides,
    /// immediately rebuilding the cached snapshot when a scan has already run.
    pub fn set_pricing_overrides(
        &self,
        overrides: BTreeMap<String, ModelPriceOverride>,
    ) -> Result<(), String> {
        let _blocking = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let mut guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let ledger = guard.get_or_insert_with(|| UsageLedger::open(self.inner.config.clone()));
        self.inner.touch_ledger();
        ledger.set_pricing_overrides(overrides)?;
        if self.has_scanned() && !self.inner.is_shutting_down() {
            let snap = ledger.try_snapshot_local_with_cancel(&self.inner.shutting_down)?;
            let wire = to_wire_snapshot(&snap);
            ledger.save_cached_wire_snapshot(&wire);
            let _pub_guard = self
                .inner
                .publish_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.inner.tx.send_replace(wire);
        }
        Ok(())
    }

    /// Parse per-host pricing overrides from a JSON settings value (accepting either
    /// `{ "overrides": { "<model>": ... } }` or a bare `{ "<model>": ... }` map) and apply them.
    pub fn apply_pricing_overrides_json(&self, raw: &Value) -> Result<(), String> {
        let overrides: BTreeMap<String, ModelPriceOverride> = if raw.get("overrides").is_some() {
            serde_json::from_value::<PricingOverridesFile>(raw.clone())
                .map_err(|err| format!("invalid usage pricing overrides: {err}"))?
                .overrides
        } else {
            serde_json::from_value::<BTreeMap<String, ModelPriceOverride>>(raw.clone())
                .map_err(|err| format!("invalid usage pricing overrides: {err}"))?
        };
        self.set_pricing_overrides(overrides)
    }

    /// Reload per-host pricing overrides from `<data_dir>/usage-pricing-overrides.json` (merged
    /// with static config overrides) and rebuild the cached wire snapshot if already scanned.
    pub fn reload_pricing_overrides_from_disk(&self) -> Result<usize, String> {
        let mut merged = BTreeMap::new();
        if let Some(path) = self.inner.config.pricing_overrides_path.as_deref()
            && let Some(file) = PricingOverridesFile::load(path)
        {
            merged.extend(file.overrides);
        }
        for (model, ov) in &self.inner.config.pricing_overrides {
            if !model.trim().is_empty() && ov.validate().is_ok() {
                merged.insert(model.clone(), ov.clone());
            }
        }
        let count = merged.len();
        self.set_pricing_overrides(merged)?;
        Ok(count)
    }

    /// Refresh the LiteLLM pricing catalog from `url` using `fetcher`, atomically persisting
    /// the cache when configured and rebuilding the cached snapshot if already scanned.
    ///
    /// Network fetch and JSON parsing execute outside the ledger mutex so concurrent scans
    /// and queries are never stalled by remote I/O.
    pub fn refresh_pricing_with(
        &self,
        url: &str,
        fetcher: &dyn PricingFetcher,
    ) -> Result<usize, String> {
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let body = fetcher.fetch(url)?;
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let parsed = parse_litellm_catalog(&body)?;
        let _blocking = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let mut guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let ledger = guard.get_or_insert_with(|| UsageLedger::open(self.inner.config.clone()));
        self.inner.touch_ledger();
        let count = ledger.install_pricing_entries(url, parsed)?;
        if self.has_scanned() && !self.inner.is_shutting_down() {
            let snap = ledger.try_snapshot_local_with_cancel(&self.inner.shutting_down)?;
            let wire = to_wire_snapshot(&snap);
            ledger.save_cached_wire_snapshot(&wire);
            let _pub_guard = self
                .inner
                .publish_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.inner.tx.send_replace(wire);
        }
        Ok(count)
    }

    /// Refresh the LiteLLM pricing catalog asynchronously on Tokio's blocking pool using the
    /// service's configured `pricing_url` and `pricing_fetcher`.
    pub async fn refresh_pricing(&self) -> Result<usize, String> {
        let url = self.inner.config.pricing_url.clone();
        if url.trim().is_empty() {
            return Err("usage pricing URL is empty".to_owned());
        }
        let service = self.clone();
        let fetcher = self.inner.pricing_fetcher.clone();
        tokio::task::spawn_blocking(move || service.refresh_pricing_with(&url, fetcher.as_ref()))
            .await
            .map_err(|err| format!("pricing refresh task failed: {err}"))?
    }

    /// Refresh the LiteLLM pricing catalog if the cache is stale and not currently in-flight or
    /// within the error retry backoff window. Returns `Ok(None)` when skipped.
    pub async fn refresh_pricing_if_stale(&self) -> Result<Option<usize>, String> {
        if self.inner.is_shutting_down() || self.inner.config.pricing_url.trim().is_empty() {
            return Ok(None);
        }
        // Run `pricing_status()` on the blocking pool so an in-progress cold disk scan holding the
        // ledger mutex (or initial pricing cache read from disk) never stalls a Tokio worker.
        let blocking_guard = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return Ok(None);
        }
        let service_for_status = self.clone();
        let cache_stale = tokio::task::spawn_blocking(move || {
            let _blocking = blocking_guard;
            if service_for_status.inner.is_shutting_down() {
                return false;
            }
            service_for_status.pricing_status().cache_stale
        })
        .await
        .unwrap_or(false);
        if !cache_stale || self.inner.is_shutting_down() {
            return Ok(None);
        }
        {
            let last_attempt = self
                .inner
                .last_pricing_attempt
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(at) = *last_attempt
                && at.elapsed() < PRICING_REFRESH_ERROR_BACKOFF
            {
                return Ok(None);
            }
        }
        if self
            .inner
            .pricing_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(None);
        }
        struct PricingBusyGuard<'a>(&'a Inner);
        impl Drop for PricingBusyGuard<'_> {
            fn drop(&mut self) {
                self.0.pricing_in_flight.store(false, Ordering::Release);
            }
        }
        let _busy = PricingBusyGuard(&self.inner);

        match self.refresh_pricing().await {
            Ok(count) => {
                *self
                    .inner
                    .last_pricing_attempt
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                Ok(Some(count))
            }
            Err(err) => {
                *self
                    .inner
                    .last_pricing_attempt
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                Err(err)
            }
        }
    }

    /// Return diagnostic status for the active pricing catalog layers.
    pub fn pricing_status(&self) -> PricingCatalogStatus {
        let guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ledger) = guard.as_ref() {
            ledger.pricing_status()
        } else {
            PricingCatalog::load(&self.inner.config).status()
        }
    }

    async fn pricing_refresh_loop(self) {
        let check_interval = self
            .inner
            .config
            .pricing_cache_ttl
            .min(PRICING_REFRESH_ERROR_BACKOFF)
            .max(Duration::from_secs(60));
        loop {
            if let Err(err) = self.refresh_pricing_if_stale().await {
                tracing::debug!(
                    error = %err,
                    "usage pricing catalog refresh skipped; using cached or pinned defaults"
                );
            }
            tokio::time::sleep(check_interval).await;
        }
    }

    async fn background_loop(self) {
        // Pre-hydrate any persisted SQLite wire snapshot (< 1ms, no filesystem scan) so the first
        // subscriber or peer `/mesh/usage` request paints immediately at 0ms.
        let _ = self.hydrate_persisted_if_cold().await;
        if !self.has_snapshot()
            && let Some(delay) = self.inner.cold_warmup_delay()
        {
            self.warm_up_cold(delay).await;
        }
        loop {
            if self.inner.tx.receiver_count() > 0 {
                if !self.has_scanned() {
                    let _ = self.hydrate_persisted_if_cold().await;
                }
                let explicit = self.inner.explicit_wake.swap(false, Ordering::AcqRel);
                if explicit || !self.has_scanned() {
                    let _ = self.run_single_flight_scan(explicit).await;
                }
                loop {
                    if self.inner.tx.receiver_count() == 0 {
                        break;
                    }
                    tokio::select! {
                        _ = self.inner.wake.notified() => {
                            let explicit = self.inner.explicit_wake.swap(false, Ordering::AcqRel);
                            if explicit
                                || (self.inner.tx.receiver_count() > 0 && !self.has_scanned())
                            {
                                let _ = self.run_single_flight_scan(explicit).await;
                            }
                        }
                        _ = tokio::time::sleep(self.inner.refresh_interval) => {
                            if self.inner.tx.receiver_count() > 0 {
                                let _ = self.run_single_flight_scan(false).await;
                            }
                        }
                    }
                }
            } else {
                match self.inner.release_delay() {
                    None => self.inner.wake.notified().await,
                    Some(delay) => {
                        tokio::select! {
                            _ = self.inner.wake.notified() => {}
                            _ = tokio::time::sleep(delay) => {
                                let blocking_guard = BlockingGuard::enter(&self.inner);
                                if self.inner.is_shutting_down() {
                                    return;
                                }
                                let inner = self.inner.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _blocking = blocking_guard;
                                    inner.release_if_idle()
                                })
                                .await;
                                continue;
                            }
                        }
                    }
                }
                if self.inner.tx.receiver_count() == 0
                    && self.inner.explicit_wake.swap(false, Ordering::AcqRel)
                {
                    let _ = self.run_single_flight_scan(true).await;
                }
            }
        }
    }

    /// Cold-start warm-up ([Self::set_cold_warmup]): a headless host has no subscriber, so without
    /// this it held no totals until a peer's /mesh/usage asked and then waited on a full disk scan.
    /// Waits `delay` (or an earlier wake), then scans once unless a subscriber now drives the
    /// loop. The scan persists its snapshot, so the next restart hydrates instead of scanning; the
    /// idle loop then releases the ledger as usual. The task is aborted on shutdown.
    async fn warm_up_cold(&self, delay: Duration) {
        tokio::select! {
            () = self.inner.wake.notified() => {}
            () = tokio::time::sleep(delay) => {}
        }
        if self.inner.tx.receiver_count() > 0 {
            return;
        }
        let explicit = self.inner.explicit_wake.swap(false, Ordering::AcqRel);
        if explicit || !self.has_snapshot() {
            let _ = self.run_single_flight_scan(explicit).await;
        }
    }

    /// Coalesced single-flight scan: concurrent callers share one `spawn_blocking` scan.
    ///
    /// A `fresh` caller needs a scan that starts after its call, so a scan already in flight may
    /// have read the disk before the caller's writes: it waits for that scan to finish, then runs
    /// or joins the next one. Other callers (background loop, first load) join the in-flight scan.
    async fn run_single_flight_scan(&self, fresh: bool) -> WireSnapshot {
        if self.inner.is_shutting_down() {
            return self.snapshot();
        }
        // Number of finished scans after which this caller's snapshot is good enough.
        let mut needed: Option<u64> = None;
        loop {
            if self.inner.is_shutting_down() {
                return self.snapshot();
            }
            let mut rx = {
                let mut slot = self
                    .inner
                    .in_flight
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let rx = self.inner.scan_done_tx.subscribe();
                if needed.is_some_and(|n| *rx.borrow() >= n) || self.inner.is_shutting_down() {
                    return self.snapshot();
                }
                if !slot.busy {
                    slot.busy = true;
                    slot.started += 1;
                    break;
                }
                needed.get_or_insert(if fresh {
                    slot.started + 1
                } else {
                    slot.started
                });
                rx
            };
            if rx.changed().await.is_err() {
                return self.snapshot();
            }
        }

        struct BusyGuard {
            inner: Arc<Inner>,
            active: bool,
        }
        impl BusyGuard {
            fn complete(&mut self) {
                if self.active {
                    self.active = false;
                    self.inner
                        .in_flight
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .busy = false;
                }
            }
        }
        impl Drop for BusyGuard {
            fn drop(&mut self) {
                if self.active {
                    self.active = false;
                    self.inner
                        .in_flight
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .busy = false;
                    self.inner
                        .scan_done_tx
                        .send_modify(|g| *g = g.wrapping_add(1));
                }
            }
        }
        let busy_guard = BusyGuard {
            inner: self.inner.clone(),
            active: true,
        };
        let blocking_guard = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return self.snapshot();
        }

        let inner = self.inner.clone();
        let scanned = tokio::task::spawn_blocking(move || {
            let _blocking = blocking_guard;
            let mut busy_guard = busy_guard;
            if inner.is_shutting_down() {
                return None;
            }
            let mut guard = inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
            if inner.is_shutting_down() {
                let released = guard.take();
                drop(guard);
                drop(released);
                return None;
            }
            let ledger = guard.get_or_insert_with(|| UsageLedger::open(inner.config.clone()));
            let scan_result = if fresh {
                ledger.scan_with_cancel(&inner.shutting_down)
            } else {
                ledger.scan_incremental_with_cancel(&inner.shutting_down)
            };
            match scan_result {
                Err(err)
                    if err.kind() == std::io::ErrorKind::Interrupted
                        || inner.is_shutting_down() =>
                {
                    tracing::debug!("usage ledger scan cancelled on shutdown");
                    let released = guard.take();
                    drop(guard);
                    drop(released);
                    return None;
                }
                Err(err) => {
                    // Cleared only by a successful save: a later unchanged scan does not save again.
                    inner.cursor_unsaved.store(true, Ordering::Release);
                    tracing::debug!(error = %err, "usage ledger cursor save skipped");
                }
                Ok(_) if inner.is_shutting_down() => {
                    let released = guard.take();
                    drop(guard);
                    drop(released);
                    return None;
                }
                Ok(_) => {}
            }
            inner.touch_ledger();
            #[cfg(test)]
            if let Some(gate) = inner
                .scan_gate
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                gate();
            }
            if inner.is_shutting_down() {
                let released = guard.take();
                drop(guard);
                drop(released);
                return None;
            }
            let snap = ledger.snapshot_local();
            let wire = to_wire_snapshot(&snap);
            ledger.save_cached_wire_snapshot(&wire);
            *inner.last_scan_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            // Release single-flight slot BEFORE publishing to `tx` so a subscriber that wakes on
            // `tx` and immediately calls `query(true)` starts a fresh scan instead of coalescing
            // onto this already-completed pass; keep `ledger` locked across `tx.send_replace` so
            // concurrent `set_pricing_overrides`/`refresh_pricing_with` updates are never
            // overwritten by an older snapshot, and hold `publish_lock` so cold hydration cannot
            // race past and overwrite this fresh snapshot.
            busy_guard.complete();
            {
                let _pub_guard = inner.publish_lock.lock().unwrap_or_else(|e| e.into_inner());
                inner.has_scanned.store(true, Ordering::Release);
                inner.persisted_hydrated.store(true, Ordering::Release);
                let changed = {
                    let prev = inner.tx.borrow();
                    !snapshots_data_equal(&prev, &wire)
                };
                if changed {
                    inner.tx.send_replace(wire.clone());
                }
            }
            inner.scan_done_tx.send_modify(|g| *g = g.wrapping_add(1));
            Some(wire)
        })
        .await;

        match scanned {
            Ok(Some(wire)) => wire,
            Ok(None) | Err(_) => self.snapshot(),
        }
    }
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// [Inner::cold_warmup_ms] value for a host that never warms up by itself.
const COLD_WARMUP_OFF: u64 = u64::MAX;

/// Empty wire snapshot with zeroed aggregates across all four windows.
pub fn empty_wire_snapshot() -> WireSnapshot {
    WireSnapshot {
        generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        today: empty_wire_bucket(WireWindow::Today),
        week_7d: empty_wire_bucket(WireWindow::Week7d),
        month_30d: empty_wire_bucket(WireWindow::Month30d),
        quarter_90d: Some(empty_wire_bucket(WireWindow::Quarter90d)),
        all: empty_wire_bucket(WireWindow::All),
    }
}

pub fn empty_wire_bucket(window: WireWindow) -> WireBucket {
    WireBucket {
        window,
        totals: WireAggregate {
            event_count: 0,
            input_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            output_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 0,
            cache_hit_rate: 0.0,
            estimated_cost_usd: 0.0,
            reported_cost_usd: None,
            effective_cost_usd: 0.0,
            priced_event_count: 0,
            unpriced_event_count: 0,
        },
        by_provider: Vec::new(),
        by_model: Vec::new(),
        by_day: Vec::new(),
        by_session: Vec::new(),
        by_hour: Vec::new(),
    }
}

fn snapshots_data_equal(a: &WireSnapshot, b: &WireSnapshot) -> bool {
    a.today == b.today
        && a.week_7d == b.week_7d
        && a.month_30d == b.month_30d
        && a.quarter_90d == b.quarter_90d
        && a.all == b.all
}

fn clamp_u64(v: u64) -> u64 {
    v.min(MAX_SAFE_WIRE_INTEGER)
}

fn sanitize_fraction(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_non_neg(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 { v } else { 0.0 }
}

fn to_wire_provider(provider: UsageProvider) -> WireProvider {
    match provider {
        UsageProvider::Codex => WireProvider::Codex,
        UsageProvider::Claude => WireProvider::Claude,
        UsageProvider::Gemini => WireProvider::Gemini,
        UsageProvider::Antigravity => WireProvider::Antigravity,
        UsageProvider::OpenCode => WireProvider::OpenCode,
        UsageProvider::Cursor => WireProvider::Cursor,
        UsageProvider::Grok => WireProvider::Grok,
        UsageProvider::Pi => WireProvider::Pi,
        UsageProvider::Omo => WireProvider::Omo,
        UsageProvider::Other => WireProvider::Other,
    }
}

fn to_wire_window(window: UsageWindow) -> WireWindow {
    match window {
        UsageWindow::Today => WireWindow::Today,
        UsageWindow::Week7d => WireWindow::Week7d,
        UsageWindow::Month30d => WireWindow::Month30d,
        UsageWindow::Quarter90d => WireWindow::Quarter90d,
        UsageWindow::All => WireWindow::All,
    }
}

fn to_wire_aggregate(agg: &UsageAggregate) -> WireAggregate {
    WireAggregate {
        event_count: clamp_u64(agg.event_count),
        input_tokens: clamp_u64(agg.input_tokens),
        cache_read_tokens: clamp_u64(agg.cache_read_tokens),
        cache_write_tokens: clamp_u64(agg.cache_write_tokens),
        output_tokens: clamp_u64(agg.output_tokens),
        reasoning_tokens: clamp_u64(agg.reasoning_tokens),
        total_tokens: clamp_u64(agg.total_tokens),
        cache_hit_rate: sanitize_fraction(agg.cache_hit_rate),
        estimated_cost_usd: sanitize_non_neg(agg.estimated_cost_usd),
        reported_cost_usd: agg.reported_cost_usd.map(sanitize_non_neg),
        effective_cost_usd: sanitize_non_neg(agg.effective_cost_usd),
        priced_event_count: clamp_u64(agg.priced_event_count),
        unpriced_event_count: clamp_u64(agg.unpriced_event_count),
    }
}

fn to_wire_bucket(bucket: &UsageBucketReport) -> WireBucket {
    WireBucket {
        window: to_wire_window(bucket.window),
        totals: to_wire_aggregate(&bucket.totals),
        by_provider: bucket
            .by_provider
            .iter()
            .map(|row: &ProviderUsageRow| WireProviderRow {
                provider: to_wire_provider(row.provider),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
        by_model: bucket
            .by_model
            .iter()
            .map(|row: &ModelUsageRow| WireModelRow {
                provider: to_wire_provider(row.provider),
                model: row.model.clone(),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
        by_day: cap_wire_days(
            bucket
                .by_day
                .iter()
                .map(|row: &DailyUsageRow| WireDailyRow {
                    day: row.day.clone(),
                    provider: to_wire_provider(row.provider),
                    session_count: Some(clamp_u64(row.session_count)),
                    aggregate: to_wire_aggregate(&row.aggregate),
                })
                .collect(),
        ),
        by_hour: cap_wire_hours(
            bucket
                .by_hour
                .iter()
                .map(|row: &HourlyUsageRow| WireHourlyRow {
                    hour: row.hour.clone(),
                    provider: to_wire_provider(row.provider),
                    session_count: clamp_u64(row.session_count),
                    aggregate: to_wire_aggregate(&row.aggregate),
                })
                .collect(),
        ),
        by_session: bucket
            .by_session
            .iter()
            .take(MAX_WIRE_SESSIONS)
            .map(|row: &SessionUsageRow| WireSessionRow {
                provider: to_wire_provider(row.provider),
                session_id: row.session_id.clone(),
                models: row.models.clone(),
                first_seen: row
                    .first_seen
                    .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true)),
                last_seen: row
                    .last_seen
                    .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true)),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
    }
}

/// Convert an internal [`UsageLedgerSnapshot`] into the bounded wire [`WireSnapshot`].
pub fn to_wire_snapshot(snapshot: &UsageLedgerSnapshot) -> WireSnapshot {
    WireSnapshot {
        generated_at: snapshot
            .generated_at
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        today: to_wire_bucket(&snapshot.today),
        week_7d: to_wire_bucket(&snapshot.week_7d),
        month_30d: to_wire_bucket(&snapshot.month_30d),
        quarter_90d: Some(to_wire_bucket(&snapshot.quarter_90d)),
        all: to_wire_bucket(&snapshot.all),
    }
}

/// Helper to build a local-timezone snapshot from an existing [`UsageLedger`].
pub fn snapshot_in_local_tz(ledger: &UsageLedger) -> UsageLedgerSnapshot {
    ledger.snapshot_local()
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
