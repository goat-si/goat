//! Non-blocking background Usage Ledger service owned by the host.
//!
//! - Zero startup stall: initializes a `watch` channel with an empty snapshot immediately
//!   without touching disk on the calling thread.
//! - Runs all filesystem scans via `tokio::task::spawn_blocking`.
//! - Coalesces concurrent refreshes into a single-flight scan (no scan stampedes).
//! - Refreshes periodically every 60s ONLY while at least one subscriber is active.
//! - Caps `by_session` per bucket to [`MAX_WIRE_SESSIONS`] to keep WebSocket frames bounded.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Local, SecondsFormat, Utc};
use goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
use goat2_contracts::{
    UsageLedgerAggregate as WireAggregate, UsageLedgerBucket as WireBucket,
    UsageLedgerDailyRow as WireDailyRow, UsageLedgerModelRow as WireModelRow,
    UsageLedgerProvider as WireProvider, UsageLedgerProviderRow as WireProviderRow,
    UsageLedgerSessionRow as WireSessionRow, UsageLedgerSnapshot as WireSnapshot,
    UsageLedgerWindow as WireWindow,
};
use tokio::sync::{Notify, watch};

use super::UsageLedger;
use super::pricing_catalog::{
    ModelPriceOverride, PricingCatalog, PricingCatalogStatus, PricingFetcher,
};
use super::types::{
    DailyUsageRow, ModelUsageRow, ProviderUsageRow, SessionUsageRow, UsageAggregate,
    UsageBucketReport, UsageLedgerConfig, UsageLedgerSnapshot, UsageProvider, UsageWindow,
};

/// Default periodic refresh interval while at least one WS subscriber is active.
pub const DEFAULT_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// Maximum sessions included per window bucket on the wire to keep WS frames small and bounded.
pub const MAX_WIRE_SESSIONS: usize = 50;

/// Non-blocking host service wrapping [`UsageLedger`].
#[derive(Clone)]
pub struct UsageLedgerService {
    inner: Arc<Inner>,
}

