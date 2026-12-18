//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::pipeline::parse_pipeline_frame;

use crate::cache::CacheWriteClass;
use crate::cache_shell_ffi::FfiShellCard;
use crate::markdown_ffi::StreamingMarkdownSession;
use crate::rpc_ffi::FfiRpcInboundEvent;
use crate::thread_session_ffi::DEFAULT_STREAM_COALESCE_MS;

use super::convert::{meta_to_activity_input, meta_to_shell_card, meta_to_thread_summary};
use super::pipeline::{ActiveMarkdownSlot, MegazordInner};
use super::types::{FfiNativeChangeBatch, FfiNativeClientError, FfiNativeIngestOutcome};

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

    fn route_visible_delta(
        &self,
        vd: &goat2_client_core::pipeline::types::VisibleDeltaEmit,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        let key = (vd.environment_id.clone(), vd.thread_id.clone());

        // If a different item_id is currently buffered for this visible thread, flush the previous
        // item first so multi-item text and UTF-16 offsets never mix.
        let needs_item_switch_flush = {
            let guard = self.lock_runtime()?;
            guard
                .buffered_visible_meta
                .get(&key)
                .is_some_and(|(_, meta)| meta.item_id != vd.item_id)
        };
        if needs_item_switch_flush {
            self.flush_coalesced_internal(now_ms.saturating_add(DEFAULT_STREAM_COALESCE_MS))?;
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
                let had_buffered = {
                    let mut guard = self.lock_runtime()?;
                    if let Some((_, meta)) = guard.buffered_visible_meta.get_mut(&key) {
                        meta.is_final = true;
                        true
                    } else {
                        false
                    }
                };
                if had_buffered {
                    let _ = self.flush_coalesced_internal(
                        now_ms.saturating_add(DEFAULT_STREAM_COALESCE_MS),
                    )?;
                }
                let needs_explicit_final = !had_buffered || {
                    let mut guard = self.lock_runtime()?;
                    guard.buffered_visible_meta.remove(&key).is_some()
                };
                if needs_explicit_final {
                    self.emit_visible_chunk(
                        &vd.environment_id,
                        &vd.thread_id,
                        &vd.item_id,
                        vd.offset_utf16,
                        String::new(),
                        true,
                    )?;
                }
            }
            return Ok(());
        }

        // Record the FIRST buffered chunk's exact `offset_utf16` and `item_id`.
        {
            let mut guard = self.lock_runtime()?;
            guard.upsert_buffered_visible_meta(
                key.clone(),
                vd.item_id.clone(),
                vd.offset_utf16,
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
            let (item_id, first_offset, is_final) = match meta {
                Some(m) => (m.item_id, m.first_offset_utf16, m.is_final || vd.is_final),
                None => (vd.item_id.clone(), vd.offset_utf16, vd.is_final),
            };
            let merged = packet.deltas.concat();
            self.emit_visible_chunk(
                &packet.environment_id,
                &packet.thread_id,
                &item_id,
                first_offset,
                merged,
                is_final,
            )?;
        } else if vd.is_final {
            self.flush_coalesced_internal(now_ms.saturating_add(DEFAULT_STREAM_COALESCE_MS))?;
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

    fn emit_visible_chunk(
        &self,
        environment_id: &str,
        thread_id: &str,
        item_id: &str,
        offset_utf16: u64,
        text: String,
        is_final: bool,
    ) -> Result<(), FfiNativeClientError> {
        if text.is_empty() && !is_final {
            return Ok(());
        }
        // Step 7: Advance active StreamingMarkdownSession atomically (zero revision TOCTOU race).
        let md_session = {
            let mut md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            let same_slot = md.as_ref().is_some_and(|slot| {
                slot.environment_id == environment_id
                    && slot.thread_id == thread_id
                    && slot
                        .item_id
                        .as_deref()
                        .is_none_or(|existing| existing == item_id)
            });
            if !same_slot {
                *md = Some(ActiveMarkdownSlot {
                    environment_id: environment_id.to_owned(),
                    thread_id: thread_id.to_owned(),
                    item_id: Some(item_id.to_owned()),
                    session: StreamingMarkdownSession::new(),
                });
            } else if let Some(slot) = md.as_mut()
                && slot.item_id.is_none()
            {
                slot.item_id = Some(item_id.to_owned());
            }
            md.as_ref().map(|slot| Arc::clone(&slot.session))
        };
        if let Some(session) = md_session {
            let _ = session.append_and_maybe_finish(&text, is_final);
        }

        let mut guard = self.lock_runtime()?;
        guard.runtime.push_visible_delta(
            environment_id.to_owned(),
            thread_id.to_owned(),
            item_id.to_owned(),
            offset_utf16,
            text,
            is_final,
        );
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
                let (item_id, first_offset, is_final) = match meta {
                    Some(m) => (m.item_id, m.first_offset_utf16, m.is_final),
                    None => ("item-stream".to_owned(), 0, false),
                };
                let merged = pkt.deltas.concat();
                self.emit_visible_chunk(
                    &pkt.environment_id,
                    &pkt.thread_id,
                    &item_id,
                    first_offset,
                    merged,
                    is_final,
                )?;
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
