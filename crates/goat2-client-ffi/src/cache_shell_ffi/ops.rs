//! Domain operation delegation helpers for `CacheShellHandle` (KV, shell cards, FTS5, legacy import).

use goat2_client_cache::fts::FtsSearchQuery;
use goat2_client_cache::kv::KvWrite;
use goat2_client_cache::legacy_import::LegacyImportSources;
use goat2_client_cache::shell_cards::{
    ShellCardCountFilter, ShellCardDelta, ShellCardPageQuery, ShellCardUpsert,
};
use goat2_client_cache::{ReadClass, WriteClass};

use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::CacheShellHandle;
use crate::cache_shell_ffi::types::{
    CacheShellError, FfiFtsHit, FfiFtsSearchQuery, FfiKvEntry, FfiKvStats, FfiKvWrite,
    FfiLegacyImportSources, FfiMigrationReport, FfiShellCard, FfiShellCardCountFilter,
    FfiShellCardCounts, FfiShellCardDelta, FfiShellCardPage, FfiShellCardPageQuery,
    FfiShellCardSyncReport,
};

impl CacheShellHandle {
    // ---- KV ----

    pub(crate) fn kv_get_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Option<FfiKvEntry>, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let entry = store.kv_get(generation, ReadClass::from(class), namespace, key, now_ms)?;
        Ok(entry.map(Into::into))
    }

    pub(crate) fn kv_get_batch_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: &str,
        keys: &[String],
        now_ms: i64,
    ) -> Result<Vec<FfiKvEntry>, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let entries =
            store.kv_get_batch(generation, ReadClass::from(class), namespace, keys, now_ms)?;
        Ok(entries.into_iter().map(Into::into).collect())
    }

    pub(crate) fn kv_set_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        write: FfiKvWrite,
    ) -> Result<(), CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        store.kv_set(generation, WriteClass::from(class), KvWrite::from(write))?;
        Ok(())
    }

    pub(crate) fn kv_set_batch_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        writes: Vec<FfiKvWrite>,
    ) -> Result<u64, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        let converted: Vec<KvWrite> = writes.into_iter().map(Into::into).collect();
        Ok(store.kv_set_batch(generation, WriteClass::from(class), converted)?)
    }

    pub(crate) fn kv_delete_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        namespace: String,
        key: String,
    ) -> Result<bool, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        Ok(store.kv_delete(generation, WriteClass::from(class), namespace, key)?)
    }

    pub(crate) fn kv_delete_namespace_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        namespace: String,
    ) -> Result<u64, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        Ok(store.kv_delete_namespace(generation, WriteClass::from(class), namespace)?)
    }

    pub(crate) fn kv_prefix_scan_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: &str,
        prefix: &str,
        limit: Option<u32>,
        now_ms: i64,
    ) -> Result<Vec<FfiKvEntry>, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let rows = store.kv_prefix_scan(
            generation,
            ReadClass::from(class),
            namespace,
            prefix,
            limit,
            now_ms,
        )?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    pub(crate) fn kv_clear_volatile_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
    ) -> Result<u64, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        Ok(store.kv_clear_volatile(generation, WriteClass::from(class))?)
    }

    pub(crate) fn kv_purge_expired_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        now_ms: i64,
    ) -> Result<u64, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        Ok(store.kv_purge_expired(generation, WriteClass::from(class), now_ms)?)
    }

    pub(crate) fn kv_stats_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        namespace: Option<&str>,
        now_ms: i64,
    ) -> Result<FfiKvStats, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let s = store.kv_stats(generation, ReadClass::from(class), namespace, now_ms)?;
        Ok(s.into())
    }

    // ---- Shell cards ----

    pub(crate) fn cards_get_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        environment_id: &str,
        thread_id: &str,
    ) -> Result<Option<FfiShellCard>, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let card = store.cards_get(
            generation,
            ReadClass::from(class),
            environment_id,
            thread_id,
        )?;
        Ok(card.map(Into::into))
    }

    pub(crate) fn cards_upsert_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        cards: Vec<FfiShellCard>,
    ) -> Result<u64, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        let converted: Vec<ShellCardUpsert> = cards.into_iter().map(Into::into).collect();
        Ok(store.cards_upsert(generation, WriteClass::from(class), converted)?)
    }

    pub(crate) fn cards_delete_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        environment_id: String,
        thread_id: String,
    ) -> Result<bool, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        Ok(store.cards_delete(
            generation,
            WriteClass::from(class),
            environment_id,
            thread_id,
        )?)
    }

    pub(crate) fn cards_query_page_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        query: FfiShellCardPageQuery,
    ) -> Result<FfiShellCardPage, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let q = ShellCardPageQuery::from(query);
        let page = store.cards_query_page(generation, ReadClass::from(class), &q)?;
        Ok(page.into())
    }

    pub(crate) fn cards_counts_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        filter: FfiShellCardCountFilter,
    ) -> Result<FfiShellCardCounts, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let f = ShellCardCountFilter::from(filter);
        let c = store.cards_counts(generation, ReadClass::from(class), &f)?;
        Ok(c.into())
    }

    pub(crate) fn cards_apply_delta_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        delta: FfiShellCardDelta,
    ) -> Result<FfiShellCardSyncReport, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        let report = store.cards_apply_delta(
            generation,
            WriteClass::from(class),
            ShellCardDelta::from(delta),
        )?;
        Ok(report.into())
    }

    pub(crate) fn cards_sync_environment_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
        environment_id: String,
        kind_filter: Option<String>,
        cards: Vec<FfiShellCard>,
    ) -> Result<FfiShellCardSyncReport, CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        let converted: Vec<ShellCardUpsert> = cards.into_iter().map(Into::into).collect();
        let report = store.cards_sync_environment(
            generation,
            WriteClass::from(class),
            environment_id,
            kind_filter,
            converted,
        )?;
        Ok(report.into())
    }

    // ---- FTS5 ----

    pub(crate) fn fts_search_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        query: FfiFtsSearchQuery,
    ) -> Result<Vec<FfiFtsHit>, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let q = FtsSearchQuery::from(query);
        let hits = store.fts_search(generation, ReadClass::from(class), &q)?;
        Ok(hits.into_iter().map(Into::into).collect())
    }

    pub(crate) fn fts_rebuild_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
    ) -> Result<(), CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        store.fts_rebuild(generation, WriteClass::from(class))?;
        Ok(())
    }

    pub(crate) fn fts_verify_integrity_impl(
        &self,
        generation: u64,
        class: CacheWriteClass,
    ) -> Result<(), CacheShellError> {
        let store = self.store_for(generation, class == CacheWriteClass::Essential)?;
        store.fts_verify_integrity(generation, WriteClass::from(class))?;
        Ok(())
    }

    // ---- Legacy import ----

    pub(crate) fn legacy_import_status_impl(
        &self,
        generation: u64,
        class: CacheReadClass,
        now_ms: i64,
    ) -> Result<FfiMigrationReport, CacheShellError> {
        let store = self.store_for(generation, class == CacheReadClass::Required)?;
        let report = store.legacy_import_status(generation, ReadClass::from(class), now_ms)?;
        Ok(report.into())
    }

    pub(crate) fn legacy_import_run_impl(
        &self,
        generation: u64,
        sources: FfiLegacyImportSources,
        now_ms: i64,
    ) -> Result<FfiMigrationReport, CacheShellError> {
        let store = self.store_for(generation, true)?;
        let converted = LegacyImportSources::from(sources);
        let report = store.legacy_import_run(generation, &converted, now_ms)?;
        Ok(report.into())
    }

    pub(crate) fn legacy_import_confirm_cleanup_impl(
        &self,
        generation: u64,
        now_ms: i64,
    ) -> Result<FfiMigrationReport, CacheShellError> {
        let store = self.store_for(generation, true)?;
        let report = store.legacy_import_confirm_cleanup(generation, now_ms)?;
        Ok(report.into())
    }
}
