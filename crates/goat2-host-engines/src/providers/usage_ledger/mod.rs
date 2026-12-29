//! Host-internal incremental Usage Ledger (P6-U / P6-U2, PERF-P1-02).
//!
//! Incrementally scans CLI session logs across Codex, Claude, Antigravity,
//! OpenCode (legacy JSON + SQLite) and Grok, persists byte-offset cursors, file identity
//! state and parsed events in `<data_dir>/usage-ledger-cursor.sqlite3` (imported once from any
//! legacy `usage-ledger-cursor.json`, which is unlinked once migrated unless legacy export is
//! opted in), collapses `>90d` raw events into durable rollup buckets, calculates per-model
//! USD costs via a layered LiteLLM-compatible pricing catalog (per-host overrides > cached
//! LiteLLM catalog > pinned offline defaults), aggregates usage across `today`, `7d`, `30d`,
//! `90d`, and `all` windows, and supports deterministic Pen Fleet multi-host rollups.

pub mod aggregate;
mod antigravity_proto;
mod archive;
pub mod cursor;
pub mod fleet;
mod ledger_db;
mod ledger_db_import;
mod ledger_db_query;
mod ledger_db_rollup;
pub mod pricing;
pub mod pricing_catalog;
mod provider_scanners;
mod refused;
pub mod scanner;
pub mod service;
pub mod stored_receipt;
pub mod types;

#[cfg(test)]
mod ledger_db_tests;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, OnceLock};

pub use aggregate::{
    aggregate_window, aggregate_window_with_catalog, aggregate_window_with_day_start,
    aggregate_window_with_day_start_and_catalog, aggregate_window_with_tz,
    aggregate_window_with_tz_and_catalog, build_snapshot, build_snapshot_from_iter,
    build_snapshot_from_iter_with_catalog, build_snapshot_from_iter_with_day_start,
    build_snapshot_from_iter_with_day_start_and_catalog, build_snapshot_from_iter_with_tz,
    build_snapshot_from_iter_with_tz_and_catalog, deduplicate_events, start_of_day_in_tz,
    window_contains, window_contains_with_day_start,
};
use chrono::{DateTime, Local, TimeZone, Utc};
pub use cursor::{
    CURSOR_SCHEMA_VERSION, CodexCumulativeTotals, CursorStore, FileCursor, FileParserState,
    HEAD_HASH_MAX_BYTES,
};
pub use fleet::{
    FleetHostUsageEntry, FleetUsageReachability, FleetUsageRollup, build_fleet_rollup,
    merge_wire_aggregates, merge_wire_buckets, merge_wire_snapshots,
};
pub use pricing::{
    CatalogModelPricing, ContextTierPricing, CostBreakdown, CostCalculation, CurlPricingFetcher,
    DEFAULT_LITELLM_PRICING_URL, DEFAULT_PRICING_CACHE_TTL, ModelPriceOverride, ModelPricing,
    PricingCacheFile, PricingCatalog, PricingCatalogStatus, PricingFetcher, PricingOverridesFile,
    calculate_cost, calculate_cost_with_catalog, estimate_cost, estimate_cost_with_catalog,
    lookup_pricing, normalize_model_slug, parse_litellm_catalog, sanitize_reported_cost,
};
pub use service::{
    DEFAULT_COLD_WARMUP_DELAY, DEFAULT_REFRESH_INTERVAL, MAX_WIRE_SESSIONS, UsageLedgerService,
    empty_wire_bucket, empty_wire_snapshot, to_wire_snapshot,
};
pub use types::{
    DailyUsageRow, ModelUsageRow, ProviderUsageRow, ScanStats, SessionUsageRow, TokenCounts,
    UsageAggregate, UsageBucketReport, UsageEvent, UsageLedgerConfig, UsageLedgerSnapshot,
    UsageProvider, UsageWindow,
};

/// The legacy cursor file for read-only mode, never through a symlink (an empty store then).
fn load_legacy_no_follow(path: &std::path::Path) -> CursorStore {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            tracing::warn!(path = %path.display(), "usage ledger cursor file is a symlink; ignored");
            CursorStore::default()
        }
        _ => CursorStore::load(path),
    }
}

use aggregate::{SnapshotAccumulator, WindowAccumulator, infer_offset_from_day_start};
use ledger_db::{DbScanError, LedgerDb};

