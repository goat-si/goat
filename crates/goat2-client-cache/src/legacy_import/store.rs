//! Unified `0xdead10cc`-safe `SiblingShellStore` combining KV, Shell Cards, FTS5, and Legacy Import.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::Connection;

use crate::error::CacheError;
use crate::fts::{self, FtsHit, FtsSearchQuery};
use crate::kv::{self, KvEntry, KvStats, KvWrite, SiblingDbEngine, SiblingEngineStats};
use crate::legacy_import::importer::{
    apply_staged_import, confirm_cleanup_complete_on_conn, read_migration_report_on_conn,
};
use crate::legacy_import::sources::{LegacyImportSources, stage_legacy_sources_tracked};
use crate::legacy_import::{MigrationPhase, MigrationReport};
use crate::shell_cards::{
    self, ShellCardCountFilter, ShellCardCounts, ShellCardDelta, ShellCardPage, ShellCardPageQuery,
    ShellCardQuery, ShellCardRecord, ShellCardSyncReport, ShellCardUpsert,
};
use crate::sibling_store::{SchemaHook, SiblingStoreLayout};
use crate::{CacheConfig, LifecycleOutcome, Phase, QuiesceReport, ReadClass, WriteClass};

/// Target `PRAGMA user_version` for `shell-store.sqlite` (v2: narrowed `shell_cards_au` FTS5 trigger).
pub const SHELL_STORE_SCHEMA_VERSION: i64 = 2;

/// Unified `SchemaHook` initializing `kv_entries`, `shell_cards`, and `shell_cards_fts` atomically.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShellStoreSchema;

impl SchemaHook for ShellStoreSchema {
    fn schema_version(&self) -> i64 {
        SHELL_STORE_SCHEMA_VERSION
    }

    fn apply_schema(&self, conn: &Connection) -> Result<(), CacheError> {
        conn.execute_batch(kv::kv_schema_sql())?;
        conn.execute_batch(shell_cards::shell_cards_schema_sql())?;
        conn.execute_batch(fts::fts_schema_sql())?;
        Ok(())
    }

    fn migrate_schema(&self, conn: &Connection, from_version: i64) -> Result<(), CacheError> {
        match from_version {
            1 => {
                conn.execute_batch(fts::fts_migrate_v1_to_v2_sql())?;
                Ok(())
            }
            other => Err(CacheError::UnsupportedSchema(other)),
        }
    }
}

/// Complete `0xdead10cc`-safe sibling shell store for KV, shell cards, FTS5, and legacy cutover.
pub struct SiblingShellStore {
    engine: SiblingDbEngine,
}

impl SiblingShellStore {
    /// Opens `shell-store.sqlite` immediately and verifies schema v1.
    pub fn open(
        path: impl Into<PathBuf>,
        generation: u64,
        config: CacheConfig,
    ) -> Result<Self, CacheError> {
        let engine = SiblingDbEngine::open(path, generation, config, Arc::new(ShellStoreSchema))?;
        Ok(Self { engine })
    }

    /// Creates a handle that opens `shell-store.sqlite` lazily on the first admitted operation.
    pub fn open_lazy(path: impl Into<PathBuf>, generation: u64, config: CacheConfig) -> Self {
        let engine =
            SiblingDbEngine::open_lazy(path, generation, config, Arc::new(ShellStoreSchema));
        Self { engine }
    }

    /// Derives `shell-store.sqlite` next to `conversations_path` via `SiblingStoreLayout` (lazy).
    pub fn from_conversations_path_lazy(
        conversations_path: impl Into<PathBuf>,
        generation: u64,
        config: CacheConfig,
    ) -> Result<Self, CacheError> {
        let layout = SiblingStoreLayout::from_conversations_path(conversations_path)?;
        Ok(Self::open_lazy(
            layout.shell_store_path().to_path_buf(),
            generation,
            config,
        ))
    }

    pub fn path(&self) -> &Path {
        self.engine.path()
    }

    pub fn generation(&self) -> u64 {
        self.engine.generation()
    }

    pub fn phase(&self) -> Phase {
        self.engine.phase()
    }

    pub fn open_connection_count(&self) -> u32 {
        self.engine.open_connection_count()
    }

    pub fn active_transaction_count(&self) -> u32 {
        self.engine.active_transaction_count()
    }