struct Inner {
    config: UsageLedgerConfig,
    refresh_interval: Duration,
    ledger: Mutex<Option<UsageLedger>>,
    tx: watch::Sender<WireSnapshot>,
    has_scanned: AtomicBool,
    in_flight: Mutex<bool>,
    scan_done_tx: watch::Sender<u64>,
    wake: Notify,
    explicit_wake: AtomicBool,
    bg_task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl UsageLedgerService {
    /// Construct a new service with zero disk I/O on the calling thread.
    pub fn new(config: UsageLedgerConfig) -> Self {
        Self::with_refresh_interval(config, DEFAULT_REFRESH_INTERVAL)
    }

    /// Construct a new service with a custom periodic refresh interval (useful in tests).
    pub fn with_refresh_interval(config: UsageLedgerConfig, refresh_interval: Duration) -> Self {
        let (tx, _) = watch::channel(empty_wire_snapshot());
        let (scan_done_tx, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                config,
                refresh_interval,
                ledger: Mutex::new(None),
                tx,
                has_scanned: AtomicBool::new(false),
                in_flight: Mutex::new(false),
                scan_done_tx,
                wake: Notify::new(),
                explicit_wake: AtomicBool::new(false),
                bg_task: Mutex::new(None),
            }),
        }
    }

    /// Start the single background refresh loop (idempotent). Must be called inside a tokio runtime.
    pub fn start_background(&self) {
        let mut slot = self.inner.bg_task.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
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
    }

    /// Cancel the background refresh task cleanly (called by `Host::shutdown`).
    pub fn shutdown(&self) {
        if let Some(handle) = self
            .inner
            .bg_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.abort();
        }
    }

    /// True once at least one scan has completed.
    pub fn has_scanned(&self) -> bool {
        self.inner.has_scanned.load(Ordering::Acquire)
    }

    /// Return the current cached wire snapshot without blocking.
    pub fn snapshot(&self) -> WireSnapshot {
        self.inner.tx.borrow().clone()
    }

    /// Subscribe to live wire snapshots. Non-blocking: returns the watch receiver immediately
    /// and wakes the background loop so an idle/unscanned loop scans right away and resumes
    /// periodic refreshes while subscribers remain attached.
    pub fn subscribe(&self) -> watch::Receiver<WireSnapshot> {
        let was_idle = self.inner.tx.receiver_count() == 0;
        let rx = self.inner.tx.subscribe();
        self.start_background();
        if was_idle || !self.has_scanned() {
            self.inner.explicit_wake.store(true, Ordering::Release);
        }
        self.inner.wake.notify_one();
        rx
    }

    /// Trigger a non-blocking background refresh (coalesced with any in-flight scan).
    pub fn trigger_refresh(&self) {
        self.start_background();
        self.inner.explicit_wake.store(true, Ordering::Release);
        self.inner.wake.notify_one();
    }

    /// Return the multi-window usage snapshot. Runs a coalesced single-flight `spawn_blocking`
    /// scan when `refresh` is `true` or when no initial scan has completed yet; otherwise returns
    /// the cached snapshot immediately.
    pub async fn query(&self, refresh: bool) -> WireSnapshot {
        if refresh || !self.has_scanned() {
            self.run_single_flight_scan().await
        } else {
            self.snapshot()
        }
    }

    /// Validate, persist (when configured), and apply per-host model price overrides,
    /// immediately rebuilding the cached snapshot when a scan has already run.
    pub fn set_pricing_overrides(
        &self,
        overrides: BTreeMap<String, ModelPriceOverride>,
    ) -> Result<(), String> {
        let mut guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        let ledger = guard.get_or_insert_with(|| UsageLedger::open(self.inner.config.clone()));
        ledger.set_pricing_overrides(overrides)?;
        if self.has_scanned() {
            let wire = to_wire_snapshot(&ledger.snapshot_local());
            self.inner.tx.send_replace(wire);
        }
        Ok(())
    }

    /// Refresh the LiteLLM pricing catalog from `url` using `fetcher`, atomically persisting
    /// the cache when configured and rebuilding the cached snapshot if already scanned.
    pub fn refresh_pricing_with(
        &self,
        url: &str,
        fetcher: &dyn PricingFetcher,
    ) -> Result<usize, String> {
        let mut guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        let ledger = guard.get_or_insert_with(|| UsageLedger::open(self.inner.config.clone()));
        let count = ledger.refresh_pricing_with(url, fetcher)?;
        if self.has_scanned() {
            let wire = to_wire_snapshot(&ledger.snapshot_local());
            self.inner.tx.send_replace(wire);
        }
        Ok(count)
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

    async fn background_loop(self) {
        loop {
            if self.inner.tx.receiver_count() > 0 {
                if !self.has_scanned() || self.inner.explicit_wake.swap(false, Ordering::AcqRel) {
                    let _ = self.run_single_flight_scan().await;
                }
                loop {
                    if self.inner.tx.receiver_count() == 0 {
                        break;
                    }
                    tokio::select! {
                        _ = self.inner.wake.notified() => {
                            if self.inner.explicit_wake.swap(false, Ordering::AcqRel)
                                || (self.inner.tx.receiver_count() > 0 && !self.has_scanned())
                            {
                                let _ = self.run_single_flight_scan().await;
                            }
                        }
                        _ = tokio::time::sleep(self.inner.refresh_interval) => {
                            if self.inner.tx.receiver_count() > 0 {
                                let _ = self.run_single_flight_scan().await;
                            }
                        }
                    }
                }
            } else {
                self.inner.wake.notified().await;
                if self.inner.tx.receiver_count() == 0
                    && self.inner.explicit_wake.swap(false, Ordering::AcqRel)
                {
                    let _ = self.run_single_flight_scan().await;
                }
            }
        }
    }

    /// Coalesced single-flight scan: concurrent callers share one `spawn_blocking` scan.
    async fn run_single_flight_scan(&self) -> WireSnapshot {
        let waiter = {
            let mut busy = self
                .inner
                .in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *busy {
                let mut rx = self.inner.scan_done_tx.subscribe();
                let _ = rx.borrow_and_update();
                Some(rx)
            } else {
                *busy = true;
                None
            }
        };

        if let Some(mut rx) = waiter {
            let _ = rx.changed().await;
            return self.snapshot();
        }

        struct BusyGuard<'a>(&'a Inner);
        impl Drop for BusyGuard<'_> {
            fn drop(&mut self) {
                *self.0.in_flight.lock().unwrap_or_else(|e| e.into_inner()) = false;
                self.0.scan_done_tx.send_modify(|g| *g = g.wrapping_add(1));
            }
        }
        let _guard = BusyGuard(&self.inner);

        let inner = self.inner.clone();
        let scanned = tokio::task::spawn_blocking(move || {
            let mut guard = inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
            let ledger = guard.get_or_insert_with(|| UsageLedger::open(inner.config.clone()));
            if let Err(err) = ledger.scan() {
                tracing::debug!(error = %err, "usage ledger cursor save skipped");
            }
            let snap = ledger.snapshot_local();
            to_wire_snapshot(&snap)
        })
        .await;

        match scanned {
            Ok(wire) => {
                self.inner.has_scanned.store(true, Ordering::Release);
                let changed = {
                    let prev = self.inner.tx.borrow();
                    !snapshots_data_equal(&prev, &wire)
                };
                if changed {
                    self.inner.tx.send_replace(wire.clone());
                }
                wire
            }
            Err(_) => self.snapshot(),
        }
    }
}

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
        by_day: bucket
            .by_day
            .iter()
            .map(|row: &DailyUsageRow| WireDailyRow {
                day: row.day.clone(),
                provider: to_wire_provider(row.provider),
                aggregate: to_wire_aggregate(&row.aggregate),
            })
            .collect(),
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
pub(crate) fn snapshot_in_local_tz(ledger: &UsageLedger) -> UsageLedgerSnapshot {
    super::aggregate::build_snapshot_from_iter_with_tz_and_catalog(
        ledger.raw_events(),
        Utc::now(),
        &Local,
        Some(ledger.pricing_catalog()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn write_codex_session(home: &Path, name: &str, ts: &str, input: u64, output: u64) {
        let dir = home.join(".codex").join("sessions").join("2026").join("12");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.jsonl"));
        let lines = format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{input},\"cached_input_tokens\":0,\"output_tokens\":{output},\"reasoning_output_tokens\":0,\"total_tokens\":{}}}}}}}}}\n",
            input + output
        );
        std::fs::write(path, lines).unwrap();
    }

    #[tokio::test]
    async fn service_zero_startup_stall_and_background_subscribe_and_query() {
        let home = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

        let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
        let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
        // Before any scan, snapshot is immediately empty and cursor file has NOT been touched.
        assert!(!svc.has_scanned());
        assert_eq!(svc.snapshot().all.totals.event_count, 0);
        assert!(!data.path().join("usage-ledger-cursor.json").exists());

        // Subscribe wakes the background task and publishes the populated snapshot.
        let mut rx = svc.subscribe();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if rx.borrow_and_update().all.totals.event_count == 1 {
                    break;
                }
                rx.changed().await.unwrap();
            }
        })
        .await
        .expect("initial background scan published");
        assert!(svc.has_scanned());
        assert_eq!(rx.borrow().all.totals.total_tokens, 500);
        assert_eq!(rx.borrow().today.by_day.len(), 1);

        // Concurrent refresh queries coalesce and pick up newly appended sessions.
        write_codex_session(home.path(), "sess-b", &now_ts, 200, 50);
        let (q1, q2) = tokio::join!(svc.query(true), svc.query(true));
        assert_eq!(q1.all.totals.event_count, 2);
        assert_eq!(q2.all.totals.event_count, 2);
        assert_eq!(q1.all.totals.total_tokens, 750);

        svc.shutdown();
    }

    #[tokio::test]
    async fn service_resumes_refresh_after_all_subscribers_leave_and_resubscribe() {
        let home = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        write_codex_session(home.path(), "sess-1", &now_ts, 300, 100);

        let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
        let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_millis(100));

        // 1. First subscriber sees initial scan (1 event).
        let mut rx1 = svc.subscribe();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if rx1.borrow_and_update().all.totals.event_count == 1 {
                    break;
                }
                rx1.changed().await.unwrap();
            }
        })
        .await
        .expect("initial scan published");

        // 2. Drop the only subscriber and allow the background loop to park with 0 receivers.
        drop(rx1);
        tokio::time::sleep(Duration::from_millis(250)).await;

        // 3. Append a new session while parked, then subscribe again: must wake and scan automatically.
        write_codex_session(home.path(), "sess-2", &now_ts, 500, 200);
        let mut rx2 = svc.subscribe();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if rx2.borrow_and_update().all.totals.event_count == 2 {
                    break;
                }
                rx2.changed().await.unwrap();
            }
        })
        .await
        .expect("resubscribe woke parked background loop and scanned new session");
        assert_eq!(rx2.borrow().all.totals.total_tokens, 1100);

        // 4. Periodic refresh must also continue firing while rx2 stays subscribed.
        write_codex_session(home.path(), "sess-3", &now_ts, 150, 50);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if rx2.borrow_and_update().all.totals.event_count == 3 {
                    break;
                }
                rx2.changed().await.unwrap();
            }
        })
        .await
        .expect("periodic refresh continued after resubscribe");
        assert_eq!(rx2.borrow().all.totals.total_tokens, 1300);

        svc.shutdown();
    }

    #[test]
    fn to_wire_snapshot_caps_sessions_at_fifty() {
        let now = Utc::now();
        let mut events = Vec::new();
        for idx in 0..75u64 {
            events.push(super::super::types::UsageEvent {
                provider: UsageProvider::Codex,
                model: "gpt-5.4".to_owned(),
                session_id: format!("sess-{idx:03}"),
                dedup_key: None,
                timestamp: Some(now),
                tokens: super::super::types::TokenCounts {
                    input_tokens: 10 + idx,
                    output_tokens: 5,
                    ..Default::default()
                },
                reported_cost_usd: None,
            });
        }
        let internal = super::super::aggregate::build_snapshot(&events, now);
        assert_eq!(internal.all.by_session.len(), 75);
        let wire = to_wire_snapshot(&internal);
        assert_eq!(wire.all.by_session.len(), MAX_WIRE_SESSIONS);
        assert_eq!(wire.all.totals.event_count, 75);
    }
}
