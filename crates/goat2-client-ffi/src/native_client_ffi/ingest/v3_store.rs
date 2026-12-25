//! SQLite v3 `shell_store` persistence, cold-start v2->v3 migration, `CardIndexes` hydration,
//! ergonomic indexed queries, and O(1) materialized counts.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;

use goat2_client_cache::shell_cards::MAX_SHELL_CARD_LIMIT;
use goat2_client_cache::{
    CacheWrite, MAX_SHELL_CARDS_PAGE, MAX_SHELL_CARDS_PER_WRITE, PRIORITY_FLAG_NEEDS_YOU,
    PRIORITY_FLAG_PINNED, PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD,
};
use goat2_client_core::pipeline::types::ParsedShellCard;

use crate::cache::{CARD_CURSOR_PREFIX, CacheReadClass, CacheWriteClass, ConversationCache};
use crate::cache_shell_ffi::{
    FfiShellCard, FfiShellCardBucketCount, FfiShellCardCountFilter, FfiShellCardCounts,
    FfiShellCardPageQuery,
};
use crate::shell_store_ffi::{
    FfiCacheKvEntry, FfiCacheShellCardKey, FfiCardQueryFilter, FfiShellCardRecord,
    FfiShellCardsPage, FfiShellSummary,
};

use super::super::pipeline::MegazordInner;
use super::super::types::{FfiNativeClientError, FfiRootCardsPageQuery};
use super::cursor_kv::system_now_i64;
use super::parser_cards::{extract_card_lineage, extract_card_v3_meta};
use super::shell_sync::MAX_SYNC_ENVIRONMENT_CARDS;

/// Cards a launch starts with before a host answers.
const MAX_OFFLINE_CARDS: u32 = 200;
/// Conservative per-transaction byte ceiling for v3 shell card batches (safely below
/// `goat2_client_cache::MAX_PAYLOAD_BYTES_PER_WRITE = 8 MiB`).
const V3_CHUNK_MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
/// Durable two-state KV sentinel in `conversations.sqlite` tracking v2 -> v3 shell migration
/// (`"in_progress"` while migrating so crashes resume pages 2..N, `"done"` once complete).
const V2_MIGRATION_SENTINEL_KEY: &str = "goat2:v3_shell_migrated_from_v2";
const V2_MIGRATION_STATE_IN_PROGRESS: &[u8] = b"in_progress";
const V2_MIGRATION_STATE_DONE: &[u8] = b"done";

pub(super) fn parsed_card_to_index_record(
    card: &ParsedShellCard,
    fallback_env: &str,
    fallback_ts_ms: i64,
) -> FfiShellCardRecord {
    let mut priority_flags = 0u32;
    if card.needs_you {
        priority_flags |= PRIORITY_FLAG_NEEDS_YOU;
    }
    if card.is_running {
        priority_flags |= PRIORITY_FLAG_RUNNING;
    }
    if card.unread_count > 0 {
        priority_flags |= PRIORITY_FLAG_UNREAD;
    }
    if extract_card_v3_meta(&card.json_blob).pinned {
        priority_flags |= PRIORITY_FLAG_PINNED;
    }
    let (parent_thread_id, launcher_key) = extract_card_lineage(&card.json_blob);
    let is_root = parent_thread_id.is_none();
    FfiShellCardRecord {
        machine_id: card
            .environment_id
            .clone()
            .unwrap_or_else(|| fallback_env.to_owned()),
        thread_id: card.thread_id.clone(),
        project_id: card.project_id.clone(),
        parent_thread_id,
        title: card.title.clone(),
        status: card.status.clone(),
        running: card.is_running,
        needs_you: card.needs_you,
        archived: card.is_archived,
        updated_at_ms: card.sort_ts_ms.unwrap_or(fallback_ts_ms),
        card_seq: 0,
        payload: card.json_blob.as_bytes().to_vec(),
        launcher_key,
        is_root,
        priority_flags,
    }
}

