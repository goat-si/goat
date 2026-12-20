//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use std::sync::atomic::Ordering;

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

        // Step 5: Parse & classify visibility inside pure NativeClientRuntime.
        let parsed = parse_pipeline_frame(&raw_json);
        let decision = {
            let mut guard = self.lock_runtime()?;
            guard
                .runtime
                .process_parsed_frame(environment_id, parsed, now_ms)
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
            self.route_visible_delta(vd, now_ms)?;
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
                {
                    let mut guard = self.lock_runtime()?;
                    guard.buffered_visible_meta.remove(&key);
                }
                let _ = self
                    .thread_session
                    .drain_session_buffered_deltas(environment_id, thread_id);
                let removed = {
                    let mut md = self
                        .active_markdown
                        .lock()
                        .map_err(|_| FfiNativeClientError::Poisoned)?;
                    md.remove(&key)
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
    /// When `item_filter` is `Some((item_id, is_assistant_message))`, only matching items (or any
    /// active assistant slot when `is_assistant_message` is true) are finalized and cleared.
    /// When `None` (`run.finished` / `thread_status(isRunning=false)`), all streaming state for
    /// `(environment_id, thread_id)` is unconditionally finalized and cleared.
    fn finish_and_clear_stream(
        &self,
        environment_id: &str,
        thread_id: &str,
        item_filter: Option<(&str, bool)>,
    ) -> Result<(), FfiNativeClientError> {
        let key = (environment_id.to_owned(), thread_id.to_owned());

        let removed_meta = {
            let mut guard = self.lock_runtime()?;
            let should_remove =
                guard
                    .buffered_visible_meta
                    .get(&key)
                    .is_some_and(|(_, m)| match item_filter {
                        None => true,
                        Some((item_id, is_assistant)) => m.item_id == item_id || is_assistant,
                    });
            if should_remove {
                guard.buffered_visible_meta.remove(&key).map(|(_, m)| m)
            } else {
                None
            }
        };

        let drained_text = if removed_meta.is_some() || item_filter.is_none() {
            self.thread_session
                .drain_session_buffered_deltas(environment_id, thread_id)
                .ok()
                .flatten()
                .map(|pkt| pkt.deltas.concat())
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        let removed_slot = {
            let mut md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            match item_filter {
                None => md.remove(&key),
                Some((item_id, is_assistant)) => md.remove_if(&key, |slot| {
                    is_assistant
                        || slot.item_id.is_none()
                        || slot.item_id.as_deref() == Some(item_id)
                }),
            }
        };

        let was_unfinished = removed_slot
            .as_ref()
            .is_some_and(|slot| !slot.session.is_finished().unwrap_or(true));

        if let Some(ref slot) = removed_slot {
            let append_text = match (&removed_meta, &drained_text) {
                (Some(meta), Some(merged))
                    if is_assistant_markdown_stream(meta.stream_kind.as_deref()) =>
                {
                    merged.as_str()
                }
                _ => "",
            };
            let _ = slot.session.append_and_maybe_finish(append_text, true);
        }

        if let (Some(meta), Some(merged)) = (removed_meta, drained_text) {
            let mut guard = self.lock_runtime()?;
            if guard.runtime.is_thread_visible(environment_id, thread_id) {
                guard.runtime.push_visible_delta(
                    environment_id.to_owned(),
                    thread_id.to_owned(),
                    meta.item_id,
                    meta.first_offset_utf16,
                    merged,
                    true,
                );
            }
        } else if let Some(slot) = removed_slot
            && was_unfinished
        {
            let fallback_item = item_filter
                .map(|(id, _)| id.to_owned())
                .unwrap_or_else(|| "item-stream".to_owned());
            let mut guard = self.lock_runtime()?;
            if guard.runtime.is_thread_visible(environment_id, thread_id) {
                guard.runtime.push_visible_delta(
                    environment_id.to_owned(),
                    thread_id.to_owned(),
                    slot.item_id.unwrap_or(fallback_item),
                    slot.next_offset_utf16,
                    String::new(),
                    true,
                );
            }
        }

        Ok(())
    }

    fn flush_single_buffered_thread(
        &self,
        environment_id: &str,
        thread_id: &str,
        force_final: bool,
    ) -> Result<bool, FfiNativeClientError> {
        let key = (environment_id.to_owned(), thread_id.to_owned());
        let meta = {
            let mut guard = self.lock_runtime()?;
            guard.buffered_visible_meta.remove(&key).map(|(_, m)| m)
        };
        let packet = self
            .thread_session
            .drain_session_buffered_deltas(environment_id, thread_id)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "thread_session".into(),
                reason: e.to_string(),
            })?;
        let Some(pkt) = packet else {
            return Ok(false);
        };
        let (item_id, first_offset, stream_kind, is_final) = match meta {
            Some(m) => (
                m.item_id,
                m.first_offset_utf16,
                m.stream_kind,
                m.is_final || force_final,
            ),
            None => ("item-stream".to_owned(), 0, None, force_final),
        };
        let merged = pkt.deltas.concat();
        self.emit_visible_chunk(VisibleChunk {
            environment_id,
            thread_id,
            item_id: &item_id,
            offset_utf16: first_offset,
            text: merged,
            stream_kind: stream_kind.as_deref(),
            is_final,
            replace: false,
        })?;
        Ok(true)
    }

    fn route_visible_delta(
        &self,
        vd: &goat2_client_core::pipeline::types::VisibleDeltaEmit,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        let key = (vd.environment_id.clone(), vd.thread_id.clone());

        // Replace frames supersede any previously buffered chunks for this visible thread.
        if vd.replace {
            {
                let mut guard = self.lock_runtime()?;
                guard.buffered_visible_meta.remove(&key);
            }
            let _ = self
                .thread_session
                .drain_session_buffered_deltas(&vd.environment_id, &vd.thread_id);
            return self.emit_visible_chunk(VisibleChunk {
                environment_id: &vd.environment_id,
                thread_id: &vd.thread_id,
                item_id: &vd.item_id,
                offset_utf16: vd.offset_utf16,
                text: vd.text.clone(),
                stream_kind: vd.stream_kind.as_deref(),
                is_final: vd.is_final,
                replace: true,
            });
        }

        // If a different item_id is currently buffered for this visible thread, flush ONLY this
        // thread's previous item first so multi-item text and UTF-16 offsets never mix.
        let needs_item_switch_flush = {
            let guard = self.lock_runtime()?;
            guard
                .buffered_visible_meta
                .get(&key)
                .is_some_and(|(_, meta)| meta.item_id != vd.item_id)
        };
        if needs_item_switch_flush {
            let _ = self.flush_single_buffered_thread(&vd.environment_id, &vd.thread_id, false)?;
        }

        // Ensure the visible thread session is open; evict offscreen sessions if external callers
        // filled the 128-session cap so visible tokens are never silently dropped.
        if self
            .thread_session
            .open_thread_session(vd.environment_id.clone(), vd.thread_id.clone(), now_ms)
            .is_err()
        {
            let _ = self.thread_session.evict_sessions_on_memory_warning(true);
            let _ = self.thread_session.open_thread_session(
                vd.environment_id.clone(),
                vd.thread_id.clone(),
                now_ms,
            );
        }

        // Handle empty terminal `is_final: true` frame cleanly without dropping completion signal
        // (including when prior tokens are still buffered inside the 48ms OPT-7 coalescer window).
        if vd.text.is_empty() {
            if vd.is_final {
                let flushed =
                    self.flush_single_buffered_thread(&vd.environment_id, &vd.thread_id, true)?;
                if !flushed {
                    self.emit_visible_chunk(VisibleChunk {
                        environment_id: &vd.environment_id,
                        thread_id: &vd.thread_id,
                        item_id: &vd.item_id,
                        offset_utf16: vd.offset_utf16,
                        text: String::new(),
                        stream_kind: vd.stream_kind.as_deref(),
                        is_final: true,
                        replace: false,
                    })?;
                }
            }
            return Ok(());
        }

        // Record the FIRST buffered chunk's exact `offset_utf16`, `item_id`, and `stream_kind`.
        {
            let mut guard = self.lock_runtime()?;
            guard.upsert_buffered_visible_meta(
                key.clone(),
                vd.item_id.clone(),
                vd.offset_utf16,
                vd.stream_kind.clone(),
                vd.is_final,
            );
        }

        if let Ok(coalesce) = self.thread_session.enqueue_session_delta(
            vd.environment_id.clone(),
            vd.thread_id.clone(),
            vd.text.clone(),
            now_ms,
        ) && let Some(packet) = coalesce.flushed
        {
            let meta = {
                let mut guard = self.lock_runtime()?;
                guard.buffered_visible_meta.remove(&key).map(|(_, m)| m)
            };
            let (item_id, first_offset, stream_kind, is_final) = match meta {
                Some(m) => (
                    m.item_id,
                    m.first_offset_utf16,
                    m.stream_kind,
                    m.is_final || vd.is_final,
                ),
                None => (
                    vd.item_id.clone(),
                    vd.offset_utf16,
                    vd.stream_kind.clone(),
                    vd.is_final,
                ),
            };
            let merged = packet.deltas.concat();
            self.emit_visible_chunk(VisibleChunk {
                environment_id: &packet.environment_id,
                thread_id: &packet.thread_id,
                item_id: &item_id,
                offset_utf16: first_offset,
                text: merged,
                stream_kind: stream_kind.as_deref(),
                is_final,
                replace: false,
            })?;
        } else if vd.is_final {
            let _ = self.flush_single_buffered_thread(&vd.environment_id, &vd.thread_id, true)?;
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
        if chunk.text.is_empty() && !chunk.is_final {
            return Ok(());
        }
        // Re-verify visibility under the runtime lock so a concurrent `set_active_surface` switch
        // can NEVER allow a departing thread to write into `active_markdown` or emit a stale delta.
        let still_visible = {
            let guard = self.lock_runtime()?;
            guard
                .runtime
                .is_thread_visible(chunk.environment_id, chunk.thread_id)
        };
        if !still_visible {
            return Ok(());
        }

        // Step 7: Advance keyed `(environment_id, thread_id)` StreamingMarkdownSession atomically
        // (zero revision TOCTOU race and zero cross-thread bleed).
        if is_assistant_markdown_stream(chunk.stream_kind) {
            let next_offset = chunk.offset_utf16.saturating_add(utf16_len(&chunk.text));
            let key = (chunk.environment_id.to_owned(), chunk.thread_id.to_owned());
            let md_session = {
                let mut md = self
                    .active_markdown
                    .lock()
                    .map_err(|_| FfiNativeClientError::Poisoned)?;
                md.upsert_for_chunk(key, chunk.item_id, next_offset)
            };
            if chunk.replace {
                let _ = md_session.reset_and_maybe_finish(&chunk.text, chunk.is_final);
            } else {
                let _ = md_session.append_and_maybe_finish(&chunk.text, chunk.is_final);
            }
        }

        let mut guard = self.lock_runtime()?;
        if guard
            .runtime
            .is_thread_visible(chunk.environment_id, chunk.thread_id)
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
            .flush_due_session_deltas(now_ms)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "thread_session".into(),
                reason: e.to_string(),
            })?;

        let mut emitted = 0u64;
        for pkt in packets {
            let key = (pkt.environment_id.clone(), pkt.thread_id.clone());
            let (is_visible, meta) = {
                let mut guard = self.lock_runtime()?;
                let vis = guard
                    .runtime
                    .is_thread_visible(&pkt.environment_id, &pkt.thread_id);
                let meta = guard.buffered_visible_meta.remove(&key).map(|(_, m)| m);
                (vis, meta)
            };
            if is_visible {
                let (item_id, first_offset, stream_kind, is_final) = match meta {
                    Some(m) => (m.item_id, m.first_offset_utf16, m.stream_kind, m.is_final),
                    None => ("item-stream".to_owned(), 0, None, false),
                };
                let merged = pkt.deltas.concat();
                self.emit_visible_chunk(VisibleChunk {
                    environment_id: &pkt.environment_id,
                    thread_id: &pkt.thread_id,
                    item_id: &item_id,
                    offset_utf16: first_offset,
                    text: merged,
                    stream_kind: stream_kind.as_deref(),
                    is_final,
                    replace: false,
                })?;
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