    pub fn stats(&self) -> SiblingEngineStats {
        self.engine.stats()
    }

    pub fn pause_writes(&self, generation: u64) -> LifecycleOutcome {
        self.engine.pause_writes(generation)
    }

    pub fn quiesce_and_close(&self, generation: u64, deadline_ms: u64) -> QuiesceReport {
        self.engine.quiesce_and_close(generation, deadline_ms)
    }

    pub fn resume_writes(&self, generation: u64) -> LifecycleOutcome {
        self.engine.resume_writes(generation)
    }

    pub fn trim_memory(&self) -> Result<u32, CacheError> {
        self.engine.trim_memory()
    }

    // ---- KV ----

    pub fn kv_get(
        &self,
        generation: u64,
        class: ReadClass,
        namespace: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Option<KvEntry>, CacheError> {
        self.engine
            .read(generation, class, |c| kv::get(c, namespace, key, now_ms))
    }

    pub fn kv_get_batch(
        &self,
        generation: u64,
        class: ReadClass,
        namespace: &str,
        keys: &[String],
        now_ms: i64,
    ) -> Result<Vec<KvEntry>, CacheError> {
        self.engine.read(generation, class, |c| {
            kv::get_batch(c, namespace, keys, now_ms)
        })
    }

    pub fn kv_set(
        &self,
        generation: u64,
        class: WriteClass,
        write: KvWrite,
    ) -> Result<(), CacheError> {
        self.engine
            .write(generation, class, move |c| kv::set(c, &write))
    }

    pub fn kv_set_batch(
        &self,
        generation: u64,
        class: WriteClass,
        writes: Vec<KvWrite>,
    ) -> Result<u64, CacheError> {
        self.engine
            .write(generation, class, move |c| kv::set_batch(c, &writes))
    }

    pub fn kv_delete(
        &self,
        generation: u64,
        class: WriteClass,
        namespace: String,
        key: String,
    ) -> Result<bool, CacheError> {
        self.engine
            .write(generation, class, move |c| kv::delete(c, &namespace, &key))
    }

    pub fn kv_delete_namespace(
        &self,
        generation: u64,
        class: WriteClass,
        namespace: String,
    ) -> Result<u64, CacheError> {
        self.engine.write(generation, class, move |c| {
            kv::delete_namespace(c, &namespace)
        })
    }

    pub fn kv_prefix_scan(
        &self,
        generation: u64,
        class: ReadClass,
        namespace: &str,
        prefix: &str,
        limit: Option<u32>,
        now_ms: i64,
    ) -> Result<Vec<KvEntry>, CacheError> {
        self.engine.read(generation, class, |c| {
            kv::prefix_scan(c, namespace, prefix, limit, now_ms)
        })
    }

    pub fn kv_clear_volatile(&self, generation: u64, class: WriteClass) -> Result<u64, CacheError> {
        self.engine.write(generation, class, |c| {
            kv::promote_protected_durable_prefixes(c)?;
            kv::clear_volatile(c)
        })
    }

    pub fn kv_purge_expired(
        &self,
        generation: u64,
        class: WriteClass,
        now_ms: i64,
    ) -> Result<u64, CacheError> {
        self.engine
            .write(generation, class, move |c| kv::purge_expired(c, now_ms))
    }

    pub fn kv_stats(
        &self,
        generation: u64,
        class: ReadClass,
        namespace: Option<&str>,
        now_ms: i64,
    ) -> Result<KvStats, CacheError> {
        self.engine
            .read(generation, class, |c| kv::stats(c, namespace, now_ms))
    }

    // ---- Shell Cards ----

    pub fn cards_get(
        &self,
        generation: u64,
        class: ReadClass,
        environment_id: &str,
        thread_id: &str,
    ) -> Result<Option<ShellCardUpsert>, CacheError> {
        self.engine.read(generation, class, |c| {
            shell_cards::get_card(c, environment_id, thread_id)
        })
    }

    pub fn cards_upsert(
        &self,
        generation: u64,
        class: WriteClass,
        cards: Vec<ShellCardUpsert>,
    ) -> Result<u64, CacheError> {
        self.engine.write(generation, class, move |c| {
            shell_cards::upsert_cards(c, &cards)
        })
    }

    pub fn cards_delete(
        &self,
        generation: u64,
        class: WriteClass,
        environment_id: String,
        thread_id: String,
    ) -> Result<bool, CacheError> {
        self.engine.write(generation, class, move |c| {
            shell_cards::delete_card(c, &environment_id, &thread_id)
        })
    }

    pub fn cards_query(
        &self,
        generation: u64,
        class: ReadClass,
        query: &ShellCardQuery,
    ) -> Result<Vec<ShellCardRecord>, CacheError> {
        self.engine
            .read(generation, class, |c| shell_cards::query_cards(c, query))
    }

    pub fn cards_query_page(
        &self,
        generation: u64,
        class: ReadClass,
        query: &ShellCardPageQuery,
    ) -> Result<ShellCardPage, CacheError> {
        self.engine.read(generation, class, |c| {
            shell_cards::query_page_keyset(c, query)
        })
    }

    pub fn cards_counts(
        &self,
        generation: u64,
        class: ReadClass,
        filter: &ShellCardCountFilter,
    ) -> Result<ShellCardCounts, CacheError> {
        self.engine
            .read(generation, class, |c| shell_cards::counts(c, filter))
    }

    pub fn cards_apply_delta(
        &self,
        generation: u64,
        class: WriteClass,
        delta: ShellCardDelta,
    ) -> Result<ShellCardSyncReport, CacheError> {
        self.engine.write(generation, class, move |c| {
            shell_cards::apply_delta(c, &delta)
        })
    }

    pub fn cards_sync_environment(
        &self,
        generation: u64,
        class: WriteClass,
        environment_id: String,
        kind_filter: Option<String>,
        cards: Vec<ShellCardUpsert>,
    ) -> Result<ShellCardSyncReport, CacheError> {
        self.engine.write(generation, class, move |c| {
            shell_cards::sync_environment_atomic(c, &environment_id, kind_filter.as_deref(), &cards)
        })
    }

    // ---- FTS5 ----

    pub fn fts_search(
        &self,
        generation: u64,
        class: ReadClass,
        query: &FtsSearchQuery,
    ) -> Result<Vec<FtsHit>, CacheError> {
        self.engine
            .read(generation, class, |c| fts::search_shell_cards(c, query))
    }

    pub fn fts_rebuild(&self, generation: u64, class: WriteClass) -> Result<(), CacheError> {
        self.engine.write(generation, class, fts::rebuild_fts_index)
    }

    pub fn fts_verify_integrity(
        &self,
        generation: u64,
        class: WriteClass,
    ) -> Result<(), CacheError> {
        self.engine
            .write(generation, class, fts::verify_fts_integrity)
    }

    // ---- Legacy Import ----

    pub fn legacy_import_status(
        &self,
        generation: u64,
        class: ReadClass,
        now_ms: i64,
    ) -> Result<MigrationReport, CacheError> {
        self.engine.read(generation, class, |c| {
            read_migration_report_on_conn(c, now_ms)
        })
    }

    /// Runs the race-free, crash-safe one-time legacy import.
    ///
    /// Fast-paths if already `ImportedPendingCleanup` or `Complete` without touching legacy files;
    /// otherwise stages legacy sources read-only under suspension accounting (`ExternalOpGuard`),
    /// then commits atomically under `PRAGMA synchronous = FULL` before authorizing cleanup.
    pub fn legacy_import_run(
        &self,
        generation: u64,
        sources: &LegacyImportSources,
        now_ms: i64,
    ) -> Result<MigrationReport, CacheError> {
        let existing = self.legacy_import_status(generation, ReadClass::Required, now_ms)?;
        if matches!(
            existing.phase,
            Some(MigrationPhase::ImportedPendingCleanup | MigrationPhase::Complete)
        ) {
            return Ok(existing);
        }
        let staged = {
            let guard = self.engine.begin_external_read(generation)?;
            stage_legacy_sources_tracked(sources, now_ms, self.path(), &guard)?
        };
        self.engine
            .write_durable(generation, WriteClass::Essential, move |c| {
                apply_staged_import(c, &staged, now_ms)
            })
    }

    pub fn legacy_import_confirm_cleanup(
        &self,
        generation: u64,
        now_ms: i64,
    ) -> Result<MigrationReport, CacheError> {
        self.engine
            .write_durable(generation, WriteClass::Essential, move |c| {
                confirm_cleanup_complete_on_conn(c, now_ms)
            })
    }
}