pub(super) fn dedup_and_bound_index_records(
    records: Vec<FfiShellCardRecord>,
) -> Vec<FfiShellCardRecord> {
    let mut best_by_id: HashMap<String, (usize, FfiShellCardRecord)> =
        HashMap::with_capacity(records.len());
    for (idx, rec) in records.into_iter().enumerate() {
        match best_by_id.get_mut(&rec.thread_id) {
            Some((prev_idx, prev_rec)) => {
                if rec.updated_at_ms >= prev_rec.updated_at_ms {
                    *prev_idx = idx;
                    *prev_rec = rec;
                }
            }
            None => {
                best_by_id.insert(rec.thread_id.clone(), (idx, rec));
            }
        }
    }
    let mut out: Vec<FfiShellCardRecord> = best_by_id.into_values().map(|(_, r)| r).collect();
    if out.len() > MAX_SYNC_ENVIRONMENT_CARDS {
        out.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| b.thread_id.cmp(&a.thread_id))
        });
        out.truncate(MAX_SYNC_ENVIRONMENT_CARDS);
    }
    out
}

/// Single shared validation + normalization helper for `SyncEnvironmentCards` (non-bot) used by
/// BOTH `sync_card_indexes_for_actions` and `apply_shell_persist_actions_locked` so in-memory
/// `CardIndexes` and SQLite v3 `shell_store` always accept or reject the exact same batches (`P1-4`).
pub(super) fn prepare_sync_env_v3_records(
    environment_id: &str,
    kind_filter: &Option<String>,
    cards: &[ParsedShellCard],
    fallback_ts_ms: i64,
) -> Option<Vec<FfiShellCardRecord>> {
    if environment_id.is_empty() {
        return None;
    }
    if let Some(kind) = kind_filter.as_deref()
        && kind.is_empty()
    {
        return None;
    }
    let mut records = Vec::with_capacity(cards.len());
    for card in cards {
        if card.kind != "thread" {
            continue;
        }
        let rec = parsed_card_to_index_record(card, environment_id, fallback_ts_ms);
        if rec.machine_id != environment_id || rec.thread_id.is_empty() {
            return None;
        }
        records.push(rec);
    }
    Some(dedup_and_bound_index_records(records))
}

/// Shared normalization for `UpsertCards` (thread cards): drops any malformed entry with empty
/// `machine_id` or `thread_id` before BOTH `CardIndexes` and SQLite v3 upsert so one bad card
/// never causes `CacheWrite::validate()` to reject an entire 512-card chunk (`P1-4`).
pub(super) fn prepare_upsert_v3_records(
    fallback_env: &str,
    cards: &[ParsedShellCard],
    fallback_ts_ms: i64,
) -> Vec<FfiShellCardRecord> {
    cards
        .iter()
        .filter(|c| c.kind == "thread")
        .map(|c| parsed_card_to_index_record(c, fallback_env, fallback_ts_ms))
        .filter(|r| !r.machine_id.is_empty() && !r.thread_id.is_empty())
        .collect()
}

fn record_approx_bytes(card: &FfiShellCardRecord) -> usize {
    card.machine_id
        .len()
        .saturating_add(card.thread_id.len())
        .saturating_add(card.project_id.len())
        .saturating_add(card.parent_thread_id.as_ref().map_or(0, String::len))
        .saturating_add(card.launcher_key.as_ref().map_or(0, String::len))
        .saturating_add(card.title.len())
        .saturating_add(card.status.len())
        .saturating_add(card.payload.len())
}

/// Upsert v3 shell cards in bounded transactions obeying BOTH `MAX_SHELL_CARDS_PER_WRITE` (512)
/// and `V3_CHUNK_MAX_PAYLOAD_BYTES` (4 MiB, safely under 8 MiB `MAX_PAYLOAD_BYTES_PER_WRITE`).
pub(super) fn upsert_v3_cards_chunked(
    conversation_cache: &ConversationCache,
    conv_gen: u64,
    write_class: CacheWriteClass,
    records: &[FfiShellCardRecord],
    should_continue: impl Fn() -> bool,
) -> Result<u64, String> {
    if records.is_empty() {
        return Ok(0);
    }
    let mut written = 0u64;
    let mut chunk: Vec<FfiShellCardRecord> =
        Vec::with_capacity(records.len().min(MAX_SHELL_CARDS_PER_WRITE));
    let mut chunk_bytes = 0usize;

    for record in records {
        if !should_continue() {
            return Err("aborted before completing v3 upsert".into());
        }
        let rec_bytes = record_approx_bytes(record);
        if !chunk.is_empty()
            && (chunk.len() >= MAX_SHELL_CARDS_PER_WRITE
                || chunk_bytes.saturating_add(rec_bytes) > V3_CHUNK_MAX_PAYLOAD_BYTES)
        {
            let count = chunk.len() as u64;
            conversation_cache
                .upsert_shell_cards(conv_gen, write_class, std::mem::take(&mut chunk))
                .map_err(|e| e.to_string())?;
            written = written.saturating_add(count);
            chunk_bytes = 0;
        }
        chunk_bytes = chunk_bytes.saturating_add(rec_bytes);
        chunk.push(record.clone());
    }

    if !chunk.is_empty() {
        if !should_continue() {
            return Err("aborted before final v3 upsert chunk".into());
        }
        let count = chunk.len() as u64;
        conversation_cache
            .upsert_shell_cards(conv_gen, write_class, chunk)
            .map_err(|e| e.to_string())?;
        written = written.saturating_add(count);
    }
    Ok(written)
}

