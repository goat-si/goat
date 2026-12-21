//! Shell-store persistence, chunked `> 2,000` environment card sync, live `CardIndexes`
//! projection, and always-async dirty shell-card flushing for [`MegazordInner`].

use std::collections::{HashMap, HashSet};
use std::sync::Weak;
use std::sync::atomic::Ordering;

use goat2_client_cache::MAX_SHELL_CARDS_PER_WRITE;
use goat2_client_cache::shell_cards::{MAX_SHELL_CARD_BATCH_OPS, MAX_SHELL_CARD_LIMIT};
use goat2_client_core::pipeline::types::{ParsedShellCard, ShellPersistAction};

use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{
    FfiKvDurability, FfiKvWrite, FfiShellCard, FfiShellCardDelta, FfiShellCardKey,
    FfiShellCardPageQuery,
};
use crate::shell_store_ffi::{FfiCacheShellCardKey, FfiCardQueryFilter, FfiShellCardRecord};

use super::super::pipeline::MegazordInner;
use super::super::types::FfiNativeClientError;
use super::v3_store::{
    is_synthetic_v3_card, merge_synthetic_v3_card_with_existing, prepare_sync_env_v3_records,
    prepare_upsert_v3_records, upsert_v3_cards_chunked, v2_card_to_v3_record,
};

/// Bounded safety ceiling for a single `SyncEnvironmentCards` snapshot (`>= 50_000` so real
/// 21-host fleets streaming `9,630+` cards never truncate while defending against runaway payloads).
pub(crate) const MAX_SYNC_ENVIRONMENT_CARDS: usize = 50_000;

const CARD_INDEX_PAGE_LIMIT: u32 = 256;

/// Drop guard ensuring `RuntimeState::dirty_flush_enqueued` can never stay latched `true` if a
/// queued flush closure is evicted (`pop_front`) or dropped on shutdown before running (`P2-4`).
struct DirtyFlushDropGuard {
    weak: Weak<MegazordInner>,
    max_epoch: u64,
    completed: bool,
}

impl Drop for DirtyFlushDropGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        if let Some(inner) = self.weak.upgrade()
            && let Ok(mut guard) = inner.lock_runtime()
            && guard.shell_flush_epoch == self.max_epoch
        {
            guard.dirty_flush_enqueued = false;
        }
    }
}

/// Drop guard marking affected environments persist-dirty if an enqueued `apply_shell_persist_actions`
/// job is evicted at queue capacity or cleared during background quiesce before executing (`P0-1`).
struct PersistActionDropGuard {
    weak: Weak<MegazordInner>,
    envs: Vec<String>,
    executed: bool,
}

impl Drop for PersistActionDropGuard {
    fn drop(&mut self) {
        if self.executed {
            return;
        }
        if let Some(inner) = self.weak.upgrade() {
            for env in &self.envs {
                inner.mark_env_card_persist_failed(env);
            }
        }
    }
}

fn collect_card_action_envs(fallback_env: &str, actions: &[ShellPersistAction]) -> Vec<String> {
    let mut envs: Vec<String> = Vec::new();
    let mut push_unique = |env: &str| {
        if !env.is_empty() && !envs.iter().any(|e| e == env) {
            envs.push(env.to_owned());
        }
    };
    for action in actions {
        match action {
            ShellPersistAction::SyncEnvironmentCards {
                environment_id,
                kind_filter,
                ..
            } if kind_filter.as_deref() != Some("bot") => push_unique(environment_id),
            ShellPersistAction::UpsertCards { cards } => {
                for card in cards {
                    if card.kind == "thread" {
                        push_unique(card.environment_id.as_deref().unwrap_or(fallback_env));
                    }
                }
            }
            ShellPersistAction::DeleteCard {
                environment_id,
                thread_id,
            } if !thread_id.starts_with("bot:") => push_unique(environment_id),
            _ => {}
        }
    }
    envs
}

