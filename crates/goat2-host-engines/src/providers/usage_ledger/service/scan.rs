//! Single-flight disk scanning, cold persisted hydration, idle ledger release, and direct usage
//! recording for [`super::UsageLedgerService`].

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use chrono::Utc;
use goat2_contracts::UsageLedgerSnapshot as WireSnapshot;

use super::super::UsageLedger;
use super::super::types::{UsageEvent, UsageProvider};
use super::wire::snapshots_data_equal;
use super::{BlockingGuard, COLD_WARMUP_OFF, Inner, UsageLedgerService, to_wire_snapshot};

impl Inner {
    /// Marks the resident ledger used now. With no subscriber this also wakes the idle background
    /// loop, which may be parked with nothing resident and must arm the release timer (a peer's
    /// fresh query or a pricing change opens the ledger without subscribing).
    pub(super) fn touch_ledger(&self) {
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

    /// Replaces the published snapshot if its window totals changed (caller holds `publish_lock`).
    fn publish_if_changed_locked(&self, wire: WireSnapshot) {
        let changed = {
            let prev = self.tx.borrow();
            !snapshots_data_equal(&prev, &wire)
        };
        if changed {
            self.tx.send_replace(wire);
        }
    }
}

impl UsageLedgerService {
    /// Reads the persisted wire snapshot from SQLite `meta` (< 1ms, no cursor/file scan) and
    /// publishes it to `tx` if the service has not scanned yet. Returns `Some(wire)` when hydrated.
    pub(super) async fn hydrate_persisted_if_cold(&self) -> Option<WireSnapshot> {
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
            self.inner.publish_if_changed_locked(cached.clone());
            self.inner.persisted_hydrated.store(true, Ordering::Release);
            self.inner.wire_cache_dirty.store(false, Ordering::Release);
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
        let tokens = super::super::types::TokenCounts {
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
            credential_header_id: super::super::refused::credential_header_id(driver, instance_id),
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
                    let saved = ledger.save_cached_wire_snapshot(&wire);
                    inner.wire_cache_dirty.store(!saved, Ordering::Release);
                    let _pub_guard = inner.publish_lock.lock().unwrap_or_else(|e| e.into_inner());
                    inner.persisted_hydrated.store(true, Ordering::Release);
                    inner.tx.send_replace(wire);
                } else {
                    inner.wire_cache_dirty.store(true, Ordering::Release);
                }
            });
        } else {
            let mut guard = inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
            let ledger = guard.get_or_insert_with(|| UsageLedger::open(inner.config.clone()));
            ledger.record_event(event);
            inner.wire_cache_dirty.store(true, Ordering::Release);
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

    pub(super) async fn background_loop(self) {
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
            // Persist the cached wire snapshot BEFORE marking `has_scanned` / publishing to `tx`
            // so callers observing `has_scanned() == true` always see the persisted row, while
            // skipping redundant SQLite writes on unchanged periodic refreshes.
            let should_persist_cache = {
                let _pub_guard = inner.publish_lock.lock().unwrap_or_else(|e| e.into_inner());
                let dirty_cache = inner.wire_cache_dirty.load(Ordering::Acquire);
                let first_persist = !inner.persisted_hydrated.load(Ordering::Acquire);
                dirty_cache || first_persist || !snapshots_data_equal(&inner.tx.borrow(), &wire)
            };
            if should_persist_cache {
                let saved = ledger.save_cached_wire_snapshot(&wire);
                inner.wire_cache_dirty.store(!saved, Ordering::Release);
            }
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
                inner.publish_if_changed_locked(wire.clone());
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
