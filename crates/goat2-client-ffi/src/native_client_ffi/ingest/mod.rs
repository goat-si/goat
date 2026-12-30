//! Zero-ping-pong raw frame ingress, OPT-7 coalescing, sibling SQLite sync, and `64 KiB` drain.

use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::pipeline::types::ParsedPipelineFrame;
use goat2_client_core::rpc::MAX_RPC_FRAME_BYTES;

use crate::thread_session_ffi::{FfiActivityBucket, FfiNeedsYouReason};

use super::convert::{meta_to_activity_input, meta_to_shell_card, meta_to_thread_summary};
use super::pipeline::MegazordInner;
use super::types::{FfiNativeChangeBatch, FfiNativeClientError, FfiNativeIngestOutcome};

#[cfg(test)]
mod card_limit_tests;
mod cursor_kv;
#[cfg(test)]
mod cursor_kv_tests;
#[cfg(test)]
mod hotpath_tests;
pub(crate) mod parser;
mod parser_cards;
#[cfg(test)]
mod r17b_tests;
#[cfg(test)]
mod r18a_cgate_tests;
#[cfg(test)]
mod r18a_gsb1_tests;
#[cfg(test)]
mod r18a_tests;
mod shell_sync;
mod streams;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turn_tests;
mod v3_store;

use self::parser::{PeekResult, peek_frame_envelope};
use self::shell_sync::shell_actions_cover_card;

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

/// Classification metadata returned alongside [`FfiNativeIngestOutcome`] for zero-reparse
/// managed socket passthrough decisions.
pub(crate) struct IngestFrameReport {
    pub(crate) outcome: FfiNativeIngestOutcome,
    pub(crate) frame_type: String,
    pub(crate) handled_by_rust: bool,
    pub(crate) stale_socket: bool,
}

#[derive(Default, serde::Deserialize)]
struct HostHello {
    #[serde(default)]
    hello: HelloRange,
}

/// The part of goat2_contracts::MeshHello that matters here.
#[derive(Default, serde::Deserialize)]
struct HelloRange {
    #[serde(default)]
    capabilities: Vec<String>,
}

impl MegazordInner {
    /// Core zero-ping-pong Rust ingress pipeline:
    /// `Pen/WS -> Supervisor -> Single-Pass RawValue Peek -> HostRpc -> ClientCoreEngine
    ///  -> NativeClientRuntime -> Coalescer -> Workspace/Inbox/Outbox -> CardIndexes
    ///  -> Always-Async SQLite Caches -> Active Markdown -> Coalesced Wake`.
    pub(crate) fn ingest_raw_frame_internal(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: String,
        now_ms: u64,
    ) -> Result<FfiNativeIngestOutcome, FfiNativeClientError> {
        self.ingest_raw_frame_with_report(
            environment_id,
            socket_id,
            attachment_epoch,
            raw_json,
            now_ms,
        )
        .map(|report| report.outcome)
    }

    pub(crate) fn ingest_raw_frame_with_report(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: String,
        now_ms: u64,
    ) -> Result<IngestFrameReport, FfiNativeClientError> {
        // P1-6: Reject oversized frames BEFORE `peek_frame_envelope` parses or allocates.
        if raw_json.len() > MAX_RPC_FRAME_BYTES {
            return Err(FfiNativeClientError::InvalidInput {
                field: "raw_json".into(),
                reason: format!(
                    "frame payload of {} bytes exceeds limit of {MAX_RPC_FRAME_BYTES} bytes",
                    raw_json.len()
                ),
            });
        }
        let peek = peek_frame_envelope(&raw_json);
        self.ingest_raw_frame_with_peek(
            environment_id,
            socket_id,
            attachment_epoch,
            &raw_json,
            &peek,
            now_ms,
        )
    }

