//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use std::sync::atomic::Ordering;

use goat2_client_core::activity::{TaggedDeltaInput, TaggedSessionDeltaPacket};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::cursor::utf16_len;
use goat2_client_core::pipeline::{StreamLifecycleAction, parse_pipeline_frame};

use crate::cache::CacheWriteClass;
use crate::cache_shell_ffi::FfiShellCard;
use crate::rpc_ffi::FfiRpcInboundEvent;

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
}

fn is_assistant_markdown_stream(stream_kind: Option<&str>) -> bool {
    stream_kind.is_none_or(|kind| matches!(kind, "assistant_text" | "assistant" | "plan_text"))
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

        // Step 6b: Synchronize Workspace thread summary (preserving existing user metadata) +
        // Priority Inbox + dirty shell card.
        if let Some(ref meta) = decision.thread_meta {
            let _ = self.workspace.upsert_thread_preserving_metadata(
                meta_to_thread_summary(meta),
                meta.title_explicit,
            );
            let _ = self
                .thread_session
                .upsert_activity_item(meta_to_activity_input(meta), now_ms);

            let card = meta_to_shell_card(meta);
            let flush_card_now = {
                let mut guard = self.lock_runtime()?;
                let key = (meta.environment_id.clone(), meta.thread_id.clone());
                let prev =
                    guard.insert_known_shell_card(key.clone(), meta.is_running, meta.needs_you);
                let state_changed = prev != Some((meta.is_running, meta.needs_you));
                guard.insert_dirty_shell_card(key, card);
                state_changed || meta.is_final
            };
            if flush_card_now {
                let _ = self.flush_dirty_shell_cards_internal();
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
        }

        // Step 6c & 7: Single unified flow for active visible thread:
        // Engine -> OPT-7 ThreadSessionCoalescer -> VisibleThreadDelta + StreamingMarkdownSession.
        if let Some(ref vd) = decision.visible_delta {
            self.route_visible_delta(vd, visible_stream_epoch.unwrap_or(0), now_ms)?;
        }

        // Step 6d: Apply deterministic stream lifecycle actions (`run.started`, `item.completed`,
        // `run.finished`, `thread_reset`, `thread_status(isRunning=false)`) keyed strictly by
        // `(environment_id, thread_id)`.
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
        let mut emitted_final_item_id: Option<String> = None;
        if let Some((meta, merged)) = drained_merged {
            emitted_final_item_id = Some(meta.item_id.clone());
            if is_visible {
                guard.runtime.push_visible_delta(
                    environment_id.to_owned(),
                    thread_id.to_owned(),
                    meta.item_id,
                    meta.first_offset_utf16,
                    merged,
                    true,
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
                guard.runtime.push_visible_delta(
                    environment_id.to_owned(),
                    thread_id.to_owned(),
                    slot_item_id,
                    next_offset_utf16,
                    String::new(),
                    true,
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
        })
    }

    fn route_visible_delta(
        &self,
        vd: &goat2_client_core::pipeline::types::VisibleDeltaEmit,
        stream_epoch: u64,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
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
                let wake = {
                    let mut guard = self.lock_runtime()?;
                    guard.runtime.push_rpc_response(
                        env,
                        envelope.request_id,
                        method,
                        envelope.error.is_none(),
                        envelope.result_json,
                        envelope.error.as_ref().map(|e| e.code),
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
        // resurrection after finish/reset/switch/close).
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
            guard.runtime.push_visible_delta(
                chunk.environment_id.to_owned(),
                chunk.thread_id.to_owned(),
                chunk.item_id.to_owned(),
                chunk.offset_utf16,
                chunk.text,
                chunk.is_final,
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
            self.db_worker.enqueue_flush_dirty_cards(&self.self_weak);
            return Ok(0);
        }
        self.flush_dirty_shell_cards_sync()
    }

    pub(crate) fn flush_dirty_shell_cards_sync(&self) -> Result<u64, FfiNativeClientError> {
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
        if self
            .shell_cache
            .cards_upsert(shell_gen, CacheWriteClass::Optional, batch.clone())
            .is_err()
        {
            let mut guard = self.lock_runtime()?;
            for card in batch {
                let key = (card.environment_id.clone(), card.thread_id.clone());
                guard.requeue_dirty_shell_card_if_absent(key, card);
            }
            return Ok(0);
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