pub(super) fn shell_actions_cover_card(
    actions: &[ShellPersistAction],
    fallback_env: &str,
    env_id: &str,
    thread_id: &str,
) -> bool {
    actions.iter().any(|action| match action {
        ShellPersistAction::UpsertCards { cards } => cards.iter().any(|c| {
            c.environment_id.as_deref().unwrap_or(fallback_env) == env_id
                && c.thread_id == thread_id
        }),
        ShellPersistAction::SyncEnvironmentCards {
            environment_id,
            cards,
            ..
        } => environment_id == env_id && cards.iter().any(|c| c.thread_id == thread_id),
        ShellPersistAction::DeleteCard {
            environment_id,
            thread_id: del_thr,
        } => environment_id == env_id && del_thr == thread_id,
        ShellPersistAction::PutKv { .. } => false,
    })
}

fn parsed_card_to_ffi(
    card: &ParsedShellCard,
    fallback_env: &str,
    fallback_ts_ms: i64,
) -> FfiShellCard {
    FfiShellCard {
        environment_id: card
            .environment_id
            .clone()
            .unwrap_or_else(|| fallback_env.to_owned()),
        thread_id: card.thread_id.clone(),
        kind: card.kind.clone(),
        title: card.title.clone(),
        subtitle: card.subtitle.clone(),
        project_id: card.project_id.clone(),
        status: card.status.clone(),
        owned: card.owned,
        unread_count: card.unread_count,
        sort_ts_ms: card.sort_ts_ms.unwrap_or(fallback_ts_ms),
        json_blob: card.json_blob.clone(),
    }
}

/// Deduplicate cards by `thread_id` keeping the winner with highest `(sort_ts_ms, arrival_index)`
/// so duplicate IDs never waste slots of `MAX_SYNC_ENVIRONMENT_CARDS` or let an older duplicate
/// overwrite a newer card during forward chunked upsert (`P1-3`).
fn dedup_and_bound_ffi_cards(cards: Vec<FfiShellCard>) -> Vec<FfiShellCard> {
    let mut best_by_id: HashMap<String, (usize, FfiShellCard)> =
        HashMap::with_capacity(cards.len());
    for (idx, card) in cards.into_iter().enumerate() {
        match best_by_id.get_mut(&card.thread_id) {
            Some((prev_idx, prev_card)) => {
                if card.sort_ts_ms >= prev_card.sort_ts_ms {
                    *prev_idx = idx;
                    *prev_card = card;
                }
            }
            None => {
                best_by_id.insert(card.thread_id.clone(), (idx, card));
            }
        }
    }
    let mut out: Vec<FfiShellCard> = best_by_id.into_values().map(|(_, c)| c).collect();
    if out.len() > MAX_SYNC_ENVIRONMENT_CARDS {
        out.sort_by(|a, b| {
            b.sort_ts_ms
                .cmp(&a.sort_ts_ms)
                .then_with(|| b.thread_id.cmp(&a.thread_id))
        });
        out.truncate(MAX_SYNC_ENVIRONMENT_CARDS);
    }
    out
}

impl MegazordInner {
    fn purge_superseded_dirty_cards(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
    ) -> Result<(), FfiNativeClientError> {
        let queue = self.shell_cache.shell_write_queue();
        let mut guard = self.lock_runtime()?;
        // Advance `shell_flush_epoch` and reset `dirty_flush_enqueued` so:
        // 1. Any earlier queued dirty-card flush job ONLY drains entries from `<= old_epoch` and
        //    can NEVER prematurely grab a card inserted AFTER this authoritative shell action.
        // 2. Any failed in-flight `cards_upsert` from an older epoch drops superseded entries
        //    instead of resurrecting deleted/reset cards (`P1-1`).
        // 3. Any dirty card inserted AFTER this action enqueues a fresh flush job strictly AFTER
        //    this action in FIFO `shell_write_queue`.
        guard.shell_flush_epoch = guard.shell_flush_epoch.saturating_add(1);
        guard.dirty_flush_enqueued = false;
        for action in actions {
            match action {
                ShellPersistAction::SyncEnvironmentCards {
                    environment_id,
                    kind_filter,
                    ..
                } => {
                    queue.clear_synthetic_only_for_env(environment_id);
                    guard.dirty_shell_cards.retain(|(env, _), (_, _, card)| {
                        !(env == environment_id
                            && kind_filter.as_deref().is_none_or(|k| card.kind == k))
                    });
                    if kind_filter.as_deref() != Some("bot") {
                        guard
                            .known_shell_cards
                            .retain(|(env, _), _| env != environment_id);
                    }
                }
                ShellPersistAction::UpsertCards { cards } => {
                    for card in cards {
                        let env = card
                            .environment_id
                            .as_deref()
                            .unwrap_or(fallback_env)
                            .to_owned();
                        queue.clear_synthetic_only(&env, &card.thread_id);
                        guard
                            .dirty_shell_cards
                            .remove(&(env, card.thread_id.clone()));
                    }
                }
                ShellPersistAction::DeleteCard {
                    environment_id,
                    thread_id,
                } => {
                    queue.clear_synthetic_only(environment_id, thread_id);
                    let key = (environment_id.clone(), thread_id.clone());
                    guard.dirty_shell_cards.remove(&key);
                    guard.known_shell_cards.remove(&key);
                }
                ShellPersistAction::PutKv { .. } => {}
            }
        }
        Ok(())
    }

