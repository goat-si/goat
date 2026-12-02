//! Host-internal incremental Usage Ledger (P6-U / P6-U2).
//!
//! Incrementally scans CLI session logs across Codex, Claude, Gemini CLI, Antigravity,
//! OpenCode (legacy JSON + SQLite), and Cursor, persists byte-offset cursors and file
//! identity state atomically to `<data_dir>/usage-ledger-cursor.json`, calculates per-model
//! USD costs via a layered LiteLLM-compatible pricing catalog (per-host overrides > cached
//! LiteLLM catalog > pinned offline defaults), aggregates usage across `today`, `7d`, `30d`,
//! `90d`, and `all` windows, and supports deterministic Pen Fleet multi-host rollups.

pub mod aggregate;
mod antigravity_proto;
pub mod cursor;
pub mod fleet;
pub mod pricing;
pub mod pricing_catalog;
mod provider_scanners;
pub mod scanner;
pub mod service;
pub mod types;

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

pub use aggregate::{
    aggregate_window, aggregate_window_with_catalog, aggregate_window_with_day_start,
    aggregate_window_with_day_start_and_catalog, aggregate_window_with_tz,
    aggregate_window_with_tz_and_catalog, build_snapshot, build_snapshot_from_iter,
    build_snapshot_from_iter_with_catalog, build_snapshot_from_iter_with_day_start,
    build_snapshot_from_iter_with_day_start_and_catalog, build_snapshot_from_iter_with_tz,
    build_snapshot_from_iter_with_tz_and_catalog, deduplicate_events, start_of_day_in_tz,
    window_contains, window_contains_with_day_start,
};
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
    DEFAULT_REFRESH_INTERVAL, MAX_WIRE_SESSIONS, UsageLedgerService, empty_wire_bucket,
    empty_wire_snapshot, to_wire_snapshot,
};
pub use types::{
    DailyUsageRow, ModelUsageRow, ProviderUsageRow, ScanStats, SessionUsageRow, TokenCounts,
    UsageAggregate, UsageBucketReport, UsageEvent, UsageLedgerConfig, UsageLedgerSnapshot,
    UsageProvider, UsageWindow,
};

/// Incremental CLI usage scanner, cursor cache, layered pricing catalog, and multi-window aggregator.
#[derive(Debug, Clone)]
pub struct UsageLedger {
    config: UsageLedgerConfig,
    store: CursorStore,
    pricing: PricingCatalog,
    /// Optional in-memory events recorded directly by host engines (for example
    /// providers without local session logs).
    direct_events: Vec<UsageEvent>,
}

impl UsageLedger {
    /// Open a usage ledger from `config`, loading any persisted cursor state at
    /// `config.cursor_path` and pricing cache/overrides when present.
    pub fn open(config: UsageLedgerConfig) -> Self {
        let store = match config.cursor_path.as_deref() {
            Some(path) => CursorStore::load(path),
            None => CursorStore::default(),
        };
        let pricing = PricingCatalog::load(&config);
        Self {
            config,
            store,
            pricing,
            direct_events: Vec::new(),
        }
    }

    /// Create an in-memory-only usage ledger that never reads or writes cursor or pricing files.
    pub fn in_memory(mut config: UsageLedgerConfig) -> Self {
        config.data_dir = None;
        config.cursor_path = None;
        config.pricing_cache_path = None;
        config.pricing_overrides_path = None;
        let pricing = PricingCatalog::load(&config);
        Self {
            config,
            store: CursorStore::default(),
            pricing,
            direct_events: Vec::new(),
        }
    }

    /// Access the ledger's configuration.
    pub fn config(&self) -> &UsageLedgerConfig {
        &self.config
    }