/// Convert a legacy v2 `FfiShellCard` (from `shell-store.sqlite` or synthetic streaming) into
/// a SQLite v3 `FfiShellCardRecord` preserving lineage (`parent_thread_id`, `launcher_key`,
/// `is_root`), compound `needs_you`/`running`/`archived`/`pinned`/`pinnedAt` flags, and `payload`.
pub(super) fn v2_card_to_v3_record(card: &FfiShellCard) -> FfiShellCardRecord {
    let json_meta = extract_card_v3_meta(&card.json_blob);
    let archived = card.status == "archived" || json_meta.archived;
    let needs_you = !archived
        && (matches!(card.status.as_str(), "needs_you" | "waiting") || json_meta.needs_you);
    let running = !archived && (card.status == "running" || json_meta.running);
    let mut priority_flags = 0u32;
    if needs_you {
        priority_flags |= PRIORITY_FLAG_NEEDS_YOU;
    }
    if running {
        priority_flags |= PRIORITY_FLAG_RUNNING;
    }
    if card.unread_count > 0 || json_meta.unread {
        priority_flags |= PRIORITY_FLAG_UNREAD;
    }
    if json_meta.pinned {
        priority_flags |= PRIORITY_FLAG_PINNED;
    }
    let (parent_thread_id, launcher_key) = extract_card_lineage(&card.json_blob);
    let is_root = parent_thread_id.is_none();
    FfiShellCardRecord {
        machine_id: card.environment_id.clone(),
        thread_id: card.thread_id.clone(),
        project_id: card.project_id.clone(),
        parent_thread_id,
        title: card.title.clone(),
        status: card.status.clone(),
        running,
        needs_you,
        archived,
        updated_at_ms: card.sort_ts_ms,
        card_seq: 0,
        payload: card.json_blob.as_bytes().to_vec(),
        launcher_key,
        is_root,
        priority_flags,
    }
}

pub(super) fn is_synthetic_v3_card(card: &FfiShellCardRecord) -> bool {
    card.project_id == "default"
        && std::str::from_utf8(&card.payload)
            .ok()
            .is_some_and(|s| s.contains("\"totalUtf16Len\""))
}

/// Merge a live synthetic streaming card (`meta_to_shell_card`) onto an existing authoritative
/// SQLite v3 `shell_cards` row without clobbering `project_id`, `parent_thread_id`, `launcher_key`,
/// `is_root`, `payload`, `card_seq`, `archived`, or non-runtime `priority_flags`.
pub(super) fn merge_synthetic_v3_card_with_existing(
    mut existing: FfiShellCardRecord,
    live: FfiShellCardRecord,
) -> FfiShellCardRecord {
    if is_synthetic_v3_card(&existing) {
        return live;
    }
    if !live.title.is_empty() && (existing.title.is_empty() || live.title != live.thread_id) {
        existing.title = live.title;
    }
    if !existing.archived {
        if live.needs_you {
            existing.status = "needs_you".to_owned();
            existing.needs_you = true;
            existing.running = live.running;
            existing.priority_flags |= PRIORITY_FLAG_NEEDS_YOU;
            if live.running {
                existing.priority_flags |= PRIORITY_FLAG_RUNNING;
            } else {
                existing.priority_flags &= !PRIORITY_FLAG_RUNNING;
            }
        } else if live.running {
            existing.status = "running".to_owned();
            existing.running = true;
            existing.needs_you = false;
            existing.priority_flags |= PRIORITY_FLAG_RUNNING;
            existing.priority_flags &= !PRIORITY_FLAG_NEEDS_YOU;
        } else if existing.status == "running" || existing.running {
            existing.status = "idle".to_owned();
            existing.running = false;
            existing.priority_flags &= !PRIORITY_FLAG_RUNNING;
        }
    }
    existing.updated_at_ms = existing.updated_at_ms.max(live.updated_at_ms);
    existing
}