    fn sync_card_indexes_for_actions(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
        now_ms: u64,
    ) {
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        for action in actions {
            match action {
                ShellPersistAction::SyncEnvironmentCards {
                    environment_id,
                    kind_filter,
                    cards,
                } => {
                    if kind_filter.as_deref() == Some("bot") {
                        continue;
                    }
                    let Some(records) =
                        prepare_sync_env_v3_records(environment_id, kind_filter, cards, now_i64)
                    else {
                        continue;
                    };
                    let keep_ids: HashSet<&str> =
                        records.iter().map(|r| r.thread_id.as_str()).collect();
                    let mut stale_keys = Vec::new();
                    let mut cursor = None;
                    let filter = FfiCardQueryFilter {
                        machine_id: Some(environment_id.clone()),
                        ..FfiCardQueryFilter::default()
                    };
                    while let Ok(page) = self.card_indexes.query_cards(
                        filter.clone(),
                        cursor.clone(),
                        CARD_INDEX_PAGE_LIMIT,
                    ) {
                        for card in page.cards {
                            if !keep_ids.contains(card.thread_id.as_str()) {
                                stale_keys.push(FfiCacheShellCardKey {
                                    machine_id: card.machine_id,
                                    thread_id: card.thread_id,
                                });
                            }
                        }
                        let Some(next) = page.next_cursor else {
                            break;
                        };
                        if cursor.as_ref() == Some(&next) {
                            break;
                        }
                        cursor = Some(next);
                    }
                    if !stale_keys.is_empty() {
                        let _ = self.card_indexes.remove_shell_cards(stale_keys);
                    }
                    if !records.is_empty() {
                        let _ = self.card_indexes.upsert_shell_cards(records);
                    }
                }
                ShellPersistAction::UpsertCards { cards } => {
                    let records = prepare_upsert_v3_records(fallback_env, cards, now_i64);
                    if !records.is_empty() {
                        let _ = self.card_indexes.upsert_shell_cards(records);
                    }
                }
                ShellPersistAction::DeleteCard {
                    environment_id,
                    thread_id,
                } => {
                    if !environment_id.is_empty()
                        && !thread_id.is_empty()
                        && !thread_id.starts_with("bot:")
                    {
                        let _ = self
                            .card_indexes
                            .remove_shell_cards(vec![FfiCacheShellCardKey {
                                machine_id: environment_id.clone(),
                                thread_id: thread_id.clone(),
                            }]);
                    }
                }
                ShellPersistAction::PutKv { .. } => {}
            }
        }
    }

    pub(super) fn apply_shell_persist_actions(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        // Keep in-memory `CardIndexes` live synchronously on frame arrival (pure memory, 0 FDs).
        self.sync_card_indexes_for_actions(fallback_env, actions, now_ms);

        let affected_envs = collect_card_action_envs(fallback_env, actions);
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            for env in &affected_envs {
                self.mark_env_card_persist_failed(env);
            }
            return Ok(());
        }
        // Purge superseded buffered dirty cards synchronously at frame-arrival order BEFORE
        // enqueueing onto `shell_write_queue`, so earlier dirty cards can never resurrect after
        // `cards_reset`/`card_removed` while newer cards arriving AFTER this frame stay intact.
        self.purge_superseded_dirty_cards(fallback_env, actions)?;