/// Where a ledger's parsed events live.
#[derive(Debug)]
enum Backend {
    /// Every event resident in [`CursorStore`]; nothing is written. Used without a cursor path, and
    /// read-only (with the legacy file loaded) when the database cannot be used.
    Memory,
    /// Events in SQLite; the store holds cursor metadata only.
    Database(Box<LedgerDb>),
}

/// Incremental CLI usage scanner, cursor cache, layered pricing catalog, and multi-window aggregator.
#[derive(Debug)]
pub struct UsageLedger {
    config: UsageLedgerConfig,
    store: CursorStore,
    pricing: PricingCatalog,
    /// Optional in-memory events recorded directly by host engines (for example
    /// providers without local session logs).
    direct_events: Vec<UsageEvent>,
    backend: Backend,
    /// Database mode: every stored event, loaded only when [`Self::raw_events`] is called.
    raw_cache: OnceLock<Vec<UsageEvent>>,
    /// Database mode: the last snapshot built, returned if a later query fails.
    last_snapshot: Mutex<Option<UsageLedgerSnapshot>>,
}

impl UsageLedger {
    fn with_backend(config: UsageLedgerConfig, store: CursorStore, backend: Backend) -> Self {
        let pricing = PricingCatalog::load(&config);
        Self {
            config,
            store,
            pricing,
            direct_events: Vec::new(),
            backend,
            raw_cache: OnceLock::new(),
            last_snapshot: Mutex::new(None),
        }
    }

    /// Open a usage ledger from `config`: the SQLite store next to `config.cursor_path` (imported from
    /// the legacy cursor file on first use) and pricing cache/overrides when present. If the database
    /// cannot be used the ledger runs read-only from the legacy cursor file for this open.
    pub fn open(config: UsageLedgerConfig) -> Self {
        let Some(path) = config.cursor_path.clone() else {
            return Self::with_backend(config, CursorStore::default(), Backend::Memory);
        };
        match LedgerDb::open(&path) {
            Ok((db, store)) => Self::with_backend(config, store, Backend::Database(Box::new(db))),
            Err(reason) => {
                tracing::warn!(%reason, "usage ledger database unavailable; read-only until restart");
                Self::with_backend(config, load_legacy_no_follow(&path), Backend::Memory)
            }
        }
    }

    /// Create an in-memory-only usage ledger that never reads or writes cursor or pricing files.
    pub fn in_memory(mut config: UsageLedgerConfig) -> Self {
        config.data_dir = None;
        config.cursor_path = None;
        config.pricing_cache_path = None;
        config.pricing_overrides_path = None;
        Self::with_backend(config, CursorStore::default(), Backend::Memory)
    }

    /// True when parsed events are stored in SQLite rather than held in memory.
    pub fn uses_database(&self) -> bool {
        matches!(self.backend, Backend::Database(_))
    }

    /// True when this ledger should persist but its database could not be used at open: its scans exist
    /// only in memory, so it must not be dropped while the host runs (the next host start tries the
    /// database again). Switching to the database mid-run could drop scans of logs deleted meanwhile.
    pub fn is_read_only(&self) -> bool {
        matches!(self.backend, Backend::Memory) && self.config.cursor_path.is_some()
    }

    /// Access the ledger's configuration.
    pub fn config(&self) -> &UsageLedgerConfig {
        &self.config
    }

    /// Access the current per-file cursor store (in database mode: metadata, events not loaded).
    pub fn cursor_store(&self) -> &CursorStore {
        &self.store
    }

    /// Access the active layered pricing catalog.
    pub fn pricing_catalog(&self) -> &PricingCatalog {
        &self.pricing
    }

    /// Mutably access the active layered pricing catalog.
    pub fn pricing_catalog_mut(&mut self) -> &mut PricingCatalog {
        &mut self.pricing
    }

    /// Return diagnostic status of the active pricing catalog layers.
    pub fn pricing_status(&self) -> PricingCatalogStatus {
        self.pricing.status()
    }

    /// Validate, persist (when `pricing_overrides_path` is configured), and install per-host
    /// model price overrides.
    pub fn set_pricing_overrides(
        &mut self,
        overrides: BTreeMap<String, ModelPriceOverride>,
    ) -> Result<(), String> {
        for (model, ov) in &overrides {
            if model.trim().is_empty() {
                return Err("pricing override model name cannot be empty".to_owned());
            }
            ov.validate()?;
        }
        if let Some(path) = self.config.pricing_overrides_path.as_deref() {
            let file = PricingOverridesFile {
                overrides: overrides.clone(),
            };
            file.save_atomic(path)
                .map_err(|err| format!("failed to persist pricing overrides: {err}"))?;
        }
        let res = self.pricing.set_overrides(overrides);
        if res.is_ok()
            && let Backend::Database(db) = &self.backend
        {
            db.invalidate_cached_wire_snapshot();
        }
        res
    }

