//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::pipeline::parse_pipeline_frame;

use crate::cache::{CacheWriteClass, CacheWriteOp};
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
            let dec = guard
                .runtime
                .process_parsed_frame(environment_id, parsed, now_ms);
            if let Some(ref vd) = dec.visible_delta {
                guard.active_item_ids.insert(
                    (vd.environment_id.clone(), vd.thread_id.clone()),
                    vd.item_id.clone(),
                );
            }
            dec
        };

        if decision.suppressed_offscreen {
            self.metrics.inc_offscreen_suppressed();
        }

        // Step 6a: Outbox delivery ack inside Rust.
        if let Some(ref req_id) = decision.outbox_ack_client_request_id {
            let _ = self.composer_outbox.ack_delivered(req_id.clone(), now_ms);
        }

        // Step 6b: Synchronize Workspace thread summary + Priority Inbox + dirty shell card.
        if let Some(ref meta) = decision.thread_meta {
            let _ = self.workspace.upsert_thread(meta_to_thread_summary(meta));
            let _ = self
                .thread_session
                .upsert_activity_item(meta_to_activity_input(meta), now_ms);

            let card = meta_to_shell_card(meta);
            let flush_card_now = {
                let mut guard = self.lock_runtime()?;
                let key = (meta.environment_id.clone(), meta.thread_id.clone());
                let prev = guard
                    .known_shell_cards
                    .insert(key.clone(), (meta.is_running, meta.needs_you));
                let state_changed = prev != Some((meta.is_running, meta.needs_you));
                guard.dirty_shell_cards.insert(key, card);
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
            let _ = self.thread_session.open_thread_session(
                vd.environment_id.clone(),
                vd.thread_id.clone(),
                now_ms,
            );
            if let Ok(coalesce) = self.thread_session.enqueue_session_delta(
                vd.environment_id.clone(),
                vd.thread_id.clone(),
                vd.text.clone(),
                now_ms,
            ) && let Some(packet) = coalesce.flushed
            {
                let merged = packet.deltas.concat();
                self.emit_visible_chunk(
                    &packet.environment_id,
                    &packet.thread_id,
                    &vd.item_id,
                    vd.offset_utf16,
                    merged,
                    vd.is_final,
                )?;
            } else if vd.is_final {
                self.flush_coalesced_internal(now_ms.saturating_add(DEFAULT_STREAM_COALESCE_MS))?;
            }
        }

        // Step 8: Persist active visible thread checkpoint into conversations.sqlite when Active.
        if decision.is_visible_thread
            && self.cache_writes_enabled.load(Ordering::Acquire)
            && let Some(ref persist) = decision.persist_delta_text
        {
            let conv_gen = self.conversation_cache.generation();
            let _ = self.conversation_cache.write(
                conv_gen,
                CacheWriteClass::Optional,
                CacheWriteOp::ReplaceBaseline {
                    scope: persist.scope_key.clone(),
                    seq: persist.seq,
                    payload: persist.payload_json.as_bytes().to_vec(),
                },
            );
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
        if text.is_empty() {
            return Ok(());
        }
        let md_session = {
            let mut md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            let needs_init = !md.as_ref().is_some_and(|slot| {
                slot.environment_id == environment_id && slot.thread_id == thread_id
            });
            if needs_init {
                *md = Some(ActiveMarkdownSlot {
                    environment_id: environment_id.to_owned(),
                    thread_id: thread_id.to_owned(),
                    session: StreamingMarkdownSession::new(),
                });
            }
            md.as_ref().map(|slot| Arc::clone(&slot.session))
        };
        if let Some(session) = md_session
            && let Ok(rev) = session.revision()
        {
            let _ = session.append_delta(rev, text.clone());
            if is_final && let Ok(next_rev) = session.revision() {
                let _ = session.finish(next_rev);
            }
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
            let (is_visible, item_id, is_final) = {
                let guard = self.lock_runtime()?;
                let vis = guard
                    .runtime
                    .is_thread_visible(&pkt.environment_id, &pkt.thread_id);
                let item_id = guard
                    .active_item_ids
                    .get(&(pkt.environment_id.clone(), pkt.thread_id.clone()))
                    .cloned()
                    .unwrap_or_else(|| "item-stream".to_owned());
                let is_final = guard
                    .runtime
                    .thread_meta(&pkt.environment_id, &pkt.thread_id)
                    .is_some_and(|m| m.is_final);
                (vis, item_id, is_final)
            };
            if is_visible {
                let merged = pkt.deltas.concat();
                self.emit_visible_chunk(
                    &pkt.environment_id,
                    &pkt.thread_id,
                    &item_id,
                    0,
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
        let batch: Vec<FfiShellCard> = {
            let mut guard = self.lock_runtime()?;
            if guard.dirty_shell_cards.is_empty() {
                return Ok(0);
            }
            std::mem::take(&mut guard.dirty_shell_cards)
                .into_values()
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
                guard
                    .dirty_shell_cards
                    .entry((card.environment_id.clone(), card.thread_id.clone()))
                    .or_insert(card);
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