        let queue = self.shell_cache.shell_write_queue();
        // R-1 / P1-3: ALWAYS offload blocking shell-store SQLite transactions onto the ordered
        // FIFO `goat-shell-writer` worker, even when `ingest_raw_frame` is called from non-Tokio
        // native threads (iOS GCD `bulkQueue` / Android JVM `callbackPool`). `flush_dirty_shell_cards_sync`
        // and `quiesce_and_close` serialize/drain this queue so FIFO ordering and durability hold.
        let mut drop_guard = PersistActionDropGuard {
            weak: Weak::clone(&self.self_weak),
            envs: affected_envs,
            executed: false,
        };
        let env_owned = fallback_env.to_owned();
        let actions_owned = actions.to_vec();
        queue.enqueue(move || {
            drop_guard.executed = true;
            if let Some(inner) = drop_guard.weak.upgrade() {
                let _ =
                    inner.apply_shell_persist_actions_locked(&env_owned, &actions_owned, now_ms);
            }
        });
        Ok(())
    }

    pub(super) fn sync_environment_cards_chunked(
        &self,
        shell_gen: u64,
        environment_id: &str,
        kind_filter: &Option<String>,
        ffi_cards: Vec<FfiShellCard>,
    ) {
        // Match `sync_environment_atomic` validation strictly for BOTH <=2,000 and >2,000 paths (`P1-3`).
        if environment_id.is_empty() {
            return;
        }
        if let Some(kind) = kind_filter.as_deref()
            && kind.is_empty()
        {
            return;
        }
        for card in &ffi_cards {
            if card.environment_id != environment_id || card.thread_id.is_empty() {
                return;
            }
            if let Some(kind) = kind_filter.as_deref()
                && card.kind != kind
            {
                return;
            }
        }

        let ffi_cards = dedup_and_bound_ffi_cards(ffi_cards);

        if ffi_cards.len() <= MAX_SHELL_CARD_BATCH_OPS {
            let _ = self.shell_cache.cards_sync_environment(
                shell_gen,
                CacheWriteClass::Optional,
                environment_id.to_owned(),
                kind_filter.clone(),
                ffi_cards,
            );
            return;
        }

        let keep_ids: HashSet<String> = ffi_cards.iter().map(|c| c.thread_id.clone()).collect();

        // 1. Upsert incoming cards in `MAX_SHELL_CARD_BATCH_OPS` (2,000) chunks; abort before
        //    pruning if quiesce/lifecycle disables writes or any chunk fails.
        for chunk in ffi_cards.chunks(MAX_SHELL_CARD_BATCH_OPS) {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            if self
                .shell_cache
                .cards_upsert(shell_gen, CacheWriteClass::Optional, chunk.to_vec())
                .is_err()
            {
                return;
            }
        }

        // 2. Keyset-scan persisted rows for `(environment_id, kind_filter)` to collect stale IDs.
        let mut stale_deletes: Vec<FfiShellCardKey> = Vec::new();
        let mut cursor = None;
        loop {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            let Ok(page) = self.shell_cache.cards_query_page(
                shell_gen,
                CacheReadClass::Speculative,
                FfiShellCardPageQuery {
                    environment_id: Some(environment_id.to_owned()),
                    kind: kind_filter.clone(),
                    status: None,
                    owned_only: false,
                    cursor: cursor.clone(),
                    limit: Some(MAX_SHELL_CARD_LIMIT),
                },
            ) else {
                return;
            };
            for item in page.items {
                if !keep_ids.contains(&item.thread_id) {
                    stale_deletes.push(FfiShellCardKey {
                        environment_id: item.environment_id,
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

        // 3. Prune stale cards in `MAX_SHELL_CARD_BATCH_OPS` (2,000) batched delta deletes.
        for chunk in stale_deletes.chunks(MAX_SHELL_CARD_BATCH_OPS) {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            if self
                .shell_cache
                .cards_apply_delta(
                    shell_gen,
                    CacheWriteClass::Optional,
                    FfiShellCardDelta {
                        upserts: Vec::new(),
                        deletes: chunk.to_vec(),
                        prune_environment_id: None,
                        prune_before_ts_ms: None,
                    },
                )
                .is_err()
            {
                break;
            }
        }
    }

    fn apply_shell_persist_actions_locked(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            for env in collect_card_action_envs(fallback_env, actions) {
                self.mark_env_card_persist_failed(&env);
            }
            return Ok(());
        }
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let conv_gen = self.conversation_cache.generation();
        let shell_gen = self.shell_cache.generation();

        for (idx, action) in actions.iter().enumerate() {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                for env in collect_card_action_envs(fallback_env, &actions[idx..]) {
                    self.mark_env_card_persist_failed(&env);
                }
                break;
            }
            match action {
                ShellPersistAction::SyncEnvironmentCards {
                    environment_id,
                    kind_filter,
                    cards,
                } => {
                    if kind_filter.as_deref() == Some("bot") {
                        let ffi_cards: Vec<FfiShellCard> = cards
                            .iter()
                            .map(|c| parsed_card_to_ffi(c, environment_id, now_i64))
                            .collect();
                        self.sync_environment_cards_chunked(
                            shell_gen,
                            environment_id,
                            kind_filter,
                            ffi_cards,
                        );
                    } else if let Some(v3_records) =
                        prepare_sync_env_v3_records(environment_id, kind_filter, cards, now_i64)
                    {
                        let synced = self.sync_environment_cards_v3(
                            conv_gen,
                            environment_id,
                            kind_filter,
                            v3_records,
                        );
                        // If a live streaming dirty card was previously mirrored into `shell_cache`
                        // in this process, purge stale mirrored rows on `cards_reset` without ever
                        // lazily opening `shell-store.sqlite` for pure v3 workloads.
                        if synced
                            && cards.is_empty()
                            && self.shell_cache.open_connection_count() > 0
                        {
                            let _ = self.shell_cache.cards_sync_environment(
                                shell_gen,
                                CacheWriteClass::Optional,
                                environment_id.clone(),
                                Some("thread".to_owned()),
                                Vec::new(),
                            );
                        }
                    }
                }
                ShellPersistAction::UpsertCards { cards } => {
                    let v3_threads = prepare_upsert_v3_records(fallback_env, cards, now_i64);
                    let bot_cards: Vec<FfiShellCard> = cards
                        .iter()
                        .filter(|c| c.kind != "thread")
                        .map(|c| parsed_card_to_ffi(c, fallback_env, now_i64))
                        .collect();
                    if !v3_threads.is_empty()
                        && upsert_v3_cards_chunked(
                            &self.conversation_cache,
                            conv_gen,
                            CacheWriteClass::Optional,
                            &v3_threads,
                            || self.cache_writes_enabled.load(Ordering::Acquire),
                        )
                        .is_err()
                    {
                        for rec in &v3_threads {
                            self.mark_env_card_persist_failed(&rec.machine_id);
                        }
                    }
                    for chunk in bot_cards.chunks(MAX_SHELL_CARD_BATCH_OPS) {
                        if !self.cache_writes_enabled.load(Ordering::Acquire) {
                            break;
                        }
                        let _ = self.shell_cache.cards_upsert(
                            shell_gen,
                            CacheWriteClass::Optional,
                            chunk.to_vec(),
                        );
                    }
                }
                ShellPersistAction::DeleteCard {
                    environment_id,
                    thread_id,
                } => {
                    if thread_id.starts_with("bot:") {
                        let _ = self.shell_cache.cards_delete(
                            shell_gen,
                            CacheWriteClass::Optional,
                            environment_id.clone(),
                            thread_id.clone(),
                        );
                    } else if !environment_id.is_empty() && !thread_id.is_empty() {
                        if self
                            .conversation_cache
                            .delete_shell_cards(
                                conv_gen,
                                CacheWriteClass::Optional,
                                vec![FfiCacheShellCardKey {
                                    machine_id: environment_id.clone(),
                                    thread_id: thread_id.clone(),
                                }],
                            )
                            .is_err()
                        {
                            self.mark_env_card_persist_failed(environment_id);
                        }
                        if self.shell_cache.open_connection_count() > 0 {
                            let _ = self.shell_cache.cards_delete(
                                shell_gen,
                                CacheWriteClass::Optional,
                                environment_id.clone(),
                                thread_id.clone(),
                            );
                        }
                    }
                }
                ShellPersistAction::PutKv {
                    namespace,
                    key,
                    value,
                    updated_at_ms,
                } => {
                    let _ = self.shell_cache.kv_set(
                        shell_gen,
                        CacheWriteClass::Optional,
                        FfiKvWrite {
                            namespace: namespace.clone(),
                            key: key.clone(),
                            value: value.clone(),
                            durability: FfiKvDurability::Volatile,
                            expires_at_ms: None,
                            updated_at_ms: *updated_at_ms,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    pub(crate) fn flush_dirty_shell_cards_internal(&self) -> Result<u64, FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(0);
        }
        // R-17B: ALWAYS offload dirty shell-card flushes asynchronously onto `shell_write_queue`
        // (both on-Tokio and off-Tokio Swift GCD / Kotlin IO threads), coalescing redundant flush
        // jobs via `dirty_flush_enqueued` and fencing each job by `shell_flush_epoch` so earlier
        // flushes can never grab cards inserted after a later `cards_reset`/`card_removed`.
        let enqueue_epoch = {
            let mut guard = self.lock_runtime()?;
            if guard.dirty_shell_cards.is_empty() || guard.dirty_flush_enqueued {
                None
            } else {
                guard.dirty_flush_enqueued = true;
                Some(guard.shell_flush_epoch)
            }
        };
        if let Some(max_epoch) = enqueue_epoch {
            let mut drop_guard = DirtyFlushDropGuard {
                weak: Weak::clone(&self.self_weak),
                max_epoch,
                completed: false,
            };
            self.shell_cache.shell_write_queue().enqueue(move || {
                drop_guard.completed = true;
                if let Some(inner) = drop_guard.weak.upgrade() {
                    let _ = inner.flush_dirty_shell_cards_for_epoch_locked(Some(max_epoch));
                }
            });
        }
        Ok(0)
    }

    pub(crate) fn flush_dirty_shell_cards_sync(&self) -> Result<u64, FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(0);
        }
        let queue = self.shell_cache.shell_write_queue();
        queue.run_serialized_sync(|| self.flush_dirty_shell_cards_for_epoch_locked(None))
    }

    pub(super) fn flush_dirty_shell_cards_for_epoch_locked(
        &self,
        max_epoch: Option<u64>,
    ) -> Result<u64, FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            if let Ok(mut guard) = self.lock_runtime()
                && max_epoch.is_none_or(|cap| guard.shell_flush_epoch == cap)
            {
                guard.dirty_flush_enqueued = false;
            }
            return Ok(0);
        }
        let batch: Vec<(u64, FfiShellCard)> = {
            let mut guard = self.lock_runtime()?;
            if max_epoch.is_none_or(|cap| guard.shell_flush_epoch == cap) {
                guard.dirty_flush_enqueued = false;
            }
            if guard.dirty_shell_cards.is_empty() {
                return Ok(0);
            }
            match max_epoch {
                None => std::mem::take(&mut guard.dirty_shell_cards)
                    .into_values()
                    .map(|(_, epoch, card)| (epoch, card))
                    .collect(),
                Some(cap) => {
                    let keys: Vec<(String, String)> = guard
                        .dirty_shell_cards
                        .iter()
                        .filter(|(_, (_, epoch, _))| *epoch <= cap)
                        .map(|(k, _)| k.clone())
                        .collect();
                    let mut out = Vec::with_capacity(keys.len());
                    for key in keys {
                        if let Some((_, epoch, card)) = guard.dirty_shell_cards.remove(&key) {
                            out.push((epoch, card));
                        }
                    }
                    out
                }
            }
        };
        if batch.is_empty() {
            return Ok(0);
        }
        let count = batch.len() as u64;
        let conv_gen = self.conversation_cache.generation();

        // P1-1: Merge synthetic streaming cards against any existing authoritative SQLite v3
        // `shell_cards` row so `project_id`, `parent_thread_id`, `launcher_key`, `is_root`,
        // `payload`, and `archived` are never overwritten. Batch PK lookups in O(K log N) and
        // skip cards already known to be synthetic-only.
        let queue = self.shell_cache.shell_write_queue();
        let lookup_keys: Vec<FfiCacheShellCardKey> = batch
            .iter()
            .filter(|(_, card)| !queue.is_synthetic_only(&card.environment_id, &card.thread_id))
            .map(|(_, card)| FfiCacheShellCardKey {
                machine_id: card.environment_id.clone(),
                thread_id: card.thread_id.clone(),
            })
            .collect();

        let mut existing_by_key: HashMap<(String, String), FfiShellCardRecord> =
            HashMap::with_capacity(lookup_keys.len());
        let mut lookup_ok = true;
        for key_chunk in lookup_keys.chunks(MAX_SHELL_CARDS_PER_WRITE) {
            match self.conversation_cache.get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                key_chunk.to_vec(),
            ) {
                Ok(found) => {
                    for rec in found {
                        existing_by_key
                            .insert((rec.machine_id.clone(), rec.thread_id.clone()), rec);
                    }
                }
                Err(_) => {
                    // P1-2: Never fall back to overwriting authoritative v3 rows or poisoning
                    // `synthetic_only` when a transient SQLite read error (`Busy`/`Interrupted`) occurs.
                    lookup_ok = false;
                    break;
                }
            }
        }
        if !lookup_ok {
            let mut guard = self.lock_runtime()?;
            let current_epoch = guard.shell_flush_epoch;
            for (epoch, card) in batch {
                if epoch < current_epoch {
                    continue;
                }
                let key = (card.environment_id.clone(), card.thread_id.clone());
                guard.requeue_dirty_shell_card_if_absent(key, epoch, card);
            }
            return Ok(0);
        }

        let mut merged_batch = Vec::with_capacity(batch.len());
        let mut newly_synthetic: Vec<(String, String)> = Vec::new();
        for (_, card) in &batch {
            let live = v2_card_to_v3_record(card);
            let merged = if queue.is_synthetic_only(&card.environment_id, &card.thread_id) {
                live
            } else if let Some(existing) =
                existing_by_key.remove(&(card.environment_id.clone(), card.thread_id.clone()))
            {
                if is_synthetic_v3_card(&existing) {
                    newly_synthetic.push((card.environment_id.clone(), card.thread_id.clone()));
                }
                merge_synthetic_v3_card_with_existing(existing, live)
            } else {
                newly_synthetic.push((card.environment_id.clone(), card.thread_id.clone()));
                live
            };
            merged_batch.push(merged);
        }

        if upsert_v3_cards_chunked(
            &self.conversation_cache,
            conv_gen,
            CacheWriteClass::Optional,
            &merged_batch,
            || self.cache_writes_enabled.load(Ordering::Acquire),
        )
        .is_err()
        {
            let mut guard = self.lock_runtime()?;
            let current_epoch = guard.shell_flush_epoch;
            for (epoch, card) in batch {
                // R1 P1-1: Never re-queue a card from an older `shell_flush_epoch` after a
                // concurrent `card_removed` / `cards_reset` / authoritative upsert superseded it.
                if epoch < current_epoch {
                    continue;
                }
                let key = (card.environment_id.clone(), card.thread_id.clone());
                guard.requeue_dirty_shell_card_if_absent(key, epoch, card);
            }
            return Ok(0);
        }
        let _ = self.card_indexes.upsert_shell_cards(merged_batch);
        // Seal v2 migration sentinel before creating/writing the v2 mirror file so a later
        // `cards_reset` + cold start can never treat the mirror file as unmigrated legacy v2 data.
        self.ensure_v2_migration_sealed(conv_gen);
        // Mirror live streaming dirty cards into sibling `shell_cache` in bounded chunks for
        // backwards compatibility with legacy v2 callers & dual-SQLite lifecycle invariants
        // (bulk `cards` snapshots write exclusively to SQLite v3 `conversation_cache`).
        let shell_gen = self.shell_cache.generation();
        let v2_mirror: Vec<FfiShellCard> = batch.into_iter().map(|(_, card)| card).collect();
        for chunk in v2_mirror.chunks(MAX_SHELL_CARD_BATCH_OPS) {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                break;
            }
            let _ =
                self.shell_cache
                    .cards_upsert(shell_gen, CacheWriteClass::Optional, chunk.to_vec());
        }
        for (env, thr) in newly_synthetic {
            queue.mark_synthetic_only(env, thr);
        }
        Ok(count)
    }
}
