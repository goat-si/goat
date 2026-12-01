//! Host-internal incremental Usage Ledger (P6-U).
//!
//! Incrementally scans CLI session JSONL logs under `<HOME>/.codex/sessions/**/*.jsonl`
//! and `<HOME>/.claude/projects/**/*.jsonl`, persists byte-offset cursors and parser
//! resume state atomically to `<data_dir>/usage-ledger-cursor.json`, calculates per-model
//! USD costs across OpenAI/Codex, Anthropic/Claude, Gemini/Antigravity, and xAI/Grok, and
//! aggregates usage across `today`, `7d`, `30d`, and `all` windows grouped by provider,
//! model, and thread/session.

pub mod aggregate;
pub mod cursor;
pub mod pricing;
pub mod scanner;
pub mod service;
pub mod types;

#[cfg(test)]
mod tests;

use std::borrow::Cow;

use chrono::{DateTime, Utc};

pub use aggregate::{
    aggregate_window, aggregate_window_with_day_start, aggregate_window_with_tz, build_snapshot,
    build_snapshot_from_iter, build_snapshot_from_iter_with_day_start,
    build_snapshot_from_iter_with_tz, deduplicate_events, start_of_day_in_tz, window_contains,
    window_contains_with_day_start,
};
pub use cursor::{
    CURSOR_SCHEMA_VERSION, CodexCumulativeTotals, CursorStore, FileCursor, FileParserState,
    HEAD_HASH_MAX_BYTES,
};
pub use pricing::{
    CostBreakdown, CostCalculation, ModelPricing, calculate_cost, estimate_cost, lookup_pricing,
    normalize_model_slug, sanitize_reported_cost,
};
pub use service::{
    DEFAULT_REFRESH_INTERVAL, MAX_WIRE_SESSIONS, UsageLedgerService, empty_wire_snapshot,
    to_wire_snapshot,
};
pub use types::{
    DailyUsageRow, ModelUsageRow, ProviderUsageRow, ScanStats, SessionUsageRow, TokenCounts,
    UsageAggregate, UsageBucketReport, UsageEvent, UsageLedgerConfig, UsageLedgerSnapshot,
    UsageProvider, UsageWindow,
};

/// Incremental CLI usage scanner, cursor cache, and multi-window aggregator.
#[derive(Debug, Clone)]
pub struct UsageLedger {
    config: UsageLedgerConfig,
    store: CursorStore,
    /// Optional in-memory events recorded directly by host engines (for example
    /// Gemini/Antigravity or Grok sessions without local JSONL session logs).
    direct_events: Vec<UsageEvent>,
}

impl UsageLedger {
    /// Open a usage ledger from `config`, loading any persisted cursor state at
    /// `config.cursor_path` when present.
    pub fn open(config: UsageLedgerConfig) -> Self {
        let store = match config.cursor_path.as_deref() {
            Some(path) => CursorStore::load(path),
            None => CursorStore::default(),
        };
        Self {
            config,
            store,
            direct_events: Vec::new(),
        }
    }

    /// Create an in-memory-only usage ledger that never reads or writes a cursor file.
    pub fn in_memory(mut config: UsageLedgerConfig) -> Self {
        config.cursor_path = None;
        Self {
            config,
            store: CursorStore::default(),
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

    /// Record a direct in-memory [`UsageEvent`] (for providers without scanned JSONL logs).
    pub fn record_event(&mut self, event: UsageEvent) {
        if !event.tokens.is_zero() || event.reported_cost_usd.is_some() {
            self.direct_events.push(event);
        }
    }

    /// Run an incremental scan pass without writing the cursor file to disk.
    pub fn scan_without_save(&mut self) -> ScanStats {
        scanner::scan_all(&self.config, &mut self.store)
    }

    /// Run an incremental scan pass and atomically persist the cursor file when
    /// `config.cursor_path` is configured and committed state changed (or no cursor file
    /// exists yet). Unchanged partial-trailing passes do not trigger redundant disk writes.
    pub fn scan(&mut self) -> std::io::Result<ScanStats> {
        let stats = self.scan_without_save();
        if let Some(path) = self.config.cursor_path.as_deref() {
            let changed = stats.bytes_read > 0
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

    /// Iterate over raw normalized usage events across all files and direct records
    /// (before cross-file deduplication).
    pub fn raw_events(&self) -> impl Iterator<Item = &UsageEvent> {
        self.store
            .files
            .values()
            .flat_map(|cursor| cursor.events.iter())
            .chain(self.direct_events.iter())
    }

    /// Collect all usage events after cross-file deduplication (collapsing matching
    /// `dedup_key`s such as resumed/forked Claude transcripts using component-wise max).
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
        build_snapshot_from_iter(self.raw_events(), now)
    }

    /// Build a deterministic multi-window usage snapshot using a caller-supplied
    /// `today_start` boundary (e.g., local-timezone midnight converted to UTC).
    pub fn snapshot_at_with_day_start(
        &self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> UsageLedgerSnapshot {
        build_snapshot_from_iter_with_day_start(self.raw_events(), now, today_start)
    }

    /// Build a single-window usage report relative to `now` (UTC day).
    pub fn bucket_at(&self, window: UsageWindow, now: DateTime<Utc>) -> UsageBucketReport {
        let events: Vec<UsageEvent> = self.raw_events().cloned().collect();
        aggregate_window(&events, window, now)
    }

    /// Build a single-window usage report using a caller-supplied `today_start` boundary.
    pub fn bucket_at_with_day_start(
        &self,
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> UsageBucketReport {
        let events: Vec<UsageEvent> = self.raw_events().cloned().collect();
        aggregate_window_with_day_start(&events, window, now, today_start)
    }
}
