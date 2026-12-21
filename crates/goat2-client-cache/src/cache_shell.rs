//! Unified mobile shell store (`kv_entries`, indexed `shell_cards`, and O(machines) `shell_summary`)
//! read entrypoints on [`ClientCache`].

use crate::cache::ClientCache;
use crate::error::CacheError;
use crate::model::{
    CardQueryCursor, CardQueryFilter, KvEntry, ReadClass, ShellCardKey, ShellCardRecord,
    ShellCardsPage, ShellSummary, Stamped,
};
use crate::{kv_store, shell_store};

impl ClientCache {
    /// Reads one KV metadata entry; returns `None` when absent or expired at `now_ms`.
    pub fn get_kv(
        &self,
        generation: u64,
        class: ReadClass,
        key: &str,
        now_ms: Option<i64>,
    ) -> Result<Stamped<Option<KvEntry>>, CacheError> {
        self.read(generation, class, |conn| {
            kv_store::get_kv(conn, key, now_ms)
        })
    }

    /// Reads multiple KV metadata entries in one read transaction.
    pub fn get_kv_batch(
        &self,
        generation: u64,
        class: ReadClass,
        keys: &[String],
        now_ms: Option<i64>,
    ) -> Result<Stamped<Vec<KvEntry>>, CacheError> {
        self.read(generation, class, |conn| {
            kv_store::get_kv_batch(conn, keys, now_ms)
        })
    }

    /// Lists live KV entries whose keys start with `prefix` (strictly after `after_key` when paginating),
    /// ordered lexicographically.
    pub fn list_kv_prefix(
        &self,
        generation: u64,
        class: ReadClass,
        prefix: &str,
        after_key: Option<&str>,
        now_ms: Option<i64>,
        limit: u32,
    ) -> Result<Stamped<Vec<KvEntry>>, CacheError> {
        self.read(generation, class, |conn| {
            kv_store::list_kv_prefix(conn, prefix, after_key, now_ms, limit)
        })
    }

    /// Cursor-paged indexed query over `shell_cards`, ordered deterministically by
    /// `updated_at_ms DESC, thread_id ASC, machine_id ASC`.
    pub fn query_cards(
        &self,
        generation: u64,
        class: ReadClass,
        filter: &CardQueryFilter,
        cursor: Option<&CardQueryCursor>,
        limit: u32,
    ) -> Result<Stamped<ShellCardsPage>, CacheError> {
        self.read(generation, class, |conn| {
            shell_store::query_cards(conn, filter, cursor, limit)
        })
    }

    /// Diagnostic `EXPLAIN QUERY PLAN` lines for `query_cards` under the given filter and cursor.
    pub fn explain_query_plan(
        &self,
        generation: u64,
        class: ReadClass,
        filter: &CardQueryFilter,
        cursor: Option<&CardQueryCursor>,
        limit: u32,
    ) -> Result<Stamped<Vec<String>>, CacheError> {
        self.read(generation, class, |conn| {
            shell_store::explain_query_plan(conn, filter, cursor, limit)
        })
    }

    /// Global, per-machine, per-launcher, and per-project counts read in
    /// O(machines + launchers + projects) from materialized count tables.
    pub fn shell_summary(
        &self,
        generation: u64,
        class: ReadClass,
    ) -> Result<Stamped<ShellSummary>, CacheError> {
        self.read(generation, class, shell_store::shell_summary)
    }

    /// Batched primary-key lookup of shell cards by `(machine_id, thread_id)` in O(K log N).
    pub fn get_shell_cards(
        &self,
        generation: u64,
        class: ReadClass,
        keys: &[ShellCardKey],
    ) -> Result<Stamped<Vec<ShellCardRecord>>, CacheError> {
        self.read(generation, class, |conn| {
            shell_store::get_shell_cards(conn, keys)
        })
    }
}