impl MegazordInner {
    /// Atomically synchronize one environment's thread cards into SQLite v3 `shell_store`
    /// (`conversation_cache`), chunked for `> 512` (10,000+ card fleets) and pruning stale rows.
    /// Updates per-environment persist-failure fencing so `set_card_sync_cursor` can never outrun
    /// a dropped or failed sync.
    pub(super) fn sync_environment_cards_v3(
        &self,
        conv_gen: u64,
        environment_id: &str,
        kind_filter: &Option<String>,
        records: Vec<FfiShellCardRecord>,
    ) -> bool {
        if environment_id.is_empty() {
            return false;
        }
        if let Some(kind) = kind_filter.as_deref()
            && kind.is_empty()
        {
            return false;
        }
        for rec in &records {
            if rec.machine_id != environment_id || rec.thread_id.is_empty() {
                return false;
            }
        }

        let records = dedup_and_bound_index_records(records);
        if records.is_empty() {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                self.mark_env_card_persist_failed(environment_id);
                return false;
            }
            if self
                .conversation_cache
                .clear_shell_machine(
                    conv_gen,
                    CacheWriteClass::Optional,
                    environment_id.to_owned(),
                )
                .is_ok()
            {
                self.clear_env_card_persist_failed(environment_id);
                return true;
            }
            self.mark_env_card_persist_failed(environment_id);
            return false;
        }

        let keep_ids: HashSet<String> = records.iter().map(|r| r.thread_id.clone()).collect();

        if upsert_v3_cards_chunked(
            &self.conversation_cache,
            conv_gen,
            CacheWriteClass::Optional,
            &records,
            || self.cache_writes_enabled.load(Ordering::Acquire),
        )
        .is_err()
        {
            self.mark_env_card_persist_failed(environment_id);
            return false;
        }

