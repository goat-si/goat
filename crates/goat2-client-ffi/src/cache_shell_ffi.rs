//! UniFFI megazord facade for `M1-C` (OPT-20 sibling shell store, KV, shell cards, FTS5 & legacy RN DB importer).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-ffi/src/cache_shell_ffi.rs` and `cache_shell_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

mod convert;
mod lifecycle;
mod ops;
pub mod types;
mod write_queue;

#[cfg(test)]
mod tests;

use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use goat2_client_cache::CacheConfig;
use goat2_client_cache::legacy_import::SiblingShellStore;
pub use goat2_client_cache::sibling_store::{
    CONVERSATION_SCHEMA_VERSION, SHELL_STORE_FILENAME, SiblingStoreLayout,
};

use crate::cache::{
    CachePhase, CacheQuiesceReport, CacheReadClass, CacheTransition, CacheWriteClass,
};
pub use types::{
    CacheShellConfig, CacheShellError, CacheShellStats, FfiAppGroupEntry, FfiCleanupManifest,
    FfiFtsHit, FfiFtsSearchQuery, FfiKvDurability, FfiKvEntry, FfiKvStats, FfiKvWrite,
    FfiLegacyImportSources, FfiMigrationPhase, FfiMigrationReport, FfiShellCard,
    FfiShellCardBucketCount, FfiShellCardCountFilter, FfiShellCardCounts, FfiShellCardCursor,
    FfiShellCardDelta, FfiShellCardKey, FfiShellCardPage, FfiShellCardPageQuery,
    FfiShellCardSyncReport, default_cache_shell_config,
};

use lifecycle::{HandleState, LifecycleDriver};

/// Panic-contained UniFFI handle for the `0xdead10cc`-safe sibling `shell-store.sqlite`.
///
/// All methods are strictly synchronous (blocking calls only; invoke them from a dedicated
/// background queue/executor, never the UI main thread).
#[derive(uniffi::Object)]
pub struct CacheShellHandle {
    pub(crate) path: PathBuf,
    pub(crate) config: CacheConfig,
    pub(crate) drain_budget_ms: u64,
    pub(crate) state: Mutex<HandleState>,
}

pub(crate) fn guard_result<T>(
    f: impl FnOnce() -> Result<T, CacheShellError>,
) -> Result<T, CacheShellError> {
    panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(CacheShellError::Internal {
            reason: "unexpected internal panic".to_owned(),
        })
    })
}

#[uniffi::export]
impl CacheShellHandle {
    /// Creates a lazy handle targeting `shell_store_path` directly (does no disk I/O until first admitted op).
    #[uniffi::constructor]
    pub fn new(
        shell_store_path: String,
        config: CacheShellConfig,
    ) -> Result<Arc<Self>, CacheShellError> {
        guard_result(move || {
            let cache_config = config
                .validate()
                .map_err(|reason| CacheShellError::InvalidConfig { reason })?;
            if shell_store_path.is_empty() {
                return Err(CacheShellError::InvalidInput {
                    reason: "shell_store_path cannot be empty".to_owned(),
                });
            }
            Ok(Arc::new(Self {
                path: PathBuf::from(shell_store_path),
                config: cache_config,
                drain_budget_ms: config.drain_budget_ms,
                state: Mutex::new(HandleState::new(LifecycleDriver::new())),
            }))
        })
    }

    /// Derives `shell-store.sqlite` next to `conversations_path` via `SiblingStoreLayout` (lazy open).
    #[uniffi::constructor]
    pub fn from_conversations_path(
        conversations_path: String,
        config: CacheShellConfig,
    ) -> Result<Arc<Self>, CacheShellError> {
        guard_result(move || {
            let cache_config = config
                .validate()
                .map_err(|reason| CacheShellError::InvalidConfig { reason })?;
            let layout = SiblingStoreLayout::from_conversations_path(conversations_path)?;
            Ok(Arc::new(Self {
                path: layout.shell_store_path().to_path_buf(),
                config: cache_config,
                drain_budget_ms: config.drain_budget_ms,
                state: Mutex::new(HandleState::new(LifecycleDriver::new())),
            }))
        })
    }

    pub fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    pub fn generation(&self) -> u64 {
        self.generation_impl()
    }

    pub fn phase(&self) -> CachePhase {
        self.phase_impl()
    }

