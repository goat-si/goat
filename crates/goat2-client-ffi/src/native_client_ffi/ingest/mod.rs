//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use std::sync::Weak;
use std::sync::atomic::Ordering;

use goat2_client_cache::shell_cards::MAX_SHELL_CARD_BATCH_OPS;
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::pipeline::parse_pipeline_frame;
use goat2_client_core::pipeline::types::{ParsedShellCard, ShellPersistAction};

use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{FfiKvDurability, FfiKvWrite, FfiShellCard};
use crate::error::redact_error_message;
use crate::rpc_ffi::FfiRpcErrorPayload;
use crate::thread_session_ffi::{
    FfiActivityBucket, FfiActivityFilter, FfiActivityTab, FfiNeedsYouReason,
};

use super::convert::{meta_to_activity_input, meta_to_shell_card, meta_to_thread_summary};
use super::pipeline::MegazordInner;
use super::types::{FfiNativeChangeBatch, FfiNativeClientError, FfiNativeIngestOutcome};

mod streams;
#[cfg(test)]
mod tests;

struct VisibleChunk<'a> {
    environment_id: &'a str,
    thread_id: &'a str,
    item_id: &'a str,
    offset_utf16: u64,
    text: String,
    stream_kind: Option<&'a str>,
    stream_epoch: u64,
    is_final: bool,
    replace: bool,
    machine_node_id: Option<&'a str>,
}

fn is_assistant_markdown_stream(stream_kind: Option<&str>) -> bool {
    stream_kind.is_none_or(|kind| matches!(kind, "assistant_text" | "assistant" | "plan_text"))
}

