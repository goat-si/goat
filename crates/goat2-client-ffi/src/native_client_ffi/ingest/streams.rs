//! Stream lifecycle, OPT-7 visible delta routing, and RPC ingress handlers for [`MegazordInner`].

use goat2_client_core::activity::{TaggedDeltaInput, TaggedSessionDeltaPacket};
use goat2_client_core::cursor::utf16_len;
use goat2_client_core::pipeline::StreamLifecycleAction;
use goat2_client_core::rpc::MAX_RPC_FRAME_BYTES;

use crate::rpc_ffi::{FfiRpcError, FfiRpcInboundEvent};

use super::super::pipeline::MegazordInner;
use super::super::types::{FfiNativeClientError, FfiNativeIngestOutcome};
use super::parser::{PeekResult, RpcPeekRoute};
use super::{VisibleChunk, is_assistant_markdown_stream};

impl MegazordInner {
    pub(super) fn apply_stream_lifecycle_action(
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
    pub(super) fn finish_and_clear_stream(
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

    pub(super) fn emit_tagged_packet(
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

    pub(super) fn route_visible_delta(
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

    pub(crate) fn is_rpc_attachment_active(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> bool {
        self.rpc
            .is_attachment_active(environment_id, socket_id, attachment_epoch)
    }

    pub(super) fn handle_rpc_ingress_peeked(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: &str,
        peek: &PeekResult<'_>,
    ) -> Result<Option<(FfiNativeIngestOutcome, bool)>, FfiNativeClientError> {
        // P1-6: Enforce bounded payload cap across all routes (`Skip`, `CursorOnly`, `FullFrame`,
        // and non-object/invalid JSON) before any routing copy or parsing.
        if raw_json.len() > MAX_RPC_FRAME_BYTES {
            return Err(FfiNativeClientError::InvalidInput {
                field: "raw_json".into(),
                reason: format!(
                    "frame payload of {} bytes exceeds limit of {MAX_RPC_FRAME_BYTES} bytes",
                    raw_json.len()
                ),
            });
        }

        let Some(envelope) = peek.envelope.as_ref() else {
            // Preserve exact stale-socket rejection even for non-object/invalid JSON frames.
            if !self.is_rpc_attachment_active(environment_id, socket_id, attachment_epoch) {
                self.metrics.inc_offscreen_suppressed();
                return Ok(Some((
                    FfiNativeIngestOutcome {
                        rust_internal_consumed: true,
                        is_visible_thread: false,
                        suppressed_offscreen: true,
                        wake_queued: false,
                    },
                    true,
                )));
            }
            return Ok(None);
        };

        let rpc_input = match envelope.rpc_route() {
            RpcPeekRoute::Skip => {
                if !self.is_rpc_attachment_active(environment_id, socket_id, attachment_epoch) {
                    self.metrics.inc_offscreen_suppressed();
                    return Ok(Some((
                        FfiNativeIngestOutcome {
                            rust_internal_consumed: true,
                            is_visible_thread: false,
                            suppressed_offscreen: true,
                            wake_queued: false,
                        },
                        true,
                    )));
                }
                return Ok(None);
            }
            RpcPeekRoute::CursorOnly {
                type_raw,
                sub_id_raw,
                cursor_raw,
            } => {
                if !self.is_rpc_attachment_active(environment_id, socket_id, attachment_epoch) {
                    self.metrics.inc_offscreen_suppressed();
                    return Ok(Some((
                        FfiNativeIngestOutcome {
                            rust_internal_consumed: true,
                            is_visible_thread: false,
                            suppressed_offscreen: true,
                            wake_queued: false,
                        },
                        true,
                    )));
                }
                format!(
                    r#"{{"type":{},"subId":{},"cursor":{}}}"#,
                    type_raw.get(),
                    sub_id_raw.get(),
                    cursor_raw.get()
                )
            }
            RpcPeekRoute::FullFrame => raw_json.to_owned(),
        };

        let event = self
            .rpc
            .handle_ingress_frame(
                environment_id.to_owned(),
                socket_id.to_owned(),
                attachment_epoch,
                rpc_input,
            )
            .map_err(|err| match err {
                FfiRpcError::Poisoned => FfiNativeClientError::Poisoned,
                FfiRpcError::PayloadTooLarge { bytes, limit } => {
                    FfiNativeClientError::InvalidInput {
                        field: "raw_json".into(),
                        reason: format!(
                            "frame payload of {bytes} bytes exceeds limit of {limit} bytes"
                        ),
                    }
                }
                other => FfiNativeClientError::SubsystemFailed {
                    subsystem: "rpc".into(),
                    reason: other.to_string(),
                },
            })?;
        match event {
            FfiRpcInboundEvent::IgnoredStaleSocket { .. } => {
                self.metrics.inc_offscreen_suppressed();
                Ok(Some((
                    FfiNativeIngestOutcome {
                        rust_internal_consumed: true,
                        is_visible_thread: false,
                        suppressed_offscreen: true,
                        wake_queued: false,
                    },
                    true,
                )))
            }
            FfiRpcInboundEvent::Response {
                environment_id: env,
                method,
                envelope: rpc_env,
                ..
            } => {
                let (error_code, error_message) =
                    envelope.extract_rpc_error_details(rpc_env.error.as_ref());
                let wake = {
                    let mut guard = self.lock_runtime()?;
                    guard.runtime.push_rpc_response(
                        env,
                        rpc_env.request_id,
                        method,
                        rpc_env.error.is_none(),
                        rpc_env.result_json,
                        error_code,
                        error_message,
                    );
                    guard.take_wake()
                };
                let wake_queued = wake.is_some();
                if let Some(pending) = wake {
                    self.deliver_wake(pending)?;
                }
                Ok(Some((
                    FfiNativeIngestOutcome {
                        rust_internal_consumed: true,
                        is_visible_thread: false,
                        suppressed_offscreen: false,
                        wake_queued,
                    },
                    false,
                )))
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
                Ok(Some((
                    FfiNativeIngestOutcome {
                        rust_internal_consumed: true,
                        is_visible_thread: false,
                        suppressed_offscreen: false,
                        wake_queued,
                    },
                    false,
                )))
            }
            FfiRpcInboundEvent::SubscriptionEvent { .. }
            | FfiRpcInboundEvent::HostNotification { .. }
            | FfiRpcInboundEvent::IgnoredUnknownId { .. } => Ok(None),
        }
    }

    pub(super) fn emit_visible_chunk(
        &self,
        chunk: VisibleChunk<'_>,
    ) -> Result<(), FfiNativeClientError> {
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
}