    pub fn open_connection_count(&self) -> u32 {
        self.open_connection_count_impl()
    }

    pub fn active_transaction_count(&self) -> u32 {
        self.active_transaction_count_impl()
    }

    pub fn stats(&self) -> CacheShellStats {
        self.stats_impl()
    }

    // ---- Suspension lifecycle ----

    pub fn pause_writes(&self, generation: u64) -> CacheTransition {
        self.pause_writes_impl(generation)
    }

    pub fn quiesce_and_close(&self, generation: u64, deadline_ms: u64) -> CacheQuiesceReport {
        self.quiesce_and_close_impl(generation, deadline_ms)
    }

    pub fn resume_writes(&self, generation: u64) -> CacheTransition {
        self.resume_writes_impl(generation)
    }

    pub fn will_resign_active(&self) -> CacheTransition {
        self.will_resign_active_impl()
    }

    pub fn did_enter_background(&self) -> CacheQuiesceReport {
        self.did_enter_background_impl()
    }

    pub fn background_time_expiring(&self) -> CacheQuiesceReport {
        self.background_time_expiring_impl()
    }

    pub fn will_enter_foreground(&self) -> CacheTransition {
        self.will_enter_foreground_impl()
    }

    pub fn did_become_active(&self) -> CacheTransition {
        self.did_become_active_impl()
    }

    pub fn trim_memory(&self) -> Result<u32, CacheShellError> {
        guard_result(|| self.trim_memory_impl())
    }

    pub fn shutdown(&self) -> CacheQuiesceReport {
        self.shutdown_impl()
    }

    // ---- KV ----

    pub fn kv_get(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: String,
        key: String,
        now_ms: i64,
    ) -> Result<Option<FfiKvEntry>, CacheShellError> {
        guard_result(|| self.kv_get_impl(generation, class, &namespace, &key, now_ms))
    }

    pub fn kv_set(
        &self,
        generation: u64,
        class: CacheWriteClass,
        write: FfiKvWrite,
    ) -> Result<(), CacheShellError> {
        guard_result(|| self.kv_set_impl(generation, class, write))
    }

    pub fn kv_delete(
        &self,
        generation: u64,
        class: CacheWriteClass,
        namespace: String,
        key: String,
    ) -> Result<bool, CacheShellError> {
        guard_result(|| self.kv_delete_impl(generation, class, namespace, key))
    }

    pub fn kv_prefix_scan(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: String,
        prefix: String,
        limit: Option<u32>,
        now_ms: i64,
    ) -> Result<Vec<FfiKvEntry>, CacheShellError> {
        guard_result(|| {
            self.kv_prefix_scan_impl(generation, class, &namespace, &prefix, limit, now_ms)
        })
    }

    pub fn kv_clear_volatile(
        &self,
        generation: u64,
        class: CacheWriteClass,
    ) -> Result<u64, CacheShellError> {
        guard_result(|| self.kv_clear_volatile_impl(generation, class))
    }

    pub fn cards_query_page(
        &self,
        generation: u64,
        class: CacheReadClass,
        query: FfiShellCardPageQuery,
    ) -> Result<FfiShellCardPage, CacheShellError> {
        guard_result(|| self.cards_query_page_impl(generation, class, query))
    }

    pub fn cards_counts(
        &self,
        generation: u64,
        class: CacheReadClass,
        filter: FfiShellCardCountFilter,
    ) -> Result<FfiShellCardCounts, CacheShellError> {
        guard_result(|| self.cards_counts_impl(generation, class, filter))
    }

    pub fn cards_sync_environment(
        &self,
        generation: u64,
        class: CacheWriteClass,
        environment_id: String,
        kind_filter: Option<String>,
        cards: Vec<FfiShellCard>,
    ) -> Result<FfiShellCardSyncReport, CacheShellError> {
        guard_result(|| {
            self.cards_sync_environment_impl(generation, class, environment_id, kind_filter, cards)
        })
    }

    // ---- Legacy import ----

    pub fn legacy_import_status(
        &self,
        generation: u64,
        class: CacheReadClass,
        now_ms: i64,
    ) -> Result<FfiMigrationReport, CacheShellError> {
        guard_result(|| self.legacy_import_status_impl(generation, class, now_ms))
    }