    pub(crate) fn ingest_raw_frame_with_peek(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: &str,
        peek: &PeekResult<'_>,
        now_ms: u64,
    ) -> Result<IngestFrameReport, FfiNativeClientError> {
        if raw_json.len() > MAX_RPC_FRAME_BYTES {
            return Err(FfiNativeClientError::InvalidInput {
                field: "raw_json".into(),
                reason: format!(
                    "frame payload of {} bytes exceeds limit of {MAX_RPC_FRAME_BYTES} bytes",
                    raw_json.len()
                ),
            });
        }

        self.metrics.inc_rust_internal_event();

        let peeked_kind = match &peek.envelope {
            Some(env) => env.kind_str().into_owned(),
            None => peek.fallback_kind.to_owned(),
        };

        // Step 3: Epoch-fenced Host RPC decode & routing (skips full DOM parse for non-RPC frames).
        if let Some((early, stale_socket)) = self.handle_rpc_ingress_peeked(
            environment_id,
            socket_id,
            attachment_epoch,
            raw_json,
            peek,
        )? {
            if !stale_socket {
                let _ = self.supervisor.on_socket_activity(
                    environment_id.to_owned(),
                    socket_id.to_owned(),
                    now_ms,
                );
            }
            return Ok(IngestFrameReport {
                outcome: early,
                frame_type: peeked_kind,
                handled_by_rust: true,
                stale_socket,
            });
        }

        // Step 2 (post-fence): Supervisor activity heartbeat (no lock nested).
        let _ = self.supervisor.on_socket_activity(
            environment_id.to_owned(),
            socket_id.to_owned(),
            now_ms,
        );

        // Step 4: Feed legacy/routed stream engine (resync detection & backward compat).
        // Skip cloning `raw_json` on the hot path when no legacy routes are registered.
        if self.engine.has_routes()
            && let Ok(decision) = self.engine.classify_and_ingest_raw(raw_json.to_owned())
            && let Some(resync) = decision.resync_needed
        {
            let mut guard = self.lock_runtime()?;
            guard
                .runtime
                .push_resync_requested(resync.sub_id, resync.thread_id, resync.item_id);
        }

        // Step 5: Decode typed pipeline frame from the already-peeked `RawValue` envelope (zero
        // second full-frame parse) and classify visibility inside pure NativeClientRuntime.
        let parsed = match &peek.envelope {
            Some(env) => env.decode_pipeline_frame(raw_json),
            None => ParsedPipelineFrame::Other {
                frame_type: peek.fallback_kind.to_owned(),
            },
        };
        let handled_by_rust = !matches!(parsed, ParsedPipelineFrame::Other { .. });
        let hello = (peeked_kind == "phone_hello")
            .then(|| serde_json::from_str::<HostHello>(raw_json).unwrap_or_default());
        let (decision, visible_stream_epoch) = {
            let mut guard = self.lock_runtime()?;
            if let Some(hello) = hello {
                guard
                    .runtime
                    .note_host_hello(environment_id, &hello.hello.capabilities);
            }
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

        // Step 6a.5: Project live `CardIndexes` + persist decoded shell snapshot & card sync frames
        // into `shell-store.sqlite` (`shell_cards` + `kv_entries`), strictly scoped per environment.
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
                let summary = self
                    .thread_session
                    .upsert_activity_item_and_summary(activity_input, now_ms)
                    .ok();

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

                if let Some(summary) = summary {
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

        // The frames of the thread on the screen name the socket that carries it, also when that is the socket of a hub.
        if decision.is_visible_thread
            && let Some(meta) = &decision.thread_meta
        {
            if meta.is_running {
                self.report_running_frame(socket_id, &meta.environment_id, &meta.thread_id)?;
            } else {
                // Any socket can have been marked for the turn of a relayed thread.
                self.report_turns();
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

        // Step 8 (SN-R1): streamed text never writes the `env:thread` baseline. That row holds the whole
        // thread page the native apps save and read back on a cold open, so only
        // `ConversationCache::save_thread_baseline` may replace it.

        // Step 10: Single coalesced wake outside all locks.
        let wake = {
            let mut guard = self.lock_runtime()?;
            guard.take_wake()
        };
        let wake_queued = wake.is_some();
        if let Some(pending) = wake {
            self.deliver_wake(pending)?;
        }

        Ok(IngestFrameReport {
            outcome: FfiNativeIngestOutcome {
                rust_internal_consumed: true,
                is_visible_thread: decision.is_visible_thread,
                suppressed_offscreen: decision.suppressed_offscreen,
                wake_queued,
            },
            frame_type: peeked_kind,
            handled_by_rust,
            stale_socket: false,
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
            .get_activity_item(&meta.environment_id, &meta.thread_id, now_ms)
            .ok()
            .flatten();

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
