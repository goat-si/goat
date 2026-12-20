//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use std::sync::Weak;
use std::sync::atomic::Ordering;

use goat2_client_cache::shell_cards::MAX_SHELL_CARD_BATCH_OPS;
use goat2_client_core::activity::{TaggedDeltaInput, TaggedSessionDeltaPacket};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::cursor::utf16_len;
use goat2_client_core::pipeline::types::{ParsedShellCard, ShellPersistAction};
use goat2_client_core::pipeline::{StreamLifecycleAction, parse_pipeline_frame};

use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{FfiKvDurability, FfiKvWrite, FfiShellCard};
use crate::error::redact_error_message;
use crate::rpc_ffi::{FfiRpcErrorPayload, FfiRpcInboundEvent};
use crate::thread_session_ffi::{
    FfiActivityBucket, FfiActivityFilter, FfiActivityTab, FfiNeedsYouReason,
};

use super::convert::{meta_to_activity_input, meta_to_shell_card, meta_to_thread_summary};
use super::pipeline::MegazordInner;
use super::types::{FfiNativeChangeBatch, FfiNativeClientError, FfiNativeIngestOutcome};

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

    fn apply_stream_lifecycle_action(
        &self,
        action: &StreamLifecycleAction,
    ) -> Result<(), FfiNativeClientError> {
        match action {
            StreamLifecycleAction::ResetStream {
                environment_id,
                thread_id,
            } => {
                let key = (environment_id.clone(), thread_id.clone());
                let fence = self.next_stream_epoch();
                {
                    let mut guard = self.lock_runtime()?;
                    guard.advance_stream_epoch(key.clone(), fence);
                }
                let _ = self.thread_session.fence_session_epoch(
                    environment_id,
                    thread_id,
                    fence,
                    false,
                );
                let removed = {
                    let mut md = self
                        .active_markdown
                        .lock()
                        .map_err(|_| FfiNativeClientError::Poisoned)?;
                    md.fence_key(&key, fence)
                };
                if let Some(slot) = removed {
                    let _ = slot.session.append_and_maybe_finish("", true);
                }
            }
            StreamLifecycleAction::FinishItem {
                environment_id,
                thread_id,
                item_id,
                is_assistant_message,
            } => {
                self.finish_and_clear_stream(
                    environment_id,
                    thread_id,
                    Some((item_id.as_str(), *is_assistant_message)),
                )?;
            }
            StreamLifecycleAction::FinishRun {
                environment_id,
                thread_id,
            } => {
                self.finish_and_clear_stream(environment_id, thread_id, None)?;
            }
        }
        Ok(())
    }

    /// Flush any pending OPT-7 coalesced deltas with `is_final: true`, finish the session, and
    /// remove the `(environment_id, thread_id)` entry from `active_markdown`.
    ///
    /// - When `item_filter` is `Some((item_id, is_assistant_message))` (`item.completed`):
    ///   uses item-scoped completion fencing WITHOUT advancing the thread-wide `stream_epoch`, so
    ///   sibling buffered items (e.g. `command_output`) and unrelated live assistant streams stay
    ///   100% intact.
    /// - When `item_filter` is `None` (`run.finished` / `thread_status(isRunning=false)`):
    ///   advances the thread-wide `stream_epoch` atomically across runtime, coalescer, and
    ///   `active_markdown` and unconditionally drains/clears all streaming state for the thread.
    fn finish_and_clear_stream(
        &self,
        environment_id: &str,
        thread_id: &str,
        item_filter: Option<(&str, bool)>,
    ) -> Result<(), FfiNativeClientError> {
        let key = (environment_id.to_owned(), thread_id.to_owned());

        let (drained_tagged, removed_slot, item_completion_epoch) = match item_filter {
            None => {
                let fence = self.next_stream_epoch();
                {
                    let mut guard = self.lock_runtime()?;
                    guard.advance_stream_epoch(key.clone(), fence);
                }
                let drained = self
                    .thread_session
                    .drain_tagged_session_if(environment_id, thread_id, Some(fence), |_| true)
                    .ok()
                    .flatten();
                let removed = {
                    let mut md = self
                        .active_markdown
                        .lock()
                        .map_err(|_| FfiNativeClientError::Poisoned)?;
                    md.fence_key(&key, fence)
                };
                (drained, removed, None)
            }
            Some((item_id, is_assistant)) => {
                let current_epoch = {
                    let guard = self.lock_runtime()?;
                    guard.current_stream_epoch(&key)
                };
                let drained = self
                    .thread_session
                    .drain_tagged_session_if(environment_id, thread_id, None, |m| {
                        m.stream_epoch == current_epoch
                            && (m.item_id == item_id
                                || (is_assistant
                                    && is_assistant_markdown_stream(m.stream_kind.as_deref())))
                    })
                    .ok()
                    .flatten();
                let removed = {
                    let mut md = self
                        .active_markdown
                        .lock()
                        .map_err(|_| FfiNativeClientError::Poisoned)?;
                    md.finish_item(&key, item_id, is_assistant, current_epoch)
                };
                (drained, removed, Some((item_id, current_epoch)))
            }
        };

        let was_unfinished = removed_slot
            .as_ref()
            .is_some_and(|slot| !slot.session.is_finished().unwrap_or(true));

        let drained_merged = drained_tagged
            .map(|t| (t.meta, t.packet.deltas.concat()))
            .filter(|(_, text)| !text.is_empty());

        let slot_matches_drained = match (&removed_slot, &drained_merged) {
            (Some(slot), Some((meta, _))) => {
                is_assistant_markdown_stream(meta.stream_kind.as_deref())
                    && slot.item_id.as_deref().is_none_or(|id| id == meta.item_id)
            }
            _ => false,
        };

        if let Some(ref slot) = removed_slot {
            let append_text = match (&drained_merged, slot_matches_drained) {
                (Some((_, merged)), true) => merged.as_str(),
                _ => "",
            };
            let _ = slot.session.append_and_maybe_finish(append_text, true);
        }

        // Atomically record item-scoped completion fences in `RuntimeState` AND emit any final
        // `VisibleThreadDelta`(s) under the single Level-5 runtime lock so a racing
        // `flush_coalesced` that already passed `active_markdown` can NEVER push a stale
        // `is_final: false` delta after `FinishItem`'s `is_final: true` delta.
        let slot_info = removed_slot.map(|slot| {
            let slot_item_id = slot.item_id.unwrap_or_else(|| {
                item_filter
                    .map(|(id, _)| id.to_owned())
                    .unwrap_or_else(|| "item-stream".to_owned())
            });
            (slot_item_id, slot.next_offset_utf16, slot.stream_epoch)
        });

        let mut guard = self.lock_runtime()?;
        if let Some((completed_item_id, completed_epoch)) = item_completion_epoch {
            guard.record_completed_item(&key, completed_item_id, completed_epoch);
            if let Some((ref meta, _)) = drained_merged
                && meta.item_id != completed_item_id
            {
                guard.record_completed_item(&key, &meta.item_id, meta.stream_epoch);
            }
            if let Some((ref slot_item_id, _, slot_epoch)) = slot_info
                && slot_item_id != completed_item_id
            {
                guard.record_completed_item(&key, slot_item_id, slot_epoch);
            }
        }

        let is_visible = guard.runtime.is_thread_visible(environment_id, thread_id);
        let machine_node_id = guard
            .runtime
            .machine_node_id_for(environment_id, thread_id)
            .map(str::to_owned);
        let mut emitted_final_item_id: Option<String> = None;
        if let Some((meta, merged)) = drained_merged {
            emitted_final_item_id = Some(meta.item_id.clone());
            if is_visible {
                guard.runtime.push_visible_delta_tagged(
                    environment_id.to_owned(),
                    thread_id.to_owned(),
                    meta.item_id,
                    meta.first_offset_utf16,
                    merged,
                    true,
                    meta.stream_kind,
                    false,
                    machine_node_id.clone(),
                );
            }
        }

        // Independently emit a terminal `is_final: true` delta for an unfinished assistant
        // `active_markdown` slot whenever it was NOT already finalized by the drained item above
        // (e.g., `command_output` was buffered when `run.finished` arrived).
        if let Some((slot_item_id, next_offset_utf16, _)) = slot_info
            && was_unfinished
        {
            let already_emitted = emitted_final_item_id
                .as_deref()
                .is_some_and(|emitted| emitted == slot_item_id);
            if !already_emitted && is_visible {
                guard.runtime.push_visible_delta_tagged(
                    environment_id.to_owned(),
                    thread_id.to_owned(),
                    slot_item_id,
                    next_offset_utf16,
                    String::new(),
                    true,
                    Some("assistant_text".to_owned()),
                    false,
                    machine_node_id,
                );
            }
        }

        Ok(())
    }

    fn emit_tagged_packet(
        &self,
        tagged: TaggedSessionDeltaPacket,
        force_final: bool,
    ) -> Result<(), FfiNativeClientError> {
        let merged = tagged.packet.deltas.concat();
        self.emit_visible_chunk(VisibleChunk {
            environment_id: &tagged.packet.environment_id,
            thread_id: &tagged.packet.thread_id,
            item_id: &tagged.meta.item_id,
            offset_utf16: tagged.meta.first_offset_utf16,
            text: merged,
            stream_kind: tagged.meta.stream_kind.as_deref(),
            stream_epoch: tagged.meta.stream_epoch,
            is_final: tagged.meta.is_final || force_final,
            replace: false,
            machine_node_id: None,
        })
    }

    fn route_visible_delta(
        &self,
        vd: &goat2_client_core::pipeline::types::VisibleDeltaEmit,
        stream_epoch: u64,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        // P1-7: Never allow `ThreadSessionCoalescer` to coalesce chunks of the same `item_id`
        // carrying different `stream_kind` values (e.g. `assistant_text` vs `command_output`);
        // flush any buffered packet with a mismatched `stream_kind` first.
        if let Ok(Some(mismatched)) = self.thread_session.drain_tagged_session_if(
            &vd.environment_id,
            &vd.thread_id,
            None,
            |m| m.item_id == vd.item_id && m.stream_kind != vd.stream_kind,
        ) {
            self.emit_tagged_packet(mismatched, false)?;
        }

        let outcome = self
            .thread_session
            .enqueue_tagged_session_delta(
                TaggedDeltaInput {
                    environment_id: vd.environment_id.clone(),
                    thread_id: vd.thread_id.clone(),
                    item_id: vd.item_id.clone(),
                    offset_utf16: vd.offset_utf16,
                    text: vd.text.clone(),
                    stream_kind: vd.stream_kind.clone(),
                    stream_epoch,
                    is_final: vd.is_final,
                    replace: vd.replace,
                },
                now_ms,
            )
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "thread_session".into(),
                reason: e.to_string(),
            })?;

        if outcome.rejected_stale_epoch {
            return Ok(());
        }

        if let Some(prev) = outcome.switched_out {
            self.emit_tagged_packet(prev, false)?;
        }

        if vd.replace {
            return self.emit_visible_chunk(VisibleChunk {
                environment_id: &vd.environment_id,
                thread_id: &vd.thread_id,
                item_id: &vd.item_id,
                offset_utf16: vd.offset_utf16,
                text: vd.text.clone(),
                stream_kind: vd.stream_kind.as_deref(),
                stream_epoch,
                is_final: vd.is_final,
                replace: true,
                machine_node_id: vd.machine_node_id.as_deref(),
            });
        }

        if let Some(flushed) = outcome.flushed {
            self.emit_tagged_packet(flushed, vd.is_final)?;
        } else if vd.text.is_empty() && vd.is_final {
            self.emit_visible_chunk(VisibleChunk {
                environment_id: &vd.environment_id,
                thread_id: &vd.thread_id,
                item_id: &vd.item_id,
                offset_utf16: vd.offset_utf16,
                text: String::new(),
                stream_kind: vd.stream_kind.as_deref(),
                stream_epoch,
                is_final: true,
                replace: false,
                machine_node_id: vd.machine_node_id.as_deref(),
            })?;
        }
        Ok(())
    }

    fn handle_rpc_ingress(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: &str,
    ) -> Result<Option<FfiNativeIngestOutcome>, FfiNativeClientError> {
        let Ok(event) = self.rpc.handle_ingress_frame(
            environment_id.to_owned(),
            socket_id.to_owned(),
            attachment_epoch,
            raw_json.to_owned(),
        ) else {
            return Ok(None);
        };
        match event {
            FfiRpcInboundEvent::IgnoredStaleSocket { .. } => {
                self.metrics.inc_offscreen_suppressed();
                Ok(Some(FfiNativeIngestOutcome {
                    rust_internal_consumed: true,
                    is_visible_thread: false,
                    suppressed_offscreen: true,
                    wake_queued: false,
                }))
            }
            FfiRpcInboundEvent::Response {
                environment_id: env,
                method,
                envelope,
                ..
            } => {
                let (error_code, error_message) =
                    extract_rpc_error_details(raw_json, envelope.error.as_ref());
                let wake = {
                    let mut guard = self.lock_runtime()?;
                    guard.runtime.push_rpc_response(
                        env,
                        envelope.request_id,
                        method,
                        envelope.error.is_none(),
                        envelope.result_json,
                        error_code,
                        error_message,
                    );
                    guard.take_wake()
                };
                let wake_queued = wake.is_some();
                if let Some(pending) = wake {
                    self.deliver_wake(pending)?;
                }
                Ok(Some(FfiNativeIngestOutcome {
                    rust_internal_consumed: true,
                    is_visible_thread: false,
                    suppressed_offscreen: false,
                    wake_queued,
                }))
            }
            FfiRpcInboundEvent::RequestProgress {
                environment_id: env,
                request_id,
                method,
                frame_type,
                ..
            } => {
                let wake = {
                    let mut guard = self.lock_runtime()?;
                    guard
                        .runtime
                        .push_rpc_progress(env, request_id, method, frame_type);
                    guard.take_wake()
                };
                let wake_queued = wake.is_some();
                if let Some(pending) = wake {
                    self.deliver_wake(pending)?;
                }
                Ok(Some(FfiNativeIngestOutcome {
                    rust_internal_consumed: true,
                    is_visible_thread: false,
                    suppressed_offscreen: false,
                    wake_queued,
                }))
            }
            FfiRpcInboundEvent::SubscriptionEvent { .. }
            | FfiRpcInboundEvent::HostNotification { .. }
            | FfiRpcInboundEvent::IgnoredUnknownId { .. } => Ok(None),
        }
    }

    fn emit_visible_chunk(&self, chunk: VisibleChunk<'_>) -> Result<(), FfiNativeClientError> {
        if chunk.text.is_empty() && !chunk.is_final && !chunk.replace {
            return Ok(());
        }
        let key = (chunk.environment_id.to_owned(), chunk.thread_id.to_owned());
        // Re-verify visibility, stream epoch, and item completion fence under the runtime lock
        // before touching markdown.
        let still_current = {
            let guard = self.lock_runtime()?;
            guard
                .runtime
                .is_thread_visible(chunk.environment_id, chunk.thread_id)
                && guard.current_stream_epoch(&key) == chunk.stream_epoch
                && !guard.is_item_completed(&key, chunk.item_id, chunk.stream_epoch)
        };
        if !still_current {
            return Ok(());
        }

        // Step 7: Advance keyed `(environment_id, thread_id)` StreamingMarkdownSession atomically
        // with thread-wide `stream_epoch` AND item-scoped `completed_items` fencing (zero TOCTOU
        // resurrection after finish/reset/switch/close). Non-assistant streams (`command_output`,
        // `reasoning_text`, `file_change_output`, `widget_html`) NEVER enter `active_markdown`.
        if is_assistant_markdown_stream(chunk.stream_kind) {
            let next_offset = chunk.offset_utf16.saturating_add(utf16_len(&chunk.text));
            let md_session = {
                let mut md = self
                    .active_markdown
                    .lock()
                    .map_err(|_| FfiNativeClientError::Poisoned)?;
                md.upsert_for_chunk_fenced(
                    key.clone(),
                    chunk.item_id,
                    next_offset,
                    chunk.stream_epoch,
                )
            };
            let Some(session) = md_session else {
                return Ok(());
            };
            if chunk.replace {
                let _ = session.reset_and_maybe_finish(&chunk.text, chunk.is_final);
            } else {
                let _ = session.append_and_maybe_finish(&chunk.text, chunk.is_final);
            }
        } else {
            let fenced = {
                let md = self
                    .active_markdown
                    .lock()
                    .map_err(|_| FfiNativeClientError::Poisoned)?;
                md.is_item_fenced(&key, chunk.item_id, chunk.stream_epoch)
            };
            if fenced {
                return Ok(());
            }
        }

        let mut guard = self.lock_runtime()?;
        if guard
            .runtime
            .is_thread_visible(chunk.environment_id, chunk.thread_id)
            && guard.current_stream_epoch(&key) == chunk.stream_epoch
            && !guard.is_item_completed(&key, chunk.item_id, chunk.stream_epoch)
        {
            let machine_node_id = chunk.machine_node_id.map(str::to_owned).or_else(|| {
                guard
                    .runtime
                    .machine_node_id_for(chunk.environment_id, chunk.thread_id)
                    .map(str::to_owned)
            });
            guard.runtime.push_visible_delta_tagged(
                chunk.environment_id.to_owned(),
                chunk.thread_id.to_owned(),
                chunk.item_id.to_owned(),
                chunk.offset_utf16,
                chunk.text,
                chunk.is_final,
                chunk.stream_kind.map(str::to_owned),
                chunk.replace,
                machine_node_id,
            );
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

#[cfg(test)]
mod lane_rs_1_ingest_tests {
    use std::sync::Arc;

    use goat2_client_core::pipeline::types::SHELL_SNAPSHOT_NAMESPACE;
    use serde_json::json;

    use crate::cache::{CacheReadClass, default_conversation_cache_config};
    use crate::cache_shell_ffi::default_cache_shell_config;
    use crate::native_client_ffi::{
        FfiNativeClientChange, FfiNativeClientConfig, NativeClientHandle,
        default_native_client_config,
    };
    use crate::rpc_ffi::FfiRpcRequestSpec;
    use crate::thread_session_ffi::{
        FfiActivityBucket, FfiActivityFilter, FfiActivityItemInput, FfiActivityItemKey,
        FfiActivityItemKind, FfiActivityTab, FfiClientSurface,
    };

    fn test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
        let conv = dir.path().join("conversations.sqlite");
        let mut cfg: FfiNativeClientConfig =
            default_native_client_config(conv.to_string_lossy().into_owned());
        cfg.conversation_cache = default_conversation_cache_config();
        cfg.shell_cache = default_cache_shell_config();
        NativeClientHandle::new(cfg).expect("new handle")
    }

    #[test]
    fn shell_frames_persist_atomically_per_env_and_feed_shell_cards_summary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let e1 = handle
            .attach_socket("env-1".into(), "sock-1".into(), 100)
            .expect("attach env-1")
            .attachment_epoch;
        let e2 = handle
            .attach_socket("env-2".into(), "sock-2".into(), 100)
            .expect("attach env-2")
            .attachment_epoch;

        // Seed offline env-2 cards first.
        handle
            .ingest_raw_frame(
                "env-2".into(),
                "sock-2".into(),
                e2,
                json!({
                    "type": "cards",
                    "subId": "s2",
                    "cards": [
                        {"id": "off-1", "title": "Offline One", "status": "idle", "updatedAt": "2026-12-20T00:00:00Z"},
                        {"id": "off-2", "title": "Offline Two", "status": "needs_you", "openAsks": 2, "updatedAt": "2026-12-20T00:00:01Z"}
                    ]
                })
                .to_string(),
                200,
            )
            .expect("ingest env-2 cards");

        // Ingest cards, card_changed, cards_changed, bot_roster, inbox, projects, fleet,
        // fleet_summary, host_status, usage, settings on env-1.
        let frames = [
            json!({
                "type": "cards",
                "subId": "s1",
                "cards": [
                    {"id": "t1", "title": "Thread One", "status": "running", "updatedAt": "2026-12-20T00:01:00Z"},
                    {"id": "t-stale", "title": "Stale", "status": "idle", "updatedAt": "2026-12-20T00:00:10Z"}
                ]
            }),
            json!({
                "type": "cards",
                "subId": "s1",
                "cards": [
                    {"id": "t1", "title": "Thread One Updated", "status": "running", "updatedAt": "2026-12-20T00:02:00Z"}
                ]
            }),
            json!({
                "type": "card_changed",
                "subId": "s1",
                "card": {"id": "t2", "title": "Thread Two", "status": "needs_you", "openAsks": 1, "updatedAt": "2026-12-20T00:03:00Z"}
            }),
            json!({
                "type": "cards_changed",
                "subId": "s1",
                "cards": [
                    {"id": "t3", "title": "Thread Three", "status": "idle", "updatedAt": "2026-12-20T00:04:00Z"}
                ]
            }),
            json!({
                "type": "bot_roster",
                "subId": "s-bot",
                "bots": [
                    {"botId": "main", "name": "GOAT", "pinned": true, "unreadCount": 1}
                ]
            }),
            json!({"type": "inbox", "subId": "s-in", "items": [{"id": "ask-1"}]}),
            json!({"type": "projects", "subId": "s-pr", "projects": [{"id": "p1", "title": "Repo"}]}),
            json!({"type": "fleet", "subId": "s-fl", "snapshot": {"machines": [{"nodeId": "env-1"}]}}),
            json!({"type": "fleet_summary", "subId": "s-fs", "seq": 1, "machines": [], "alertCount": 0}),
            json!({"type": "host_status", "subId": "s-hs", "pressure": {"level": "normal"}}),
            json!({"type": "usage", "subId": "s-us", "snapshot": {"windows": []}}),
            json!({"type": "settings", "subId": "s-st", "settings": {"lanConnections": true}}),
        ];

        for (idx, frame) in frames.iter().enumerate() {
            handle
                .ingest_raw_frame(
                    "env-1".into(),
                    "sock-1".into(),
                    e1,
                    frame.to_string(),
                    300 + idx as u64,
                )
                .expect("ingest frame");
        }

        // Verify t-stale was pruned by env-1's second `cards` snapshot, while env-2 is untouched!
        let shell_gen = handle.shell_cache().generation();
        assert!(
            handle
                .shell_cache()
                .cards_get(
                    shell_gen,
                    CacheReadClass::Required,
                    "env-1".into(),
                    "t-stale".into()
                )
                .expect("cards_get")
                .is_none(),
            "stale env-1 card must be pruned by atomic env sync"
        );
        assert!(
            handle
                .shell_cache()
                .cards_get(
                    shell_gen,
                    CacheReadClass::Required,
                    "env-2".into(),
                    "off-1".into()
                )
                .expect("cards_get")
                .is_some(),
            "offline env-2 cards must NEVER be wiped by env-1 sync"
        );

        // Verify ALL snapshot KV keys exist in shell-store.sqlite!
        for key in [
            "inbox:env-1",
            "projects:env-1",
            "fleet:env-1",
            "fleet_summary:env-1",
            "host_status:env-1",
            "bot_roster:env-1",
            "usage:env-1",
            "settings:env-1",
        ] {
            assert!(
                handle
                    .shell_cache()
                    .kv_get(
                        shell_gen,
                        CacheReadClass::Required,
                        SHELL_SNAPSHOT_NAMESPACE.into(),
                        key.into(),
                        1_000,
                    )
                    .expect("kv_get")
                    .is_some(),
                "expected persisted shell snapshot key {key}"
            );
        }

        // Verify authoritative shell_cards_summary() on NativeClientHandle!
        // env-2: 2 thread cards (unread=2); env-1: 3 thread cards (unread=1) + 1 bot card (unread=1) => total 6, unread 4.
        let summary = handle.shell_cards_summary().expect("shell_cards_summary");
        assert_eq!(summary.total, 6);
        assert_eq!(summary.unread_total, 4);
        assert_eq!(summary.by_environment.len(), 2);

        // cards_reset on env-1 wipes env-1 thread cards ONLY, preserving env-1 bots AND offline env-2!
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                e1,
                json!({"type": "cards_reset", "subId": "s1", "reason": "epoch_changed", "epoch": "ep-3"}).to_string(),
                500,
            )
            .expect("cards_reset env-1");

        let after_reset = handle.shell_cards_summary().expect("summary after reset");
        assert_eq!(
            after_reset.total, 3,
            "env-2 (2 thread cards) + env-1 (1 bot card) must survive env-1 thread cards_reset"
        );
    }

    #[test]
    fn r_p0_1_preserves_activity_user_metadata_and_suppresses_unchanged_inbox_wakes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let epoch = handle
            .attach_socket("env-1".into(), "sock-1".into(), 100)
            .expect("attach")
            .attachment_epoch;

        // Pre-seed a pinned, snoozed, read Priority Inbox item.
        handle
            .thread_session()
            .upsert_activity_item(
                FfiActivityItemInput {
                    key: FfiActivityItemKey {
                        environment_id: "env-1".into(),
                        item_id: "thr-bg".into(),
                    },
                    kind: FfiActivityItemKind::Thread,
                    tab: FfiActivityTab::Threads,
                    title: "Pinned Custom Title".into(),
                    owned_by_current_user: true,
                    has_pending_approvals: false,
                    has_pending_user_input: false,
                    pending_user_input_at_ms: None,
                    has_pending_subagent_request: false,
                    pending_guest_message_count: 0,
                    has_actionable_proposed_plan: false,
                    is_running: false,
                    is_failed: false,
                    failed_at_ms: None,
                    has_runtime_error: false,
                    is_settled: true,
                    is_archived: true,
                    is_pinned: true,
                    snoozed_at_ms: Some(90),
                    snoozed_until_ms: Some(9_000),
                    last_activity_at_ms: 95,
                    last_read_at_ms: Some(95),
                },
                100,
            )
            .expect("seed activity");
        let _ = handle.drain_changes(0).expect("drain setup");

        // Stream 10 rapid offscreen tokens within 100ms; user metadata MUST be preserved and
        // unchanged summary must NOT spam InboxSummaryUpdated wakes!
        for i in 0..10u64 {
            handle
                .ingest_raw_frame(
                    "env-1".into(),
                    "sock-1".into(),
                    epoch,
                    json!({
                        "type": "text_append",
                        "threadId": "thr-bg",
                        "itemId": "i1",
                        "offset": i,
                        "text": "x"
                    })
                    .to_string(),
                    200 + i * 10,
                )
                .expect("ingest offscreen");
        }

        let items = handle
            .thread_session()
            .list_activity_items(
                FfiActivityFilter {
                    tab: FfiActivityTab::All,
                    owned_agents_only: false,
                    include_snoozed: true,
                    include_settled: true,
                    include_archived: true,
                    environment_id: Some("env-1".into()),
                },
                300,
            )
            .expect("list");
        let item = items
            .iter()
            .find(|it| it.key.item_id == "thr-bg")
            .expect("thr-bg present");
        assert!(item.is_pinned, "is_pinned must be preserved");
        assert!(item.is_archived, "is_archived must be preserved");
        assert_eq!(
            item.title, "Pinned Custom Title",
            "explicit user title must be preserved"
        );
        assert_eq!(
            item.last_read_at_ms,
            Some(95),
            "last_read_at_ms must be preserved"
        );
        assert_eq!(
            item.snooze
                .as_ref()
                .map(|s| (s.snoozed_until_ms, s.previous_is_settled)),
            Some((9_000, true)),
            "snooze & settled metadata must be preserved"
        );
        assert_ne!(item.bucket, FfiActivityBucket::NeedsYou);

        // Drain first summary, then send another offscreen token at >= 500ms with SAME summary -> 0 changes!
        let _ = handle.drain_changes(0).expect("drain first");
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-bg",
                    "itemId": "i1",
                    "offset": 10,
                    "text": "y"
                })
                .to_string(),
                1_000,
            )
            .expect("ingest later");
        let second_batch = handle.drain_changes(0).expect("drain second");
        assert!(
            second_batch.changes.is_empty(),
            "unchanged inbox summary must emit zero InboxSummaryUpdated changes: {:?}",
            second_batch.changes
        );
    }

    #[test]
    fn p0_08_tags_stream_kind_replace_and_remote_machine_without_leaking_to_markdown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let epoch = handle
            .attach_socket("env-hub".into(), "sock-hub".into(), 100)
            .expect("attach hub")
            .attachment_epoch;

        // Focus a REMOTE machine's thread relayed over hub socket `env-hub`!
        handle
            .set_active_surface(
                FfiClientSurface::Thread {
                    environment_id: "node-remote".into(),
                    thread_id: "thr-rem".into(),
                },
                110,
            )
            .expect("focus remote thread");
        let _ = handle.drain_changes(0).expect("drain setup");

        // 1. Non-assistant `command_output` with `replace: true` + `machine.nodeId` MUST propagate
        //    `stream_kind`, `replace = true`, and `machine_node_id` WITHOUT touching `active_markdown`!
        handle
            .ingest_raw_frame(
                "env-hub".into(),
                "sock-hub".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "machine": {"nodeId": "node-remote", "name": "Mac Studio"},
                    "threadId": "thr-rem",
                    "itemId": "cmd-1",
                    "offset": 0,
                    "streamKind": "command_output",
                    "text": "$ cargo test\n",
                    "replace": true
                })
                .to_string(),
                120,
            )
            .expect("ingest remote command_output");

        assert!(
            handle.active_markdown_snapshot().expect("snap").is_none(),
            "non-assistant command_output must NEVER enter active_markdown"
        );

        // 2. Non-assistant `reasoning_text` and `widget_html` also stay out of `active_markdown`.
        handle
            .ingest_raw_frame(
                "env-hub".into(),
                "sock-hub".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "machine": {"nodeId": "node-remote"},
                    "threadId": "thr-rem",
                    "itemId": "reason-1",
                    "offset": 0,
                    "streamKind": "reasoning_text",
                    "text": "thinking...",
                    "replace": false
                })
                .to_string(),
                130,
            )
            .expect("ingest reasoning");
        handle.flush_coalesced(200).expect("flush reasoning");
        assert!(
            handle.active_markdown_snapshot().expect("snap").is_none(),
            "reasoning_text must NEVER enter active_markdown"
        );

        let batch = handle.drain_changes(0).expect("drain deltas");
        let cmd_delta = batch.changes.iter().find_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta {
                environment_id,
                item_id,
                text,
                stream_kind,
                replace,
                machine_node_id,
                ..
            } if item_id == "cmd-1" => Some((
                environment_id.clone(),
                text.clone(),
                stream_kind.clone(),
                *replace,
                machine_node_id.clone(),
            )),
            _ => None,
        });
        assert_eq!(
            cmd_delta,
            Some((
                "node-remote".to_owned(),
                "$ cargo test\n".to_owned(),
                Some("command_output".to_owned()),
                true,
                Some("node-remote".to_owned()),
            )),
            "VisibleThreadDelta must preserve stream_kind, replace=true, and remote machine_node_id"
        );

        let reason_delta = batch.changes.iter().find_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta {
                item_id,
                stream_kind,
                replace,
                machine_node_id,
                ..
            } if item_id == "reason-1" => {
                Some((stream_kind.clone(), *replace, machine_node_id.clone()))
            }
            _ => None,
        });
        assert_eq!(
            reason_delta,
            Some((
                Some("reasoning_text".to_owned()),
                false,
                Some("node-remote".to_owned()),
            ))
        );
    }

    #[test]
    fn p1_22_rpc_rejection_preserves_structured_host_error_code_and_message() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let epoch = handle
            .attach_socket("env-1".into(), "sock-1".into(), 100)
            .expect("attach")
            .attachment_epoch;

        let outbound = handle
            .send_rpc_request(
                FfiRpcRequestSpec {
                    environment_id: "env-1".into(),
                    method: "start_thread".into(),
                    params_json: "{}".into(),
                    timeout_ms: Some(5_000),
                },
                "sock-1".into(),
                epoch,
                Some("cid-err-1".into()),
                false,
                110,
            )
            .expect("begin rpc");
        let req_id = outbound.request_id.expect("request_id");
        let _ = handle.drain_changes(0).expect("drain setup");

        // Real host CommandResult rejection frame with structured CommandError {code, message}.
        let rejection = json!({
            "type": "command_result",
            "reqId": req_id,
            "ok": false,
            "error": {
                "code": "forbidden",
                "message": "Not allowed to operate on this host"
            }
        })
        .to_string();
        handle
            .ingest_raw_frame("env-1".into(), "sock-1".into(), epoch, rejection, 120)
            .expect("ingest rejection");

        let batch = handle.drain_changes(0).expect("drain");
        let resp = batch.changes.iter().find_map(|c| match c {
            FfiNativeClientChange::RpcResponseReceived {
                request_id,
                ok,
                error_code,
                error_message,
                ..
            } if request_id == &req_id => Some((*ok, error_code.clone(), error_message.clone())),
            _ => None,
        });
        assert_eq!(
            resp,
            Some((
                false,
                Some("forbidden".to_owned()),
                Some("Not allowed to operate on this host".to_owned()),
            )),
            "RpcResponseReceived must preserve structured host CommandError code and message"
        );
    }

    #[test]
    fn p1_1_live_streaming_and_caught_up_never_clobber_authoritative_shell_cards() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let epoch = handle
            .attach_socket("env-1".into(), "sock-1".into(), 100)
            .expect("attach")
            .attachment_epoch;

        // 1. Seed an authoritative read ThreadCard with real project_id, unread=false, pinnedAt, effectiveCwd.
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "card_changed",
                    "subId": "s1",
                    "card": {
                        "id": "thr-auth",
                        "title": "Authoritative Card",
                        "projectId": "proj-real",
                        "status": "idle",
                        "unread": false,
                        "pinnedAt": "2026-12-20T00:00:00Z",
                        "effectiveCwd": "/repo/real",
                        "updatedAt": "2026-12-20T00:00:00Z"
                    }
                })
                .to_string(),
                150,
            )
            .expect("card_changed");

        // 2. Stream a live text_append + run.finished on thr-auth.
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-auth",
                    "itemId": "a1",
                    "offset": 0,
                    "text": "Live preview update"
                })
                .to_string(),
                200,
            )
            .expect("text_append");
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "thread_event",
                    "threadId": "thr-auth",
                    "line": {"seq": 2, "type": "run.finished", "runId": "r1", "outcome": "completed"}
                })
                .to_string(),
                250,
            )
            .expect("run.finished");

        let shell_gen = handle.shell_cache().generation();
        let after_live = handle
            .shell_cache()
            .cards_get(
                shell_gen,
                CacheReadClass::Required,
                "env-1".into(),
                "thr-auth".into(),
            )
            .expect("cards_get")
            .expect("card present");
        assert_eq!(after_live.project_id, "proj-real");
        assert_eq!(after_live.unread_count, 0);
        assert_eq!(after_live.status, "idle");
        assert!(after_live.json_blob.contains("pinnedAt"));
        assert!(after_live.json_blob.contains("/repo/real"));

        // 3. thread_caught_up with full card MUST NOT overwrite it with a synthetic stub in Step 6b!
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "thread_caught_up",
                    "threadId": "thr-auth",
                    "cursor": {"epoch": "e1", "seq": 5},
                    "fold": {"activeRunId": null, "openRequests": []},
                    "card": {
                        "id": "thr-auth",
                        "title": "CaughtUp Card",
                        "projectId": "proj-caught",
                        "status": "idle",
                        "unread": false,
                        "effectiveCwd": "/repo/caught",
                        "updatedAt": "2026-12-20T00:05:00Z"
                    }
                })
                .to_string(),
                300,
            )
            .expect("thread_caught_up");
        let after_caught = handle
            .shell_cache()
            .cards_get(
                shell_gen,
                CacheReadClass::Required,
                "env-1".into(),
                "thr-auth".into(),
            )
            .expect("cards_get")
            .expect("card present");
        assert_eq!(after_caught.project_id, "proj-caught");
        assert_eq!(after_caught.unread_count, 0);
        assert!(after_caught.json_blob.contains("/repo/caught"));
    }

    #[test]
    fn p1_3_tokio_offload_serializes_dirty_flushes_and_cards_reset_without_resurrection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let epoch = handle
            .attach_socket("env-1".into(), "sock-1".into(), 100)
            .expect("attach")
            .attachment_epoch;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");

        for iter in 0..20u64 {
            let base_ts = 200 + iter * 100;
            let h = Arc::clone(&handle);
            let del_id = format!("thr-del-{iter}");
            let after_id = format!("thr-after-{iter}");
            rt.block_on(async move {
                // Enqueue text_append (dirty shell card) followed immediately by cards_reset on Tokio!
                h.ingest_raw_frame(
                    "env-1".into(),
                    "sock-1".into(),
                    epoch,
                    json!({
                        "type": "text_append",
                        "threadId": del_id,
                        "itemId": "a1",
                        "offset": 0,
                        "text": "soon deleted",
                        "isFinal": true
                    })
                    .to_string(),
                    base_ts,
                )
                .expect("ingest text_append on tokio");
                h.ingest_raw_frame(
                    "env-1".into(),
                    "sock-1".into(),
                    epoch,
                    json!({
                        "type": "cards_reset",
                        "subId": "s1",
                        "reason": "epoch_changed",
                        "epoch": format!("ep-{iter}")
                    })
                    .to_string(),
                    base_ts + 10,
                )
                .expect("ingest cards_reset on tokio");
                // A newer card arriving AFTER cards_reset must survive the queued reset!
                h.ingest_raw_frame(
                    "env-1".into(),
                    "sock-1".into(),
                    epoch,
                    json!({
                        "type": "text_append",
                        "threadId": after_id,
                        "itemId": "a2",
                        "offset": 0,
                        "text": "arrived after reset",
                        "isFinal": true
                    })
                    .to_string(),
                    base_ts + 20,
                )
                .expect("ingest post-reset text_append on tokio");
            });

            // shell_cards_summary() drains FIFO queue synchronously -> ONLY `thr-after-{iter}` exists!
            let summary = handle.shell_cards_summary().expect("shell_cards_summary");
            assert_eq!(
                summary.total, 1,
                "FIFO shell write queue must drop thr-del-{iter} and keep thr-after-{iter}"
            );
            let shell_gen = handle.shell_cache().generation();
            assert!(
                handle
                    .shell_cache()
                    .cards_get(
                        shell_gen,
                        CacheReadClass::Required,
                        "env-1".into(),
                        format!("thr-del-{iter}"),
                    )
                    .expect("cards_get del")
                    .is_none(),
                "deleted card must never resurrect"
            );
            assert!(
                handle
                    .shell_cache()
                    .cards_get(
                        shell_gen,
                        CacheReadClass::Required,
                        "env-1".into(),
                        format!("thr-after-{iter}"),
                    )
                    .expect("cards_get after")
                    .is_some(),
                "post-reset card must survive queued cards_reset"
            );
        }
    }

    #[test]
    fn p1_7_same_item_id_with_mismatched_stream_kind_never_coalesces_into_markdown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = test_handle(&dir);
        let epoch = handle
            .attach_socket("env-1".into(), "sock-1".into(), 100)
            .expect("attach")
            .attachment_epoch;

        handle
            .set_active_surface(
                FfiClientSurface::Thread {
                    environment_id: "env-1".into(),
                    thread_id: "thr-1".into(),
                },
                110,
            )
            .expect("focus");
        let _ = handle.drain_changes(0).expect("drain setup");

        // Assistant text chunk buffered inside 48ms OPT-7 coalescing window.
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-1",
                    "itemId": "shared-id",
                    "offset": 0,
                    "streamKind": "assistant_text",
                    "text": "Assistant prose"
                })
                .to_string(),
                200,
            )
            .expect("assistant chunk");

        // Non-assistant command_output with the SAME item_id 5ms later MUST split instead of
        // coalescing into the assistant buffer or leaking into active_markdown!
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-1",
                    "itemId": "shared-id",
                    "offset": 0,
                    "streamKind": "command_output",
                    "text": "$ rm -rf /nope\n"
                })
                .to_string(),
                205,
            )
            .expect("cmd chunk");
        handle.flush_coalesced(300).expect("flush");

        let snap = handle
            .active_markdown_snapshot()
            .expect("snap")
            .expect("assistant markdown present");
        let joined = format!("{:?} {:?}", snap.committed_blocks, snap.tail_blocks);
        assert!(joined.contains("Assistant prose"));
        assert!(
            !joined.contains("rm -rf"),
            "command_output with colliding item_id must NEVER leak into active_markdown: {joined}"
        );
    }
}
