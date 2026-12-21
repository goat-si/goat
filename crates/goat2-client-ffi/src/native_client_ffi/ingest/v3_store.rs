//! SQLite v3 `shell_store` persistence, cold-start v2->v3 migration, `CardIndexes` hydration,
//! ergonomic indexed queries, and O(1) materialized counts.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;

use goat2_client_cache::shell_cards::MAX_SHELL_CARD_LIMIT;
use goat2_client_cache::{
    MAX_SHELL_CARDS_PAGE, MAX_SHELL_CARDS_PER_WRITE, PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PINNED,
    PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD,
};

use crate::cache::{CacheReadClass, CacheWriteClass, ConversationCache};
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
use super::parser_cards::extract_card_lineage;
use super::shell_sync::{MAX_SYNC_ENVIRONMENT_CARDS, dedup_and_bound_index_records};

/// Conservative per-transaction byte ceiling for v3 shell card batches (safely below
/// `goat2_client_cache::MAX_PAYLOAD_BYTES_PER_WRITE = 8 MiB`).
const V3_CHUNK_MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
/// Durable KV sentinel in `conversations.sqlite` recording completed v2 -> v3 shell migration.
const V2_MIGRATION_SENTINEL_KEY: &str = "goat2:v3_shell_migrated_from_v2";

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
/// `is_root`), `priority_flags`, and raw JSON `payload`.
pub(super) fn v2_card_to_v3_record(card: &FfiShellCard) -> FfiShellCardRecord {
    let archived = card.status == "archived";
    let needs_you = !archived && matches!(card.status.as_str(), "needs_you" | "waiting");
    let running = !archived && card.status == "running";
    let mut priority_flags = 0u32;
    if needs_you {
        priority_flags |= PRIORITY_FLAG_NEEDS_YOU;
    }
    if running {
        priority_flags |= PRIORITY_FLAG_RUNNING;
    }
    if card.unread_count > 0 {
        priority_flags |= PRIORITY_FLAG_UNREAD;
    }
    if card.json_blob.contains("\"pinned\":true") || card.json_blob.contains("\"pinned\": true") {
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
    pub(super) fn sync_environment_cards_v3(
        &self,
        conv_gen: u64,
        environment_id: &str,
        kind_filter: &Option<String>,
        records: Vec<FfiShellCardRecord>,
    ) {
        if environment_id.is_empty() {
            return;
        }
        if let Some(kind) = kind_filter.as_deref()
            && kind.is_empty()
        {
            return;
        }
        for rec in &records {
            if rec.machine_id != environment_id || rec.thread_id.is_empty() {
                return;
            }
        }

        let records = dedup_and_bound_index_records(records);
        if records.is_empty() {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            let _ = self.conversation_cache.clear_shell_machine(
                conv_gen,
                CacheWriteClass::Optional,
                environment_id.to_owned(),
            );
            return;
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
            return;
        }

        let mut stale_keys: Vec<FfiCacheShellCardKey> = Vec::new();
        let mut cursor = None;
        let filter = FfiCardQueryFilter {
            machine_id: Some(environment_id.to_owned()),
            ..FfiCardQueryFilter::default()
        };
        loop {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            let Ok(page) = self.conversation_cache.query_cards(
                conv_gen,
                CacheReadClass::Speculative,
                filter.clone(),
                cursor.clone(),
                MAX_SHELL_CARDS_PAGE,
            ) else {
                return;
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
                return;
            }
            if self
                .conversation_cache
                .delete_shell_cards(conv_gen, CacheWriteClass::Optional, chunk.to_vec())
                .is_err()
            {
                break;
            }
        }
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
            let _ = self.hydrate_card_indexes_internal();
        }
    }

    fn migrate_v2_shell_cards_if_needed(&self) {
        let conv_gen = self.conversation_cache.generation();
        let Ok(summary) = self
            .conversation_cache
            .shell_summary(conv_gen, CacheReadClass::Required)
        else {
            return;
        };
        if summary.total_cards > 0 || summary.archived_cards > 0 {
            return;
        }
        let Ok(sentinel) = self.conversation_cache.get_kv(
            conv_gen,
            CacheReadClass::Required,
            V2_MIGRATION_SENTINEL_KEY.to_owned(),
            None,
        ) else {
            return;
        };
        if sentinel.is_some() {
            return;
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

        if migration_ok {
            let _ = self.conversation_cache.put_kv(
                conv_gen,
                CacheWriteClass::Essential,
                FfiCacheKvEntry {
                    key: V2_MIGRATION_SENTINEL_KEY.to_owned(),
                    value: b"1".to_vec(),
                    version: 1,
                    updated_at_ms: system_now_i64(),
                    expires_at_ms: None,
                },
            );
        }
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