    /// Refresh the LiteLLM pricing catalog from `url` using `fetcher`, atomically persisting
    /// to `config.pricing_cache_path` when configured.
    pub fn refresh_pricing_with(
        &mut self,
        url: &str,
        fetcher: &dyn PricingFetcher,
    ) -> Result<usize, String> {
        let res =
            self.pricing
                .refresh_remote(url, fetcher, self.config.pricing_cache_path.as_deref());
        if res.is_ok()
            && let Backend::Database(db) = &self.backend
        {
            db.invalidate_cached_wire_snapshot();
        }
        res
    }

    /// Install a pre-fetched, parsed LiteLLM pricing catalog and atomically persist to
    /// `config.pricing_cache_path` when configured.
    pub fn install_pricing_entries(
        &mut self,
        url: &str,
        entries: BTreeMap<String, CatalogModelPricing>,
    ) -> Result<usize, String> {
        let res = self.pricing.install_remote_entries(
            url,
            entries,
            self.config.pricing_cache_path.as_deref(),
        );
        if res.is_ok()
            && let Backend::Database(db) = &self.backend
        {
            db.invalidate_cached_wire_snapshot();
        }
        res
    }

    /// Record a direct [`UsageEvent`] (for providers without local session logs). In database mode
    /// the event is persisted in SQLite (`active = -1` cursor slot) and incrementally merged into
    /// materialized rollups so it survives host restarts and idle releases.
    pub fn record_event(&mut self, event: UsageEvent) {
        if event.accepted && (!event.tokens.is_zero() || event.reported_cost_usd.is_some()) {
            self.raw_cache = OnceLock::new();
            if let Backend::Database(db) = &mut self.backend {
                if let Err(err) = db.append_direct_event(&event, &self.pricing) {
                    tracing::warn!(error = %err, "persisting direct usage event failed; keeping in memory");
                    self.direct_events.push(event);
                }
            } else {
                self.direct_events.push(event);
            }
        }
    }

    /// Run an incremental scan pass. Kept for callers of the JSON cursor era, which saved later with
    /// [`Self::save_cursor`]: in database mode the scan commits like [`Self::scan`] (the database is the
    /// only store; the JSON file is never written); without a database nothing is written. Errors
    /// are logged.
    pub fn scan_without_save(&mut self) -> ScanStats {
        self.scan().unwrap_or_else(|err| {
            tracing::warn!(error = %err, "usage ledger scan not committed");
            ScanStats::default()
        })
    }

    /// Run an incremental scan pass and persist it: in database mode one transaction that loads and
    /// writes only the files that changed (nothing is committed on error). Without a database
    /// nothing is written.
    pub fn scan(&mut self) -> std::io::Result<ScanStats> {
        self.scan_with_mode(true, &scanner::NEVER_CANCELLED)
    }

    /// Like [`Self::scan`], checking `cancel` cooperatively across discovery, file reads, and
    /// database work; returns `ErrorKind::Interrupted` if cancelled, rolling back uncommitted
    /// SQLite writes cleanly.
    pub fn scan_with_cancel(&mut self, cancel: &AtomicBool) -> std::io::Result<ScanStats> {
        self.scan_with_mode(true, cancel)
    }