fn shell_actions_cover_card(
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

fn is_synthetic_meta_card(card: &FfiShellCard) -> bool {
    card.project_id == "default" && card.json_blob.contains("\"totalUtf16Len\"")
}

/// Merge a live synthetic streaming card (`meta_to_shell_card`) onto an existing authoritative
/// `shell_cards` row without clobbering `project_id`, `kind`, `owned`, `unread_count`,
/// `json_blob`, or `"archived"` status (`P1-1`).
fn merge_synthetic_card_with_existing(
    mut existing: FfiShellCard,
    live: FfiShellCard,
) -> FfiShellCard {
    if is_synthetic_meta_card(&existing) {
        return live;
    }
    if !live.title.is_empty() && (existing.title.is_empty() || live.title != live.thread_id) {
        existing.title = live.title;
    }
    if !live.subtitle.is_empty() {
        existing.subtitle = live.subtitle;
    }
    if existing.status != "archived" {
        if live.status == "needs_you" || live.status == "running" {
            existing.status = live.status;
        } else if existing.status == "running" {
            existing.status = "idle".to_owned();
        }
    }
    existing.sort_ts_ms = existing.sort_ts_ms.max(live.sort_ts_ms);
    existing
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

/// Extract structured host `CommandError` `(code, message)` from raw RPC rejection JSON, falling
/// back to the decoded `FfiRpcErrorPayload` so Android & iOS never lose host rejection details (`P1-22`).
fn extract_rpc_error_details(
    raw_json: &str,
    err: Option<&FfiRpcErrorPayload>,
) -> (Option<String>, Option<String>) {
    let Some(err) = err else {
        return (None, None);
    };

    let parsed = serde_json::from_str::<serde_json::Value>(raw_json).ok();
    let root_obj = parsed.as_ref().and_then(serde_json::Value::as_object);
    let err_obj = root_obj
        .and_then(|o| o.get("error"))
        .and_then(serde_json::Value::as_object);
    let is_error_frame = root_obj
        .and_then(|o| o.get("type"))
        .and_then(serde_json::Value::as_str)
        == Some("error");

    let non_empty = |v: Option<&serde_json::Value>| -> Option<String> {
        v.and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };

    let data_code = err
        .data_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| {
            let obj = v.as_object()?;
            non_empty(obj.get("code")).or_else(|| non_empty(obj.get("hostCode")))
        });

    let error_code = err_obj
        .and_then(|o| non_empty(o.get("code")))
        .or_else(|| {
            if is_error_frame {
                root_obj.and_then(|o| non_empty(o.get("code")))
            } else {
                None
            }
        })
        .or(data_code)
        .or_else(|| Some(err.code.to_string()));

    let raw_message = err_obj
        .and_then(|o| non_empty(o.get("message")))
        .or_else(|| {
            if is_error_frame {
                root_obj.and_then(|o| non_empty(o.get("message")))
            } else {
                None
            }
        })
        .or_else(|| {
            let trimmed = err.detail_message.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });

    let error_message = raw_message.map(|msg| redact_error_message(&msg));
    (error_code, error_message)
}

impl MegazordInner {
    /// Core zero-ping-pong Rust ingress pipeline:
    /// `Pen/WS -> Supervisor -> HostRpc -> ClientCoreEngine -> NativeClientRuntime
    ///  -> Coalescer -> Workspace/Inbox/Outbox -> SQLite Caches -> Active Markdown -> Coalesced Wake`.
    pub(crate) fn ingest_raw_frame_internal(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: String,
        now_ms: u64,
    ) -> Result<FfiNativeIngestOutcome, FfiNativeClientError> {
        self.metrics.inc_rust_internal_event();

        // Step 2: Supervisor activity heartbeat (no lock nested).
        let _ = self.supervisor.on_socket_activity(
            environment_id.to_owned(),
            socket_id.to_owned(),
            now_ms,
        );

        // Step 3: Epoch-fenced Host RPC decode & routing.
        if let Some(early) =
            self.handle_rpc_ingress(environment_id, socket_id, attachment_epoch, &raw_json)?
        {
            return Ok(early);
        }

        // Step 4: Feed legacy/routed stream engine (resync detection & backward compat).
        if let Ok(decision) = self.engine.classify_and_ingest_raw(raw_json.clone())
            && let Some(resync) = decision.resync_needed
        {
            let mut guard = self.lock_runtime()?;
            guard
                .runtime
                .push_resync_requested(resync.sub_id, resync.thread_id, resync.item_id);
        }

        // Step 5: Parse & classify visibility inside pure NativeClientRuntime, capturing the
        // current stream epoch under the same lock so any subsequent lifecycle/surface/socket fence
        // rejects this chunk atomically without nested locks.
        let parsed = parse_pipeline_frame(&raw_json);
        let (decision, visible_stream_epoch) = {
            let mut guard = self.lock_runtime()?;
            let decision = guard
                .runtime
                .process_parsed_frame(environment_id, parsed, now_ms);
            let epoch = decision.visible_delta.as_ref().map(|vd| {
                guard.current_stream_epoch(&(vd.environment_id.clone(), vd.thread_id.clone()))
            });
            (decision, epoch)
        };

        if decision.suppressed_offscreen {
            self.metrics.inc_offscreen_suppressed();
        }

        // Step 6a: Outbox delivery ack inside Rust.
        if let Some(ref req_id) = decision.outbox_ack_client_request_id {
            let _ = self.composer_outbox.ack_delivered(req_id.clone(), now_ms);
        }

        // Step 6a.5: Persist decoded shell snapshot & card sync frames atomically into
        // `shell-store.sqlite` (`shell_cards` + `kv_entries`), strictly scoped per environment.
        if !decision.shell_persist_actions.is_empty() {
            self.apply_shell_persist_actions(
                environment_id,
                &decision.shell_persist_actions,
                now_ms,
            )?;
        }

        // Step 6b: Synchronize Workspace thread summary (preserving existing user metadata) +
        // Priority Inbox (preserving pin/archive/settle/snooze/read state) + dirty shell card.
        // R-P0-1: On offscreen `TextAppend`, only run when state changed, `is_final`, or >= 500ms.
        // P1-1: Never overwrite an authoritative `ThreadCard` persisted in Step 6a.5 of the same
        // frame with a synthetic `meta_to_shell_card` stub.
        if let Some(ref meta) = decision.thread_meta {
            let authoritative_card_persisted = shell_actions_cover_card(
                &decision.shell_persist_actions,
                environment_id,
                &meta.environment_id,
                &meta.thread_id,
            );
            if decision.sync_thread_metadata {
                let _ = self.workspace.upsert_thread_preserving_metadata(
                    meta_to_thread_summary(meta),
                    meta.title_explicit,
                );
                let activity_input = self.merge_preserved_activity_input(
                    meta,
                    decision.has_actionable_proposed_plan,
                    now_ms,
                );
                let _ = self
                    .thread_session
                    .upsert_activity_item(activity_input, now_ms);

                if !authoritative_card_persisted {
                    let card = meta_to_shell_card(meta);
                    let flush_card_now = {
                        let mut guard = self.lock_runtime()?;
                        let key = (meta.environment_id.clone(), meta.thread_id.clone());
                        let prev = guard.insert_known_shell_card(
                            key.clone(),
                            meta.is_running,
                            meta.needs_you,
                        );
                        let state_changed = prev != Some((meta.is_running, meta.needs_you));
                        guard.insert_dirty_shell_card(key, card);
                        state_changed || meta.is_final
                    };
                    if flush_card_now {
                        let _ = self.flush_dirty_shell_cards_internal();
                    }
                }

                if let Ok(summary) = self.thread_session.activity_summary(false, now_ms) {
                    let mut guard = self.lock_runtime()?;
                    guard.runtime.push_inbox_summary(
                        summary.needs_you_count,
                        summary.running_count,
                        summary.unread_done_count,
                        summary.total_unread_count,
                    );
                }
            } else if !authoritative_card_persisted {
                // Keep dirty shell card preview fresh in memory without triggering Workspace/Inbox churn.
                let card = meta_to_shell_card(meta);
                let mut guard = self.lock_runtime()?;
                let key = (meta.environment_id.clone(), meta.thread_id.clone());
                guard.insert_dirty_shell_card(key, card);
            }
        }

        // Step 6c & 7: Single unified flow for active visible thread:
        // Engine -> OPT-7 ThreadSessionCoalescer -> VisibleThreadDelta + StreamingMarkdownSession.
        if let Some(ref vd) = decision.visible_delta {
            self.route_visible_delta(vd, visible_stream_epoch.unwrap_or(0), now_ms)?;
        }

        // Step 6d: Apply deterministic stream lifecycle actions (`run.started`, `item.completed`,
        // `run.finished`, `thread_reset`, `thread_caught_up`, `thread_status(isRunning=false)`)
        // keyed strictly by `(environment_id, thread_id)`.
        for action in &decision.stream_actions {
            self.apply_stream_lifecycle_action(action)?;
        }

        // Step 8: Persist active visible thread checkpoint into conversations.sqlite when Active.
        // Offload blocking SQLite writes off Tokio worker threads (Pen's 2-thread runtime) while
        // serializing sync/async baseline writes by scope & generation so stale writes never win.
        if decision.is_visible_thread
            && self.cache_writes_enabled.load(Ordering::Acquire)
            && let Some(ref persist) = decision.persist_delta_text
        {
            let conv_gen = self.conversation_cache.generation();
            if tokio::runtime::Handle::try_current().is_ok() {
                self.db_worker.enqueue_conversation_baseline(
                    &self.self_weak,
                    persist.scope_key.clone(),
                    conv_gen,
                    persist.seq,
                    persist.payload_json.as_bytes().to_vec(),
                );
            } else {
                self.db_worker.write_conversation_baseline_sync(
                    self,
                    persist.scope_key.clone(),
                    conv_gen,
                    persist.seq,
                    persist.payload_json.as_bytes().to_vec(),
                );
            }
        }

        // Step 10: Single coalesced wake outside all locks.
        let wake = {
            let mut guard = self.lock_runtime()?;
            guard.take_wake()
        };
        let wake_queued = wake.is_some();
        if let Some(pending) = wake {
            self.deliver_wake(pending)?;
        }

        Ok(FfiNativeIngestOutcome {
            rust_internal_consumed: true,
            is_visible_thread: decision.is_visible_thread,
            suppressed_offscreen: decision.suppressed_offscreen,
            wake_queued,
        })
    }

    /// Merge live `PipelineThreadMeta` with any existing Priority Inbox item so host streaming
    /// updates never clobber user-set `is_pinned`, `is_archived`, `is_settled`, `snoozed_until_ms`,
    /// `last_read_at_ms`, or explicit titles (`R-P0-1`).
    fn merge_preserved_activity_input(
        &self,
        meta: &goat2_client_core::pipeline::PipelineThreadMeta,
        proposed_plan_update: Option<bool>,
        now_ms: u64,
    ) -> crate::thread_session_ffi::FfiActivityItemInput {
        let mut input = meta_to_activity_input(meta);
        if let Some(flag) = proposed_plan_update {
            input.has_actionable_proposed_plan = flag;
        }
        let existing = self
            .thread_session
            .list_activity_items(
                FfiActivityFilter {
                    tab: FfiActivityTab::All,
                    owned_agents_only: false,
                    include_snoozed: true,
                    include_settled: true,
                    include_archived: true,
                    environment_id: Some(meta.environment_id.clone()),
                },
                now_ms,
            )
            .ok()
            .and_then(|items| {
                items.into_iter().find(|item| {
                    item.key.environment_id == meta.environment_id
                        && item.key.item_id == meta.thread_id
                })
            });

        if let Some(prev) = existing {
            if !meta.title_explicit && !prev.title.is_empty() {
                input.title = prev.title;
            }
            input.kind = prev.kind;
            input.tab = prev.tab;
            input.owned_by_current_user = prev.owned_by_current_user;
            input.is_pinned = prev.is_pinned;
            input.is_archived = prev.is_archived;
            input.last_read_at_ms = prev.last_read_at_ms;
            if let Some(sn) = prev.snooze {
                input.snoozed_at_ms = sn.snoozed_at_ms;
                input.snoozed_until_ms = Some(sn.snoozed_until_ms);
                input.is_settled = sn.previous_is_settled;
            } else {
                input.is_settled = prev.bucket == FfiActivityBucket::Settled;
            }
            if proposed_plan_update.is_none()
                && prev
                    .needs_you_reasons
                    .contains(&FfiNeedsYouReason::ActionableProposedPlan)
            {
                input.has_actionable_proposed_plan = true;
            }
        }
        input
    }

    fn purge_superseded_dirty_cards(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
    ) -> Result<(), FfiNativeClientError> {
        let queue = self.shell_cache.shell_write_queue();
        let mut guard = self.lock_runtime()?;
        for action in actions {
            match action {
                ShellPersistAction::SyncEnvironmentCards {
                    environment_id,
                    kind_filter,
                    ..
                } => {
                    queue.clear_synthetic_only_for_env(environment_id);
                    guard.dirty_shell_cards.retain(|(env, _), (_, card)| {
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

    fn apply_shell_persist_actions(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        // Purge superseded buffered dirty cards synchronously at frame-arrival order BEFORE
        // enqueueing onto `shell_write_queue`, so earlier dirty cards can never resurrect after
        // `cards_reset`/`card_removed` while newer cards arriving AFTER this frame stay intact.
        self.purge_superseded_dirty_cards(fallback_env, actions)?;

        let queue = self.shell_cache.shell_write_queue();
        if tokio::runtime::Handle::try_current().is_ok() {
            // P1-3: Never run blocking SQLite transactions on Pen's 2-thread Tokio runtime;
            // enqueue onto the ordered FIFO shell-write worker shared with dirty-card flushes.
            let weak = Weak::clone(&self.self_weak);
            let env_owned = fallback_env.to_owned();
            let actions_owned = actions.to_vec();
            queue.enqueue(move || {
                if let Some(inner) = weak.upgrade() {
                    let _ = inner.apply_shell_persist_actions_locked(
                        &env_owned,
                        &actions_owned,
                        now_ms,
                    );
                }
            });
            return Ok(());
        }
        queue.run_serialized_sync(|| {
            self.apply_shell_persist_actions_locked(fallback_env, actions, now_ms)
        })
    }

    fn apply_shell_persist_actions_locked(
        &self,
        fallback_env: &str,
        actions: &[ShellPersistAction],
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let shell_gen = self.shell_cache.generation();

        for action in actions {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                break;
            }
            match action {
                ShellPersistAction::SyncEnvironmentCards {
                    environment_id,
                    kind_filter,
                    cards,
                } => {
                    let mut ffi_cards: Vec<FfiShellCard> = cards
                        .iter()
                        .map(|c| parsed_card_to_ffi(c, environment_id, now_i64))
                        .collect();
                    if ffi_cards.len() > MAX_SHELL_CARD_BATCH_OPS {
                        ffi_cards.sort_by(|a, b| {
                            b.sort_ts_ms
                                .cmp(&a.sort_ts_ms)
                                .then_with(|| b.thread_id.cmp(&a.thread_id))
                        });
                        ffi_cards.truncate(MAX_SHELL_CARD_BATCH_OPS);
                    }
                    let _ = self.shell_cache.cards_sync_environment(
                        shell_gen,
                        CacheWriteClass::Optional,
                        environment_id.clone(),
                        kind_filter.clone(),
                        ffi_cards,
                    );
                }
                ShellPersistAction::UpsertCards { cards } => {
                    let ffi_cards: Vec<FfiShellCard> = cards
                        .iter()
                        .map(|c| parsed_card_to_ffi(c, fallback_env, now_i64))
                        .collect();
                    for chunk in ffi_cards.chunks(MAX_SHELL_CARD_BATCH_OPS) {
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
                    let _ = self.shell_cache.cards_delete(
                        shell_gen,
                        CacheWriteClass::Optional,
                        environment_id.clone(),
                        thread_id.clone(),
                    );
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

    pub(crate) fn flush_coalesced_internal(
        &self,
        now_ms: u64,
    ) -> Result<u64, FfiNativeClientError> {
        let packets = self
            .thread_session
            .flush_due_tagged_session_deltas(now_ms)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "thread_session".into(),
                reason: e.to_string(),
            })?;

        let mut emitted = 0u64;
        for tagged in packets {
            let is_visible = {
                let guard = self.lock_runtime()?;
                guard
                    .runtime
                    .is_thread_visible(&tagged.packet.environment_id, &tagged.packet.thread_id)
            };
            if is_visible {
                self.emit_tagged_packet(tagged, false)?;
                emitted = emitted.saturating_add(1);
            }
        }

        let _ = self.flush_dirty_shell_cards_internal();

        let wake = {
            let mut guard = self.lock_runtime()?;
            guard.take_wake()
        };
        if let Some(pending) = wake {
            self.deliver_wake(pending)?;
        }
        Ok(emitted)
    }

    pub(crate) fn flush_dirty_shell_cards_internal(&self) -> Result<u64, FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(0);
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            // Offload off Pen's 2-thread Tokio runtime via `db_worker`; `flush_dirty_shell_cards_sync`
            // acquires `shell_write_queue`'s serializer mutex so dirty-card flushes can NEVER race
            // with `apply_shell_persist_actions` (`cards_reset` / `card_removed` / `cards`).
            self.db_worker.enqueue_flush_dirty_cards(&self.self_weak);
            return Ok(0);
        }
        self.flush_dirty_shell_cards_sync()
    }

    pub(crate) fn flush_dirty_shell_cards_sync(&self) -> Result<u64, FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(0);
        }
        let queue = self.shell_cache.shell_write_queue();
        queue.run_serialized_sync(|| self.flush_dirty_shell_cards_locked())
    }

    fn flush_dirty_shell_cards_locked(&self) -> Result<u64, FfiNativeClientError> {
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Ok(0);
        }
        let batch: Vec<FfiShellCard> = {
            let mut guard = self.lock_runtime()?;
            if guard.dirty_shell_cards.is_empty() {
                return Ok(0);
            }
            std::mem::take(&mut guard.dirty_shell_cards)
                .into_values()
                .map(|(_, card)| card)
                .collect()
        };
        if batch.is_empty() {
            return Ok(0);
        }
        let count = batch.len() as u64;
        let shell_gen = self.shell_cache.generation();

        // P1-1: Merge synthetic streaming cards against any existing authoritative `shell_cards`
        // row so `project_id`, `kind`, `owned`, `unread_count`, `json_blob`, and `"archived"`
        // status are never overwritten. Skip the SQLite lookup when this card is already known to
        // be synthetic-only (avoiding redundant read transactions on the hot streaming path).
        let queue = self.shell_cache.shell_write_queue();
        let mut merged_batch = Vec::with_capacity(batch.len());
        let mut newly_synthetic: Vec<(String, String)> = Vec::new();
        for card in &batch {
            let merged = if queue.is_synthetic_only(&card.environment_id, &card.thread_id) {
                card.clone()
            } else {
                match self.shell_cache.cards_get(
                    shell_gen,
                    CacheReadClass::Required,
                    card.environment_id.clone(),
                    card.thread_id.clone(),
                ) {
                    Ok(Some(existing)) => {
                        if is_synthetic_meta_card(&existing) {
                            newly_synthetic
                                .push((card.environment_id.clone(), card.thread_id.clone()));
                        }
                        merge_synthetic_card_with_existing(existing, card.clone())
                    }
                    Ok(None) => {
                        newly_synthetic.push((card.environment_id.clone(), card.thread_id.clone()));
                        card.clone()
                    }
                    Err(_) => card.clone(),
                }
            };
            merged_batch.push(merged);
        }

        if self
            .shell_cache
            .cards_upsert(shell_gen, CacheWriteClass::Optional, merged_batch)
            .is_err()
        {
            let mut guard = self.lock_runtime()?;
            for card in batch {
                let key = (card.environment_id.clone(), card.thread_id.clone());
                guard.requeue_dirty_shell_card_if_absent(key, card);
            }
            return Ok(0);
        }
        for (env, thr) in newly_synthetic {
            queue.mark_synthetic_only(env, thr);
        }
        Ok(count)
    }

    pub(crate) fn drain_changes_internal(
        &self,
        byte_budget: u64,
    ) -> Result<FfiNativeChangeBatch, FfiNativeClientError> {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let batch = {
            let mut guard = self.lock_runtime()?;
            let batch = guard.runtime.drain_changes(budget);
            if !batch.has_more {
                guard.wake_armed = true;
                guard.wake_generation = guard.wake_generation.saturating_add(1);
            }
            batch
        };
        self.metrics.add_ffi_bytes_out(batch.approx_bytes);
        if !batch.changes.is_empty() {
            self.metrics.inc_coalesced_batch();
        }
        Ok(batch.into())
    }
}
