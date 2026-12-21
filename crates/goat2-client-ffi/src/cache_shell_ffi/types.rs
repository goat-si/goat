//! UniFFI record, enum, config, and error types for `cache_shell_ffi` (`M1-C`).

use std::time::Duration;

use goat2_client_cache::CacheConfig;

use crate::cache::{
    CachePhase, DEFAULT_DRAIN_BUDGET_MS, MAX_BUSY_TIMEOUT_MS, MAX_CACHE_READERS,
    MAX_DRAIN_BUDGET_MS, MAX_WRITE_RETRY_BUDGET_MS,
};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CacheShellConfig {
    pub max_readers: u32,
    pub busy_timeout_ms: u64,
    pub write_retry_budget_ms: u64,
    pub journal_size_limit_bytes: u64,
    pub drain_budget_ms: u64,
}

impl Default for CacheShellConfig {
    fn default() -> Self {
        let cache = CacheConfig::default();
        Self {
            max_readers: u32::try_from(cache.max_readers).unwrap_or(2),
            busy_timeout_ms: u64::try_from(cache.busy_timeout.as_millis()).unwrap_or(50),
            write_retry_budget_ms: u64::try_from(cache.write_retry_budget.as_millis())
                .unwrap_or(2_000),
            journal_size_limit_bytes: u64::try_from(cache.journal_size_limit_bytes)
                .unwrap_or(4 * 1024 * 1024),
            drain_budget_ms: DEFAULT_DRAIN_BUDGET_MS,
        }
    }
}

impl CacheShellConfig {
    pub(crate) fn validate(&self) -> Result<CacheConfig, String> {
        if !(1..=MAX_CACHE_READERS).contains(&self.max_readers) {
            return Err(format!("max_readers must be 1..={MAX_CACHE_READERS}"));
        }
        if !(1..=MAX_BUSY_TIMEOUT_MS).contains(&self.busy_timeout_ms) {
            return Err(format!("busy_timeout_ms must be 1..={MAX_BUSY_TIMEOUT_MS}"));
        }
        if self.write_retry_budget_ms > MAX_WRITE_RETRY_BUDGET_MS {
            return Err(format!(
                "write_retry_budget_ms must be at most {MAX_WRITE_RETRY_BUDGET_MS}"
            ));
        }
        if self.drain_budget_ms > MAX_DRAIN_BUDGET_MS {
            return Err(format!(
                "drain_budget_ms must be at most {MAX_DRAIN_BUDGET_MS}"
            ));
        }
        let journal_size_limit_bytes = i64::try_from(self.journal_size_limit_bytes)
            .map_err(|_| "journal_size_limit_bytes must be at most i64::MAX".to_owned())?;
        Ok(CacheConfig {
            max_readers: self.max_readers as usize,
            busy_timeout: Duration::from_millis(self.busy_timeout_ms),
            write_retry_budget: Duration::from_millis(self.write_retry_budget_ms),
            journal_size_limit_bytes,
        })
    }
}

/// Default sibling shell store limits.
#[uniffi::export]
pub fn default_cache_shell_config() -> CacheShellConfig {
    CacheShellConfig::default()
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CacheShellStats {
    pub phase: CachePhase,
    pub generation: u64,
    pub opened: bool,
    pub open_connections: u32,
    pub active_transactions: u32,
    pub pending_writes: u32,
    pub active_reads: u32,
    pub committed_writes: u64,
    pub close_failures: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum CacheShellError {
    #[error("the app is resigning active: optional work is not admitted")]
    Paused,
    #[error("the sibling shell store is closed for the background")]
    Suspended,
    #[error("generation {submitted} is not the current generation {current}")]
    StaleGeneration { submitted: u64, current: u64 },
    #[error("interrupted by the background deadline")]
    Interrupted,
    #[error("another connection held the write lock for {waited_ms} ms")]
    Busy { waited_ms: u64 },
    #[error("a connection failed to close; this store admits nothing")]
    Faulted,
    #[error("the sibling shell store is closed")]
    Closed,
    #[error("invalid input: {reason}")]
    InvalidInput { reason: String },
    #[error("invalid sibling shell store config: {reason}")]
    InvalidConfig { reason: String },
    #[error("storage error: {reason}")]
    Storage { reason: String },
    #[error("internal error: {reason}")]
    Internal { reason: String },
}

// ---- KV FFI records ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiKvDurability {
    Volatile,
    Durable,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiKvEntry {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiKvWrite {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub durability: FfiKvDurability,
    pub expires_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiKvStats {
    pub total_entries: u64,
    pub durable_entries: u64,
    pub volatile_entries: u64,
    pub total_bytes: u64,
    pub durable_bytes: u64,
    pub volatile_bytes: u64,
}

// ---- Shell card FFI records ----

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCard {
    pub environment_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub project_id: String,
    pub status: String,
    pub owned: bool,
    pub unread_count: u32,
    pub sort_ts_ms: i64,
    pub json_blob: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardCursor {
    pub updated_at_ms: i64,
    pub thread_id: String,
    pub environment_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardPageQuery {
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub owned_only: bool,
    pub cursor: Option<FfiShellCardCursor>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardPage {
    pub items: Vec<FfiShellCard>,
    pub next_cursor: Option<FfiShellCardCursor>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardCountFilter {
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub owned_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardBucketCount {
    pub key: String,
    pub count: u64,
    pub unread_total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardCounts {
    pub total: u64,
    pub owned_total: u64,
    pub unread_total: u64,
    pub by_environment: Vec<FfiShellCardBucketCount>,
    pub by_status: Vec<FfiShellCardBucketCount>,
    pub by_kind: Vec<FfiShellCardBucketCount>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardKey {
    pub environment_id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardDelta {
    pub upserts: Vec<FfiShellCard>,
    pub deletes: Vec<FfiShellCardKey>,
    pub prune_environment_id: Option<String>,
    pub prune_before_ts_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardSyncReport {
    pub upserted: u64,
    pub deleted: u64,
    pub pruned: u64,
}

// ---- FTS5 FFI records ----

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFtsHit {
    pub environment_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub sort_ts_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFtsSearchQuery {
    pub query: String,
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub owned_only: bool,
    pub limit: Option<u32>,
}

// ---- Legacy import FFI records ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMigrationPhase {
    Importing,
    ImportedPendingCleanup,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCleanupManifest {
    pub legacy_file_paths: Vec<String>,
    pub note_outbox_keys: Vec<String>,
    pub app_group_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMigrationReport {
    pub phase: Option<FfiMigrationPhase>,
    pub imported_kv_entries: u64,
    pub imported_shell_cards: u64,
    pub imported_outbox_entries: u64,
    pub imported_drafts: u64,
    pub cleanup_manifest: FfiCleanupManifest,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAppGroupEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLegacyImportSources {
    pub hot_shell_db_path: Option<String>,
    pub client_db_path: Option<String>,
    pub conversations_db_path: Option<String>,
    pub thread_outbox_dir: Option<String>,
    pub app_group_entries: Vec<FfiAppGroupEntry>,
}