    /// Run a fast incremental tail scan that skips unchanged historical `YYYY/MM/DD` directories
    /// whose mtimes match the persisted directory cache.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn scan_incremental(&mut self) -> std::io::Result<ScanStats> {
        self.scan_with_mode(false, &scanner::NEVER_CANCELLED)
    }

    /// Like [`Self::scan_incremental`], checking `cancel` cooperatively and rolling back
    /// uncommitted SQLite writes cleanly if interrupted.
    pub(crate) fn scan_incremental_with_cancel(
        &mut self,
        cancel: &AtomicBool,
    ) -> std::io::Result<ScanStats> {
        self.scan_with_mode(false, cancel)
    }

    fn scan_with_mode(
        &mut self,
        full_sweep: bool,
        cancel: &AtomicBool,
    ) -> std::io::Result<ScanStats> {
        self.raw_cache = OnceLock::new();
        match &mut self.backend {
            Backend::Database(db) => db
                .scan_with_mode(
                    &mut self.store,
                    &self.config,
                    Some(&self.pricing),
                    full_sweep,
                    cancel,
                )
                .map(|(stats, _)| stats)
                .map_err(|err| match err {
                    DbScanError::Cancelled => std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "usage ledger scan cancelled",
                    ),
                    DbScanError::Failed(msg) => std::io::Error::other(msg),
                }),
            Backend::Memory => scanner::scan_all_with_hooks_dir_cache_and_cancel(
                &self.config,
                &mut self.store,
                Some(&self.pricing),
                &mut archive::InMemoryHooks,
                None,
                cancel,
            )
            .map(|(stats, _)| stats)
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "usage ledger scan cancelled",
                )
            }),
        }
    }

    /// Persists the wire snapshot into SQLite `meta` for 0ms first paint on restart.
    /// Returns `true` when the persisted snapshot is up to date (written cleanly or no DB backend).
    pub(crate) fn save_cached_wire_snapshot(
        &self,
        wire: &goat2_contracts::UsageLedgerSnapshot,
    ) -> bool {
        if let Backend::Database(db) = &self.backend
            && let Err(err) = db.save_cached_wire_snapshot(wire, &self.pricing)
        {
            tracing::debug!(error = %err, "usage ledger cached wire snapshot save skipped");
            return false;
        }
        true
    }

    /// Fast read-only probe for a persisted wire snapshot on cold startup without loading cursors.
    pub(crate) fn read_cached_wire_snapshot_fast(
        config: &UsageLedgerConfig,
    ) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        let cursor_path = config.cursor_path.as_deref()?;
        let catalog = PricingCatalog::load(config);
        LedgerDb::read_cached_wire_snapshot_fast(cursor_path, &catalog)
    }

    /// Kept for callers of the JSON cursor era: every committed scan is already durable and a
    /// ledger without a database never writes, so there is nothing left to save.
    pub fn save_cursor(&self) -> std::io::Result<()> {
        Ok(())
    }

    /// Iterate over raw normalized usage events across all active files, archived rotated/deleted
    /// files, and direct records (before cross-file deduplication). In database mode the stored
    /// history is loaded on first use and held until the next change: tests and diagnostics only.
    pub fn raw_events(&self) -> impl Iterator<Item = &UsageEvent> {
        let stored: Box<dyn Iterator<Item = &UsageEvent>> = match &self.backend {
            Backend::Database(db) => Box::new(
                self.raw_cache
                    .get_or_init(|| {
                        db.all_raw_events().unwrap_or_else(|err| {
                            tracing::warn!(error = %err, "usage ledger history read failed");
                            Vec::new()
                        })
                    })
                    .iter(),
            ),
            Backend::Memory => Box::new(
                self.store
                    .files
                    .values()
                    .flat_map(|cursor| cursor.events.iter())
                    .chain(
                        self.store
                            .archived_files
                            .iter()
                            .flat_map(|cursor| cursor.events.iter()),
                    ),
            ),
        };
        stored.chain(self.direct_events.iter())
    }

    #[cfg(test)]
    pub fn cursor_store_archived_len(&self) -> usize {
        self.store.archived_files.len()
    }

    #[cfg(test)]
    pub(crate) fn set_legacy_checkpoint_export(&mut self, enabled: bool) {
        if let Backend::Database(db) = &mut self.backend {
            db.set_legacy_checkpoint_export(enabled);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_prune_controls(
        &mut self,
        now_override: Option<DateTime<Utc>>,
        cooldown_secs: i64,
        batch_limit: usize,
    ) {
        if let Backend::Database(db) = &mut self.backend {
            db.set_prune_controls(now_override, cooldown_secs, batch_limit);
        }
    }

    /// Collect all usage events after cross-file deduplication (collapsing matching
    /// `dedup_key`s such as resumed/forked transcripts using component-wise max).
    pub fn events(&self) -> Vec<Cow<'_, UsageEvent>> {
        deduplicate_events(self.raw_events())
    }

    fn snapshot_in<Tz: TimeZone>(
        &self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &Tz,
        cancel: &AtomicBool,
    ) -> Result<UsageLedgerSnapshot, String> {
        let snap = match &self.backend {
            Backend::Database(db) => db.snapshot_from_rollups(
                now,
                today_start,
                tz,
                &self.pricing,
                &self.direct_events,
                cancel,
            )?,
            Backend::Memory => {
                let mut acc = SnapshotAccumulator::new(now, today_start, tz, Some(&self.pricing));
                for ev in self.events() {
                    acc.add(&ev);
                }
                acc.finish()
            }
        };
        if self.uses_database() {
            *self.last_snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap.clone());
        }
        Ok(snap)
    }

    /// The snapshot, or after a failed database query the last snapshot built (an empty one when none).
    fn snapshot_or_last(
        &self,
        now: DateTime<Utc>,
        result: Result<UsageLedgerSnapshot, String>,
    ) -> UsageLedgerSnapshot {
        result.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "usage ledger snapshot query failed; serving the last one");
            self.last_snapshot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .unwrap_or_else(|| build_snapshot_from_iter(std::iter::empty(), now))
        })
    }

    /// Build a multi-window usage snapshot relative to the current UTC clock.
    pub fn snapshot(&self) -> UsageLedgerSnapshot {
        self.snapshot_at(Utc::now())
    }

    /// Build a multi-window usage snapshot aligned to the host's local calendar day and timezone.
    pub fn snapshot_local(&self) -> UsageLedgerSnapshot {
        let now = Utc::now();
        self.snapshot_or_last(
            now,
            self.try_snapshot_local_at(now, &scanner::NEVER_CANCELLED),
        )
    }

    /// [`Self::snapshot_local`], reporting a failed database query instead of serving the last snapshot.
    pub fn try_snapshot_local(&self) -> Result<UsageLedgerSnapshot, String> {
        self.try_snapshot_local_at(Utc::now(), &scanner::NEVER_CANCELLED)
    }

    pub(crate) fn try_snapshot_local_with_cancel(
        &self,
        cancel: &AtomicBool,
    ) -> Result<UsageLedgerSnapshot, String> {
        self.try_snapshot_local_at(Utc::now(), cancel)
    }

    fn try_snapshot_local_at(
        &self,
        now: DateTime<Utc>,
        cancel: &AtomicBool,
    ) -> Result<UsageLedgerSnapshot, String> {
        self.snapshot_in(now, start_of_day_in_tz(now, &Local), &Local, cancel)
    }

    /// Build a deterministic multi-window usage snapshot relative to `now` (UTC day).
    pub fn snapshot_at(&self, now: DateTime<Utc>) -> UsageLedgerSnapshot {
        self.snapshot_or_last(
            now,
            self.snapshot_in(
                now,
                start_of_day_in_tz(now, &Utc),
                &Utc,
                &scanner::NEVER_CANCELLED,
            ),
        )
    }

    /// Build a deterministic multi-window usage snapshot using a caller-supplied
    /// `today_start` boundary (e.g., local-timezone midnight converted to UTC).
    pub fn snapshot_at_with_day_start(
        &self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> UsageLedgerSnapshot {
        let offset = infer_offset_from_day_start(now, today_start);
        self.snapshot_or_last(
            now,
            self.snapshot_in(now, today_start, &offset, &scanner::NEVER_CANCELLED),
        )
    }

    fn bucket_in<Tz: TimeZone>(
        &self,
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &Tz,
    ) -> UsageBucketReport {
        let result = match &self.backend {
            Backend::Database(db) => db.bucket_from_rollups(
                window,
                now,
                today_start,
                tz,
                &self.pricing,
                &self.direct_events,
            ),
            Backend::Memory => {
                let mut acc =
                    WindowAccumulator::new(window, now, today_start, tz, Some(&self.pricing));
                for ev in self.events() {
                    acc.add(&ev);
                }
                Ok(acc.finish())
            }
        };
        match result {
            Ok(report) => report,
            Err(err) => {
                tracing::warn!(error = %err, "usage ledger window query failed");
                WindowAccumulator::new(window, now, today_start, tz, Some(&self.pricing)).finish()
            }
        }
    }

    /// Build a single-window usage report relative to `now` (UTC day).
    pub fn bucket_at(&self, window: UsageWindow, now: DateTime<Utc>) -> UsageBucketReport {
        self.bucket_in(window, now, start_of_day_in_tz(now, &Utc), &Utc)
    }

    /// Build a single-window usage report using a caller-supplied `today_start` boundary.
    pub fn bucket_at_with_day_start(
        &self,
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> UsageBucketReport {
        let offset = infer_offset_from_day_start(now, today_start);
        self.bucket_in(window, now, today_start, &offset)
    }
}