    /// Access the current per-file cursor store.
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
        self.pricing.set_overrides(overrides)
    }

    /// Refresh the LiteLLM pricing catalog from `url` using `fetcher`, atomically persisting
    /// to `config.pricing_cache_path` when configured.
    pub fn refresh_pricing_with(
        &mut self,
        url: &str,
        fetcher: &dyn PricingFetcher,
    ) -> Result<usize, String> {
        self.pricing
            .refresh_remote(url, fetcher, self.config.pricing_cache_path.as_deref())
    }

    /// Install a pre-fetched, parsed LiteLLM pricing catalog and atomically persist to
    /// `config.pricing_cache_path` when configured.
    pub fn install_pricing_entries(
        &mut self,
        url: &str,
        entries: BTreeMap<String, CatalogModelPricing>,
    ) -> Result<usize, String> {
        self.pricing
            .install_remote_entries(url, entries, self.config.pricing_cache_path.as_deref())
    }

    /// Record a direct in-memory [`UsageEvent`] (for providers without scanned logs).
    pub fn record_event(&mut self, event: UsageEvent) {
        if !event.tokens.is_zero() || event.reported_cost_usd.is_some() {
            self.direct_events.push(event);
        }
    }

    /// Run an incremental scan pass without writing the cursor file to disk.
    pub fn scan_without_save(&mut self) -> ScanStats {
        scanner::scan_all_with_pricing(&self.config, &mut self.store, Some(&self.pricing)).0
    }

    /// Run an incremental scan pass and atomically persist the cursor file when
    /// `config.cursor_path` is configured and committed state changed (or no cursor file
    /// exists yet). Unchanged partial-trailing passes do not trigger redundant disk writes.
    pub fn scan(&mut self) -> std::io::Result<ScanStats> {
        let (stats, store_dirty) =
            scanner::scan_all_with_pricing(&self.config, &mut self.store, Some(&self.pricing));
        if let Some(path) = self.config.cursor_path.as_deref() {
            let changed = store_dirty
                || stats.bytes_read > 0
                || stats.events_added > 0
                || stats.files_reset_rotated > 0
                || stats.files_pruned > 0
                || !path.exists();
            if changed {
                self.store.save_atomic(path)?;
            }
        }
        Ok(stats)
    }

    /// Atomically persist the current cursor store to `config.cursor_path` if configured.
    pub fn save_cursor(&self) -> std::io::Result<()> {
        if let Some(path) = self.config.cursor_path.as_deref() {
            self.store.save_atomic(path)?;
        }
        Ok(())
    }

    /// Iterate over raw normalized usage events across all active files, archived rotated/deleted
    /// files, and direct records (before cross-file deduplication).
    pub fn raw_events(&self) -> impl Iterator<Item = &UsageEvent> {
        self.store
            .files
            .values()
            .flat_map(|cursor| cursor.events.iter())
            .chain(
                self.store
                    .archived_files
                    .iter()
                    .flat_map(|cursor| cursor.events.iter()),
            )
            .chain(self.direct_events.iter())
    }

    #[cfg(test)]
    pub(crate) fn cursor_store_archived_len(&self) -> usize {
        self.store.archived_files.len()
    }

    /// Collect all usage events after cross-file deduplication (collapsing matching
    /// `dedup_key`s such as resumed/forked transcripts using component-wise max).
    pub fn events(&self) -> Vec<Cow<'_, UsageEvent>> {
        deduplicate_events(self.raw_events())
    }

    /// Build a multi-window usage snapshot relative to the current UTC clock.
    pub fn snapshot(&self) -> UsageLedgerSnapshot {
        self.snapshot_at(Utc::now())
    }

    /// Build a multi-window usage snapshot aligned to the host's local calendar day and timezone.
    pub fn snapshot_local(&self) -> UsageLedgerSnapshot {
        service::snapshot_in_local_tz(self)
    }

    /// Build a deterministic multi-window usage snapshot relative to `now` (UTC day).
    pub fn snapshot_at(&self, now: DateTime<Utc>) -> UsageLedgerSnapshot {
        build_snapshot_from_iter_with_catalog(self.raw_events(), now, &self.pricing)
    }

    /// Build a deterministic multi-window usage snapshot using a caller-supplied
    /// `today_start` boundary (e.g., local-timezone midnight converted to UTC).
    pub fn snapshot_at_with_day_start(
        &self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> UsageLedgerSnapshot {
        build_snapshot_from_iter_with_day_start_and_catalog(
            self.raw_events(),
            now,
            today_start,
            Some(&self.pricing),
        )
    }

    /// Build a single-window usage report relative to `now` (UTC day).
    pub fn bucket_at(&self, window: UsageWindow, now: DateTime<Utc>) -> UsageBucketReport {
        let events: Vec<UsageEvent> = self.raw_events().cloned().collect();
        aggregate_window_with_catalog(&events, window, now, &self.pricing)
    }

    /// Build a single-window usage report using a caller-supplied `today_start` boundary.
    pub fn bucket_at_with_day_start(
        &self,
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> UsageBucketReport {
        let events: Vec<UsageEvent> = self.raw_events().cloned().collect();
        aggregate_window_with_day_start_and_catalog(
            &events,
            window,
            now,
            today_start,
            Some(&self.pricing),
        )
    }
}
