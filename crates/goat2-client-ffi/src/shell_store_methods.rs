//! UniFFI `ConversationCache` methods for OPT-20 unified shell store (`kv_entries`, indexed
//! `shell_cards`, and O(machines) `shell_summary`).

mod machine_cache;

use goat2_client_cache::{CacheWrite, CardQueryCursor, CardQueryFilter, ShellCardKey};

use crate::cache::{
    CacheReadClass, CacheWriteClass, CacheWriteReceipt, ConversationCache, ConversationCacheError,
};
use crate::shell_store_ffi::{
    FfiCacheKvEntry, FfiCacheShellCardKey, FfiCardQueryCursor, FfiCardQueryFilter,
    FfiShellCardRecord, FfiShellCardsPage, FfiShellSummary,
};

#[uniffi::export]
impl ConversationCache {
    /// Upserts one bounded KV entry (`kv_entries`); identical writes add 0 WAL frames.
    pub fn put_kv(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        entry: FfiCacheKvEntry,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(
            generation,
            kind,
            CacheWrite::PutKv {
                key: entry.key,
                value: entry.value,
                version: entry.version,
                updated_at_ms: entry.updated_at_ms,
                expires_at_ms: entry.expires_at_ms,
            },
        )
    }

    /// Reads one live KV entry (`None` when absent or expired at `now_ms`).
    pub fn get_kv(
        &self,
        generation: u64,
        kind: CacheReadClass,
        key: String,
        now_ms: Option<i64>,
    ) -> Result<Option<FfiCacheKvEntry>, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let stamped = cache.get_kv(generation, kind.into(), &key, now_ms)?;
        Ok(stamped.value.map(FfiCacheKvEntry::from))
    }

    /// Reads multiple live KV entries in one read transaction.
    pub fn get_kv_batch(
        &self,
        generation: u64,
        kind: CacheReadClass,
        keys: Vec<String>,
        now_ms: Option<i64>,
    ) -> Result<Vec<FfiCacheKvEntry>, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let stamped = cache.get_kv_batch(generation, kind.into(), &keys, now_ms)?;
        Ok(stamped
            .value
            .into_iter()
            .map(FfiCacheKvEntry::from)
            .collect())
    }

    /// Lists live KV entries whose keys start with `prefix` (strictly after `after_key` when paginating),
    /// ordered lexicographically.
    pub fn list_kv_prefix(
        &self,
        generation: u64,
        kind: CacheReadClass,
        prefix: String,
        after_key: Option<String>,
        now_ms: Option<i64>,
        limit: u32,
    ) -> Result<Vec<FfiCacheKvEntry>, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let stamped = cache.list_kv_prefix(
            generation,
            kind.into(),
            &prefix,
            after_key.as_deref(),
            now_ms,
            limit,
        )?;
        Ok(stamped
            .value
            .into_iter()
            .map(FfiCacheKvEntry::from)
            .collect())
    }

    /// Deletes one KV entry by key.
    pub fn delete_kv(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        key: String,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(generation, kind, CacheWrite::DeleteKv { key })
    }

    /// Deletes all KV entries whose keys start with `prefix`.
    pub fn clear_kv_prefix(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        prefix: String,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(generation, kind, CacheWrite::ClearKvPrefix { prefix })
    }

    /// Deletes all KV entries.
    pub fn clear_all_kv(
        &self,
        generation: u64,
        kind: CacheWriteClass,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(generation, kind, CacheWrite::ClearAllKv)
    }

    /// Prunes expired KV entries (`expires_at_ms <= now_ms`).
    pub fn prune_expired_kv(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        now_ms: i64,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(generation, kind, CacheWrite::PruneExpiredKv { now_ms })
    }

    /// Atomic delta upsert of indexed shell cards (`shell_cards`); identical rows add 0 WAL frames.
    pub fn upsert_shell_cards(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        cards: Vec<FfiShellCardRecord>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(
            generation,
            kind,
            CacheWrite::UpsertShellCards {
                cards: cards.into_iter().map(Into::into).collect(),
            },
        )
    }

    /// Atomic delta delete of shell cards by `(machine_id, thread_id)`.
    pub fn delete_shell_cards(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        keys: Vec<FfiCacheShellCardKey>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(
            generation,
            kind,
            CacheWrite::DeleteShellCards {
                keys: keys.into_iter().map(Into::into).collect(),
            },
        )
    }

    /// Atomically applies shell card delta upserts/deletes and KV cursor/metadata updates in one transaction.
    pub fn sync_shell_delta(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        upserts: Vec<FfiShellCardRecord>,
        deletes: Vec<FfiCacheShellCardKey>,
        kv_puts: Vec<FfiCacheKvEntry>,
        kv_deletes: Vec<String>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let mut ops = Vec::with_capacity(2 + kv_puts.len() + kv_deletes.len());
        if !upserts.is_empty() {
            ops.push(CacheWrite::UpsertShellCards {
                cards: upserts.into_iter().map(Into::into).collect(),
            });
        }
        if !deletes.is_empty() {
            ops.push(CacheWrite::DeleteShellCards {
                keys: deletes.into_iter().map(Into::into).collect(),
            });
        }
        for entry in kv_puts {
            ops.push(CacheWrite::PutKv {
                key: entry.key,
                value: entry.value,
                version: entry.version,
                updated_at_ms: entry.updated_at_ms,
                expires_at_ms: entry.expires_at_ms,
            });
        }
        for key in kv_deletes {
            ops.push(CacheWrite::DeleteKv { key });
        }
        self.commit(generation, kind, CacheWrite::Batch(ops))
    }

    /// Removes all shell cards belonging to `machine_id`.
    pub fn clear_shell_machine(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        machine_id: String,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(
            generation,
            kind,
            CacheWrite::ClearShellMachine { machine_id },
        )
    }

    /// Removes all shell cards across all machines.
    pub fn clear_all_shell_cards(
        &self,
        generation: u64,
        kind: CacheWriteClass,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        self.commit(generation, kind, CacheWrite::ClearAllShellCards)
    }

    /// Cursor-paged indexed query over `shell_cards`, sorted deterministically by
    /// `updated_at_ms DESC, thread_id ASC, machine_id ASC`.
    pub fn query_cards(
        &self,
        generation: u64,
        kind: CacheReadClass,
        filter: FfiCardQueryFilter,
        cursor: Option<FfiCardQueryCursor>,
        limit: u32,
    ) -> Result<FfiShellCardsPage, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let cache_filter = CardQueryFilter::from(&filter);
        let cache_cursor = cursor.as_ref().map(CardQueryCursor::from);
        let stamped = cache.query_cards(
            generation,
            kind.into(),
            &cache_filter,
            cache_cursor.as_ref(),
            limit,
        )?;
        Ok(FfiShellCardsPage::from(stamped.value))
    }

    /// Global, per-machine, per-launcher, and per-project shell card counts in
    /// O(machines + launchers + projects).
    pub fn shell_summary(
        &self,
        generation: u64,
        kind: CacheReadClass,
    ) -> Result<FfiShellSummary, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let stamped = cache.shell_summary(generation, kind.into())?;
        Ok(FfiShellSummary::from(stamped.value))
    }

    /// Batched primary-key lookup of shell cards by `(machine_id, thread_id)` in O(K log N).
    pub fn get_shell_cards(
        &self,
        generation: u64,
        kind: CacheReadClass,
        keys: Vec<FfiCacheShellCardKey>,
    ) -> Result<Vec<FfiShellCardRecord>, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let cache_keys: Vec<ShellCardKey> = keys.into_iter().map(Into::into).collect();
        let stamped = cache.get_shell_cards(generation, kind.into(), &cache_keys)?;
        Ok(stamped
            .value
            .into_iter()
            .map(FfiShellCardRecord::from)
            .collect())
    }
}

/// Not called by an app today, so not exported.
impl ConversationCache {
    /// Upserts a batch of bounded KV entries in one transaction.
    pub fn put_kv_batch(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        entries: Vec<FfiCacheKvEntry>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let ops = entries
            .into_iter()
            .map(|entry| CacheWrite::PutKv {
                key: entry.key,
                value: entry.value,
                version: entry.version,
                updated_at_ms: entry.updated_at_ms,
                expires_at_ms: entry.expires_at_ms,
            })
            .collect();
        self.commit(generation, kind, CacheWrite::Batch(ops))
    }
}