    pub fn legacy_import_run(
        &self,
        generation: u64,
        sources: FfiLegacyImportSources,
        now_ms: i64,
    ) -> Result<FfiMigrationReport, CacheShellError> {
        guard_result(|| self.legacy_import_run_impl(generation, sources, now_ms))
    }
}

/// Not called by an app today, so not exported.
impl CacheShellHandle {
    pub fn kv_get_batch(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: String,
        keys: Vec<String>,
        now_ms: i64,
    ) -> Result<Vec<FfiKvEntry>, CacheShellError> {
        guard_result(|| self.kv_get_batch_impl(generation, class, &namespace, &keys, now_ms))
    }

    pub fn kv_set_batch(
        &self,
        generation: u64,
        class: CacheWriteClass,
        writes: Vec<FfiKvWrite>,
    ) -> Result<u64, CacheShellError> {
        guard_result(|| self.kv_set_batch_impl(generation, class, writes))
    }

    pub fn kv_delete_namespace(
        &self,
        generation: u64,
        class: CacheWriteClass,
        namespace: String,
    ) -> Result<u64, CacheShellError> {
        guard_result(|| self.kv_delete_namespace_impl(generation, class, namespace))
    }

    pub fn kv_purge_expired(
        &self,
        generation: u64,
        class: CacheWriteClass,
        now_ms: i64,
    ) -> Result<u64, CacheShellError> {
        guard_result(|| self.kv_purge_expired_impl(generation, class, now_ms))
    }

    pub fn kv_stats(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: Option<String>,
        now_ms: i64,
    ) -> Result<FfiKvStats, CacheShellError> {
        guard_result(|| self.kv_stats_impl(generation, class, namespace.as_deref(), now_ms))
    }

    // ---- Shell cards ----

    pub fn cards_get(
        &self,
        generation: u64,
        class: CacheReadClass,
        environment_id: String,
        thread_id: String,
    ) -> Result<Option<FfiShellCard>, CacheShellError> {
        guard_result(|| self.cards_get_impl(generation, class, &environment_id, &thread_id))
    }

    pub fn cards_upsert(
        &self,
        generation: u64,
        class: CacheWriteClass,
        cards: Vec<FfiShellCard>,
    ) -> Result<u64, CacheShellError> {
        guard_result(|| self.cards_upsert_impl(generation, class, cards))
    }

    pub fn cards_delete(
        &self,
        generation: u64,
        class: CacheWriteClass,
        environment_id: String,
        thread_id: String,
    ) -> Result<bool, CacheShellError> {
        guard_result(|| self.cards_delete_impl(generation, class, environment_id, thread_id))
    }

    pub fn cards_apply_delta(
        &self,
        generation: u64,
        class: CacheWriteClass,
        delta: FfiShellCardDelta,
    ) -> Result<FfiShellCardSyncReport, CacheShellError> {
        guard_result(|| self.cards_apply_delta_impl(generation, class, delta))
    }

    // ---- FTS5 ----

    pub fn fts_search(
        &self,
        generation: u64,
        class: CacheReadClass,
        query: FfiFtsSearchQuery,
    ) -> Result<Vec<FfiFtsHit>, CacheShellError> {
        guard_result(|| self.fts_search_impl(generation, class, query))
    }

    pub fn fts_rebuild(
        &self,
        generation: u64,
        class: CacheWriteClass,
    ) -> Result<(), CacheShellError> {
        guard_result(|| self.fts_rebuild_impl(generation, class))
    }

    pub fn fts_verify_integrity(
        &self,
        generation: u64,
        class: CacheWriteClass,
    ) -> Result<(), CacheShellError> {
        guard_result(|| self.fts_verify_integrity_impl(generation, class))
    }

    pub fn legacy_import_confirm_cleanup(
        &self,
        generation: u64,
        now_ms: i64,
    ) -> Result<FfiMigrationReport, CacheShellError> {
        guard_result(|| self.legacy_import_confirm_cleanup_impl(generation, now_ms))
    }
}

impl CacheShellHandle {
    pub(crate) fn store_for(
        &self,
        generation: u64,
        admitted_while_resigning: bool,
    ) -> Result<Arc<SiblingShellStore>, CacheShellError> {
        self.store_for_impl(generation, admitted_while_resigning)
    }
}