        let mut stale_keys: Vec<FfiCacheShellCardKey> = Vec::new();
        let mut cursor = None;
        let filter = FfiCardQueryFilter {
            machine_id: Some(environment_id.to_owned()),
            ..FfiCardQueryFilter::default()
        };
        loop {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                self.mark_env_card_persist_failed(environment_id);
                return false;
            }
            let Ok(page) = self.conversation_cache.query_cards(
                conv_gen,
                CacheReadClass::Speculative,
                filter.clone(),
                cursor.clone(),
                MAX_SHELL_CARDS_PAGE,
            ) else {
                self.mark_env_card_persist_failed(environment_id);
                return false;
            };
            for item in page.cards {
                if !keep_ids.contains(&item.thread_id) {
                    stale_keys.push(FfiCacheShellCardKey {
                        machine_id: item.machine_id,
                        thread_id: item.thread_id,
                    });
                }
            }
            if !page.has_more {
                break;
            }
            let Some(next) = page.next_cursor else {
                break;
            };
            if cursor.as_ref() == Some(&next) {
                break;
            }
            cursor = Some(next);
        }

        for chunk in stale_keys.chunks(MAX_SHELL_CARDS_PER_WRITE) {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                self.mark_env_card_persist_failed(environment_id);
                return false;
            }
            if self
                .conversation_cache
                .delete_shell_cards(conv_gen, CacheWriteClass::Optional, chunk.to_vec())
                .is_err()
            {
                self.mark_env_card_persist_failed(environment_id);
                return false;
            }
        }
        self.clear_env_card_persist_failed(environment_id);
        true
    }

    /// Cold-start backwards-compatible migration from legacy v2 `shell-store.sqlite` into SQLite v3
    /// `shell_store` (`conversations.sqlite`) + immediate `CardIndexes` hydration.
    pub(crate) fn cold_start_migrate_and_hydrate(
        &self,
        conversations_db_path: &Path,
        shell_store_path: &Path,
    ) {
        let conv_exists = conversations_db_path.exists();
        let shell_exists = shell_store_path.exists();
        if !conv_exists && !shell_exists {
            return;
        }

        if shell_exists {
            self.migrate_v2_shell_cards_if_needed();
        }
        if conv_exists || conversations_db_path.exists() {
            self.trim_offline_cards();
            let _ = self.hydrate_card_indexes_internal();
        }
    }

    /// Cuts the saved cards to [MAX_OFFLINE_CARDS]. Only at launch, before an app reads a cursor: while the app runs, the
    /// cards and the cursor move on together, and the lists read these rows.
    fn trim_offline_cards(&self) {
        // A cut that fails leaves the longer list and its cursors as they were, which is still a correct list.
        let _ = self.conversation_cache.commit(
            self.conversation_cache.generation(),
            CacheWriteClass::Essential,
            CacheWrite::TrimShellCards {
                keep: MAX_OFFLINE_CARDS,
                clear_kv_prefix: CARD_CURSOR_PREFIX.to_owned(),
            },
        );
    }

    pub(super) fn ensure_v2_migration_sealed(&self, conv_gen: u64) {
        if self.v2_migration_sealed.load(Ordering::Acquire) {
            return;
        }
        if self.write_v2_migration_sentinel(conv_gen, V2_MIGRATION_STATE_DONE) {
            self.v2_migration_sealed.store(true, Ordering::Release);
        }
    }

    fn write_v2_migration_sentinel(&self, conv_gen: u64, state: &[u8]) -> bool {
        self.conversation_cache
            .put_kv(
                conv_gen,
                CacheWriteClass::Essential,
                FfiCacheKvEntry {
                    key: V2_MIGRATION_SENTINEL_KEY.to_owned(),
                    value: state.to_vec(),
                    version: 1,
                    updated_at_ms: system_now_i64(),
                    expires_at_ms: None,
                },
            )
            .is_ok()
    }

    fn migrate_v2_shell_cards_if_needed(&self) {
        let conv_gen = self.conversation_cache.generation();
        let Ok(sentinel) = self.conversation_cache.get_kv(
            conv_gen,
            CacheReadClass::Required,
            V2_MIGRATION_SENTINEL_KEY.to_owned(),
            None,
        ) else {
            return;
        };
        match sentinel.as_ref().map(|e| e.value.as_slice()) {
            // Already finished (accepts legacy `b"1"` as well as `b"done"`): never open v2 DB.
            Some(V2_MIGRATION_STATE_DONE) | Some(b"1") => {
                self.v2_migration_sealed.store(true, Ordering::Release);
                return;
            }
            // Prior migration crashed/failed mid-way: re-run idempotent import even when v3 already
            // holds partial pages from the interrupted attempt!
            Some(V2_MIGRATION_STATE_IN_PROGRESS) => {}
            _ => {
                let Ok(summary) = self
                    .conversation_cache
                    .shell_summary(conv_gen, CacheReadClass::Required)
                else {
                    return;
                };
                if summary.total_cards > 0 || summary.archived_cards > 0 {
                    // Existing v3 DB (e.g. RN or native v3 user): seal sentinel as `"done"` so a
                    // future `cards_reset` clearing v3 can NEVER resurrect stale v2/mirrored rows.
                    if self.write_v2_migration_sentinel(conv_gen, V2_MIGRATION_STATE_DONE) {
                        self.v2_migration_sealed.store(true, Ordering::Release);
                    }
                    return;
                }
                if !self.write_v2_migration_sentinel(conv_gen, V2_MIGRATION_STATE_IN_PROGRESS) {
                    return;
                }
            }
        }

        let shell_gen = self.shell_cache.generation();
        let mut cursor = None;
        let mut migrated = 0usize;
        let mut migration_ok = true;

        loop {
            let Ok(page) = self.shell_cache.cards_query_page(
                shell_gen,
                CacheReadClass::Required,
                FfiShellCardPageQuery {
                    environment_id: None,
                    kind: Some("thread".to_owned()),
                    status: None,
                    owned_only: false,
                    cursor: cursor.clone(),
                    limit: Some(MAX_SHELL_CARD_LIMIT),
                },
            ) else {
                migration_ok = false;
                break;
            };

            let mut records: Vec<FfiShellCardRecord> = Vec::with_capacity(page.items.len());
            for item in &page.items {
                if migrated >= MAX_SYNC_ENVIRONMENT_CARDS {
                    break;
                }
                if !item.environment_id.is_empty() && !item.thread_id.is_empty() {
                    records.push(v2_card_to_v3_record(item));
                    migrated += 1;
                }
            }

            if !records.is_empty()
                && upsert_v3_cards_chunked(
                    &self.conversation_cache,
                    conv_gen,
                    CacheWriteClass::Essential,
                    &records,
                    || true,
                )
                .is_err()
            {
                migration_ok = false;
                break;
            }

            if migrated >= MAX_SYNC_ENVIRONMENT_CARDS || !page.has_more {
                break;
            }
            let Some(next) = page.next_cursor else {
                break;
            };
            if cursor.as_ref() == Some(&next) {
                break;
            }
            cursor = Some(next);
        }

        if migration_ok && self.write_v2_migration_sentinel(conv_gen, V2_MIGRATION_STATE_DONE) {
            self.v2_migration_sealed.store(true, Ordering::Release);
        }
    }

    /// Explicit UniFFI entry point: drains pending `shell_write_queue` mutations first so explicit
    /// hydration never overwrites fresher live cards or resurrects deleted cards with stale rows.
    pub(crate) fn hydrate_card_indexes_sync_internal(&self) -> Result<u64, FfiNativeClientError> {
        if self.cache_writes_enabled.load(Ordering::Acquire) {
            let _ = self.flush_dirty_shell_cards_sync();
        }
        self.hydrate_card_indexes_internal()
    }

    /// Hydrate in-memory `self.card_indexes` from SQLite v3 `shell_store` (`conversation_cache`),
    /// bounded at `MAX_SYNC_ENVIRONMENT_CARDS`, returning the number of cards hydrated.
    pub(crate) fn hydrate_card_indexes_internal(&self) -> Result<u64, FfiNativeClientError> {
        let conv_gen = self.conversation_cache.generation();
        let mut cursor = None;
        let mut hydrated = 0u64;
        let filter = FfiCardQueryFilter::default();

        loop {
            let page = self
                .conversation_cache
                .query_cards(
                    conv_gen,
                    CacheReadClass::Required,
                    filter.clone(),
                    cursor.clone(),
                    MAX_SHELL_CARDS_PAGE,
                )
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason: e.to_string(),
                })?;

            if page.cards.is_empty() {
                break;
            }

            let remaining = (MAX_SYNC_ENVIRONMENT_CARDS as u64).saturating_sub(hydrated);
            if remaining == 0 {
                break;
            }
            let mut batch = page.cards;
            if (batch.len() as u64) > remaining {
                batch.truncate(remaining as usize);
            }
            let batch_len = batch.len() as u64;
            self.card_indexes.upsert_shell_cards(batch).map_err(|e| {
                FfiNativeClientError::SubsystemFailed {
                    subsystem: "card_indexes".into(),
                    reason: e.to_string(),
                }
            })?;
            hydrated = hydrated.saturating_add(batch_len);

            if hydrated >= MAX_SYNC_ENVIRONMENT_CARDS as u64 || !page.has_more {
                break;
            }
            let Some(next) = page.next_cursor else {
                break;
            };
            if cursor.as_ref() == Some(&next) {
                break;
            }
            cursor = Some(next);
        }

        Ok(hydrated)
    }

    /// Ergonomic indexed query over SQLite v3 `shell_cards` using partial indexes + FTS5.
    pub(crate) fn query_root_cards_page_internal(
        &self,
        query: FfiRootCardsPageQuery,
    ) -> Result<FfiShellCardsPage, FfiNativeClientError> {
        if self.cache_writes_enabled.load(Ordering::Acquire) {
            let _ = self.flush_dirty_shell_cards_sync();
        }
        let limit = if query.limit == 0 {
            60
        } else {
            query.limit.min(MAX_SHELL_CARDS_PAGE)
        };
        let filter = FfiCardQueryFilter {
            machine_id: query.environment_id,
            project_id: query.project_key,
            parent_thread_id: query.parent_thread_id,
            needs_you: query.needs_you,
            running: query.running,
            search_query: query.search,
            archived: query.archived,
            root_only: query.root_only,
            priority_only: query.priority_only,
            launcher_key: query.launcher_key,
        };
        let conv_gen = self.conversation_cache.generation();
        self.conversation_cache
            .query_cards(
                conv_gen,
                CacheReadClass::Required,
                filter,
                query.cursor,
                limit,
            )
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "conversation_cache".into(),
                reason: e.to_string(),
            })
    }

    /// Materialized O(1) per-machine, per-launcher, and per-project counts from SQLite v3 `shell_store`.
    pub(crate) fn shell_summary_counts_internal(
        &self,
    ) -> Result<FfiShellSummary, FfiNativeClientError> {
        if self.cache_writes_enabled.load(Ordering::Acquire) {
            let _ = self.flush_dirty_shell_cards_sync();
        }
        let conv_gen = self.conversation_cache.generation();
        self.conversation_cache
            .shell_summary(conv_gen, CacheReadClass::Required)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "conversation_cache".into(),
                reason: e.to_string(),
            })
    }

    /// Backwards-compatible summary counts combining SQLite v3 thread summary with sibling bot counts.
    pub(crate) fn shell_cards_summary_internal(
        &self,
    ) -> Result<FfiShellCardCounts, FfiNativeClientError> {
        let v3 = self.shell_summary_counts_internal()?;
        let bot_counts =
            if self.shell_cache.open_connection_count() > 0 || self.shell_store_path.exists() {
                let shell_gen = self.shell_cache.generation();
                self.shell_cache
                    .cards_counts(
                        shell_gen,
                        CacheReadClass::Required,
                        FfiShellCardCountFilter {
                            environment_id: None,
                            kind: Some("bot".to_owned()),
                            owned_only: false,
                        },
                    )
                    .ok()
            } else {
                None
            };

        let thread_total = v3.total_cards.saturating_add(v3.archived_cards);
        let bot_total = bot_counts.as_ref().map_or(0, |b| b.total);
        let bot_unread = bot_counts.as_ref().map_or(0, |b| b.unread_total);
        let bot_owned = bot_counts.as_ref().map_or(0, |b| b.owned_total);

        let mut env_map: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for m in &v3.machines {
            let entry = env_map.entry(m.machine_id.clone()).or_insert((0, 0));
            entry.0 = entry
                .0
                .saturating_add(m.total_cards)
                .saturating_add(m.archived_cards);
            entry.1 = entry.1.saturating_add(m.needs_you_cards);
        }
        if let Some(ref bots) = bot_counts {
            for b in &bots.by_environment {
                let entry = env_map.entry(b.key.clone()).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(b.count);
                entry.1 = entry.1.saturating_add(b.unread_total);
            }
        }
        let by_environment = env_map
            .into_iter()
            .map(|(key, (count, unread_total))| FfiShellCardBucketCount {
                key,
                count,
                unread_total,
            })
            .collect();

        let mut by_kind = Vec::new();
        if thread_total > 0 {
            by_kind.push(FfiShellCardBucketCount {
                key: "thread".to_owned(),
                count: thread_total,
                unread_total: v3.total_needs_you,
            });
        }
        if bot_total > 0 {
            by_kind.push(FfiShellCardBucketCount {
                key: "bot".to_owned(),
                count: bot_total,
                unread_total: bot_unread,
            });
        }

        let mut by_status = Vec::new();
        if v3.total_running > 0 {
            by_status.push(FfiShellCardBucketCount {
                key: "running".to_owned(),
                count: v3.total_running,
                unread_total: 0,
            });
        }
        if v3.total_needs_you > 0 {
            by_status.push(FfiShellCardBucketCount {
                key: "needs_you".to_owned(),
                count: v3.total_needs_you,
                unread_total: v3.total_needs_you,
            });
        }
        if v3.archived_cards > 0 {
            by_status.push(FfiShellCardBucketCount {
                key: "archived".to_owned(),
                count: v3.archived_cards,
                unread_total: 0,
            });
        }
        // O(1) materialized lower-bound for `idle`: `total_running` and `total_needs_you` are
        // tracked independently in `shell_machine_counts` and may overlap when a card is both
        // `running` and `needs_you`. Callers needing exact predicates should use
        // `shell_summary_counts()` / `query_root_cards_page()`.
        let idle = v3
            .total_cards
            .saturating_sub(v3.total_running)
            .saturating_sub(v3.total_needs_you);
        if idle > 0 {
            by_status.push(FfiShellCardBucketCount {
                key: "idle".to_owned(),
                count: idle,
                unread_total: 0,
            });
        }

        Ok(FfiShellCardCounts {
            total: thread_total.saturating_add(bot_total),
            owned_total: thread_total.saturating_add(bot_owned),
            unread_total: v3.total_needs_you.saturating_add(bot_unread),
            by_environment,
            by_status,
            by_kind,
        })
    }
}
