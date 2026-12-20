//! Pure deterministic [`NativeClientRuntime`] zero-ping-pong router (`M1-INT`).
//!
//! Decodes inbound host frames, tracks all thread states in Rust, enforces active-vs-offscreen
//! visibility gating (suppressing offscreen text floods before they cross FFI), and feeds the
//! unified `64 KiB` byte-budgeted pull-drain queue.

use std::collections::BTreeMap;

use crate::contracts::ClientSurface;
use crate::cursor::utf16_len;

use super::queue::PipelineChangeQueue;
use super::types::{
    ParsedPipelineFrame, PersistDeltaDirective, PipelineChange, PipelineChangeBatch,
    PipelineDecision, PipelineTelemetry, PipelineThreadMeta, StreamLifecycleAction,
    ThreadLifecycleEvent, VisibleDeltaEmit,
};

/// Maximum preview length retained per thread card inside Rust.
const MAX_PREVIEW_BYTES: usize = 160;

#[derive(Debug, Clone)]
struct ThreadPipelineState {
    meta: PipelineThreadMeta,
    seq: u64,
    active_run_id: Option<String>,
    highest_lifecycle_seq: Option<u64>,
}

/// Pure, deterministic, WASM-safe core coordinator for the Megazord zero-ping-pong pipeline.
#[derive(Debug)]
pub struct NativeClientRuntime {
    active_surface: ClientSurface,
    is_foreground: bool,
    threads: BTreeMap<(String, String), ThreadPipelineState>,
    queue: PipelineChangeQueue,
    rust_internal_events_total: u64,
    offscreen_suppressed_events_total: u64,
    visible_deltas_queued_total: u64,
}

impl Default for NativeClientRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeClientRuntime {
    pub fn new() -> Self {
        Self {
            active_surface: ClientSurface::Workspace,
            is_foreground: true,
            threads: BTreeMap::new(),
            queue: PipelineChangeQueue::new(),
            rust_internal_events_total: 0,
            offscreen_suppressed_events_total: 0,
            visible_deltas_queued_total: 0,
        }
    }

    pub fn active_surface(&self) -> &ClientSurface {
        &self.active_surface
    }

    pub fn is_foreground(&self) -> bool {
        self.is_foreground
    }

    pub fn set_active_surface(&mut self, surface: ClientSurface) {
        self.is_foreground = !matches!(surface, ClientSurface::Background);
        self.active_surface = surface;
    }

    pub fn set_foreground(&mut self, foreground: bool) {
        self.is_foreground = foreground;
    }

    pub fn is_thread_visible(&self, environment_id: &str, thread_id: &str) -> bool {
        if !self.is_foreground {
            return false;
        }
        match &self.active_surface {
            ClientSurface::Thread {
                environment_id: env,
                thread_id: thr,
            }
            | ClientSurface::Review {
                environment_id: env,
                thread_id: thr,
            }
            | ClientSurface::Terminal {
                environment_id: env,
                thread_id: thr,
                ..
            } => env == environment_id && thr == thread_id,
            ClientSurface::Bot {
                environment_id: env,
                bot_id,
            } => env == environment_id && bot_id == thread_id,
            ClientSurface::Workspace | ClientSurface::Background => false,
        }
    }

    pub fn thread_meta(
        &self,
        environment_id: &str,
        thread_id: &str,
    ) -> Option<&PipelineThreadMeta> {
        self.threads
            .get(&(environment_id.to_owned(), thread_id.to_owned()))
            .map(|state| &state.meta)
    }

    pub fn pending_changes(&self) -> u64 {
        self.queue.len() as u64
    }

    pub fn revision(&self) -> u64 {
        self.queue.revision()
    }

    pub fn telemetry(&self) -> PipelineTelemetry {
        PipelineTelemetry {
            rust_internal_events_total: self.rust_internal_events_total,
            offscreen_suppressed_events_total: self.offscreen_suppressed_events_total,
            visible_deltas_queued_total: self.visible_deltas_queued_total,
            coalesced_batches_total: self.queue.coalesced_batches_total(),
            pending_changes: self.queue.len() as u64,
            revision: self.queue.revision(),
            tracked_threads: self.threads.len() as u64,
        }
    }

    pub fn reset_telemetry(&mut self) {
        self.rust_internal_events_total = 0;
        self.offscreen_suppressed_events_total = 0;
        self.visible_deltas_queued_total = 0;
    }

    /// Clear transient run-lifecycle state (`is_running`, `active_run_id`, `highest_lifecycle_seq`)
    /// for every tracked thread in `environment_id` when its active socket closes so reconnects
    /// never carry stale run guards or stuck `Working` status.
    pub fn clear_environment_run_state(&mut self, environment_id: &str) {
        for ((env, _), state) in &mut self.threads {
            if env == environment_id {
                state.active_run_id = None;
                state.highest_lifecycle_seq = None;
                state.meta.is_running = false;
                state.meta.is_final = true;
            }
        }
    }

    /// Process one parsed host frame inside Rust.
    ///
    /// - Updates per-thread state for ALL threads (visible and offscreen).
    /// - Emits a [`VisibleDeltaEmit`] ONLY for the active visible thread; offscreen text deltas
    ///   are suppressed from FFI and counted in `offscreen_suppressed_events_total`.
    pub fn process_parsed_frame(
        &mut self,
        environment_id: &str,
        parsed: ParsedPipelineFrame,
        now_ms: u64,
    ) -> PipelineDecision {
        self.rust_internal_events_total = self.rust_internal_events_total.saturating_add(1);

        match parsed {
            ParsedPipelineFrame::TextAppend {
                thread_id,
                item_id,
                offset,
                text,
                stream_kind,
                is_final,
                replace,
                title,
                needs_you,
            } => {
                let is_visible = self.is_thread_visible(environment_id, &thread_id);
                let key = (environment_id.to_owned(), thread_id.clone());
                let explicit_title = title.as_ref().is_some_and(|t| !t.is_empty());
                let entry = self
                    .threads
                    .entry(key)
                    .or_insert_with(|| ThreadPipelineState {
                        meta: PipelineThreadMeta {
                            environment_id: environment_id.to_owned(),
                            thread_id: thread_id.clone(),
                            title: title.clone().unwrap_or_else(|| thread_id.clone()),
                            title_explicit: explicit_title,
                            preview: String::new(),
                            is_running: true,
                            needs_you: false,
                            last_activity_ms: now_ms,
                            total_utf16_len: 0,
                            is_final: false,
                        },
                        seq: 0,
                        active_run_id: None,
                        highest_lifecycle_seq: None,
                    });

                entry.seq = entry.seq.saturating_add(1);
                let seq = entry.seq;
                if let Some(t) = title
                    && !t.is_empty()
                {
                    entry.meta.title = t;
                    entry.meta.title_explicit = true;
                }
                if let Some(flag) = needs_you {
                    entry.meta.needs_you = flag;
                }
                entry.meta.is_running = !is_final;
                entry.meta.is_final = is_final;
                entry.meta.last_activity_ms = now_ms;
                let added_u16 = utf16_len(&text);
                entry.meta.total_utf16_len = offset
                    .saturating_add(added_u16)
                    .max(entry.meta.total_utf16_len);
                append_preview(&mut entry.meta.preview, &text);
                let meta = entry.meta.clone();

                let persist = PersistDeltaDirective {
                    scope_key: format!("{environment_id}:{thread_id}"),
                    thread_id: thread_id.clone(),
                    item_id: item_id.clone(),
                    seq,
                    payload_json: serde_json::json!({
                        "itemId": item_id,
                        "offset": offset,
                        "text": text,
                        "isFinal": is_final,
                        "replace": replace,
                    })
                    .to_string(),
                };

                if is_visible {
                    PipelineDecision {
                        is_visible_thread: true,
                        suppressed_offscreen: false,
                        thread_meta: Some(meta),
                        visible_delta: Some(VisibleDeltaEmit {
                            environment_id: environment_id.to_owned(),
                            thread_id,
                            item_id,
                            offset_utf16: offset,
                            text,
                            stream_kind,
                            is_final,
                            replace,
                        }),
                        outbox_ack_client_request_id: None,
                        persist_delta_text: Some(persist),
                        stream_actions: Vec::new(),
                    }
                } else {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                    PipelineDecision {
                        is_visible_thread: false,
                        suppressed_offscreen: true,
                        thread_meta: Some(meta),
                        visible_delta: None,
                        outbox_ack_client_request_id: None,
                        persist_delta_text: Some(persist),
                        stream_actions: Vec::new(),
                    }
                }
            }
            ParsedPipelineFrame::ThreadStatus {
                thread_id,
                title,
                preview,
                is_running,
                needs_you,
            } => {
                let is_visible = self.is_thread_visible(environment_id, &thread_id);
                let key = (environment_id.to_owned(), thread_id.clone());
                let explicit_title = title.as_ref().is_some_and(|t| !t.is_empty());
                let initial_running = is_running.unwrap_or(false);
                let initial_needs_you = needs_you.unwrap_or(false);
                let entry = self
                    .threads
                    .entry(key)
                    .or_insert_with(|| ThreadPipelineState {
                        meta: PipelineThreadMeta {
                            environment_id: environment_id.to_owned(),
                            thread_id: thread_id.clone(),
                            title: title.clone().unwrap_or_else(|| thread_id.clone()),
                            title_explicit: explicit_title,
                            preview: String::new(),
                            is_running: initial_running,
                            needs_you: initial_needs_you,
                            last_activity_ms: now_ms,
                            total_utf16_len: 0,
                            is_final: !initial_running,
                        },
                        seq: 0,
                        active_run_id: None,
                        highest_lifecycle_seq: None,
                    });
                if let Some(t) = title
                    && !t.is_empty()
                {
                    entry.meta.title = t;
                    entry.meta.title_explicit = true;
                }
                if let Some(p) = preview {
                    entry.meta.preview = truncate_utf8(&p, MAX_PREVIEW_BYTES);
                }
                if let Some(flag) = needs_you {
                    entry.meta.needs_you = flag;
                }
                let mut stream_actions = Vec::new();
                if let Some(running) = is_running {
                    entry.meta.is_running = running;
                    entry.meta.is_final = !running;
                    if !running {
                        entry.active_run_id = None;
                        stream_actions.push(StreamLifecycleAction::FinishRun {
                            environment_id: environment_id.to_owned(),
                            thread_id,
                        });
                    }
                }
                entry.meta.last_activity_ms = now_ms;
                let meta = entry.meta.clone();

                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    thread_meta: Some(meta),
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions,
                }
            }
            ParsedPipelineFrame::ThreadLifecycle { thread_id, events } => {
                let is_visible = self.is_thread_visible(environment_id, &thread_id);
                let key = (environment_id.to_owned(), thread_id.clone());
                let entry = self
                    .threads
                    .entry(key)
                    .or_insert_with(|| ThreadPipelineState {
                        meta: PipelineThreadMeta {
                            environment_id: environment_id.to_owned(),
                            thread_id: thread_id.clone(),
                            title: thread_id.clone(),
                            title_explicit: false,
                            preview: String::new(),
                            is_running: false,
                            needs_you: false,
                            last_activity_ms: now_ms,
                            total_utf16_len: 0,
                            is_final: true,
                        },
                        seq: 0,
                        active_run_id: None,
                        highest_lifecycle_seq: None,
                    });

                let mut meta_changed = false;
                let mut stream_actions = Vec::new();

                for ev in events {
                    match ev {
                        ThreadLifecycleEvent::RunStarted { run_id, seq } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.active_run_id = run_id;
                            entry.meta.is_running = true;
                            entry.meta.is_final = false;
                            entry.meta.last_activity_ms = now_ms;
                            meta_changed = true;
                            stream_actions.push(StreamLifecycleAction::ResetStream {
                                environment_id: environment_id.to_owned(),
                                thread_id: thread_id.clone(),
                            });
                        }
                        ThreadLifecycleEvent::ItemCompleted {
                            run_id,
                            item_id,
                            item_type,
                            seq,
                        } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            let matches_current = entry
                                .active_run_id
                                .as_deref()
                                .is_none_or(|cur| run_id.as_deref().is_none_or(|r| r == cur));
                            if !matches_current {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.meta.last_activity_ms = now_ms;
                            let is_assistant_message =
                                item_type.as_deref() == Some("assistant_message");
                            stream_actions.push(StreamLifecycleAction::FinishItem {
                                environment_id: environment_id.to_owned(),
                                thread_id: thread_id.clone(),
                                item_id,
                                is_assistant_message,
                            });
                        }
                        ThreadLifecycleEvent::RunFinished { run_id, seq, .. } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            let matches_current = entry
                                .active_run_id
                                .as_deref()
                                .is_none_or(|cur| run_id.as_deref().is_none_or(|r| r == cur));
                            if !matches_current {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.active_run_id = None;
                            entry.meta.is_running = false;
                            entry.meta.is_final = true;
                            entry.meta.last_activity_ms = now_ms;
                            meta_changed = true;
                            stream_actions.push(StreamLifecycleAction::FinishRun {
                                environment_id: environment_id.to_owned(),
                                thread_id: thread_id.clone(),
                            });
                        }
                    }
                }

                let thread_meta = meta_changed.then(|| entry.meta.clone());
                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    thread_meta,
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions,
                }
            }
            ParsedPipelineFrame::ThreadReset { thread_id, .. } => {
                let is_visible = self.is_thread_visible(environment_id, &thread_id);
                let key = (environment_id.to_owned(), thread_id.clone());
                let thread_meta = if let Some(entry) = self.threads.get_mut(&key) {
                    entry.active_run_id = None;
                    entry.highest_lifecycle_seq = None;
                    entry.meta.is_running = false;
                    entry.meta.is_final = true;
                    entry.meta.last_activity_ms = now_ms;
                    Some(entry.meta.clone())
                } else {
                    None
                };
                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    thread_meta,
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions: vec![StreamLifecycleAction::ResetStream {
                        environment_id: environment_id.to_owned(),
                        thread_id,
                    }],
                }
            }
            ParsedPipelineFrame::OutboxAck { client_request_id } => {
                let revision = self.queue.next_revision();
                self.queue.push(PipelineChange::OutboxDelivered {
                    client_request_id: client_request_id.clone(),
                    revision,
                });
                PipelineDecision {
                    is_visible_thread: false,
                    suppressed_offscreen: false,
                    thread_meta: None,
                    visible_delta: None,
                    outbox_ack_client_request_id: Some(client_request_id),
                    persist_delta_text: None,
                    stream_actions: Vec::new(),
                }
            }
            ParsedPipelineFrame::Other { .. } => PipelineDecision {
                is_visible_thread: false,
                suppressed_offscreen: false,
                thread_meta: None,
                visible_delta: None,
                outbox_ack_client_request_id: None,
                persist_delta_text: None,
                stream_actions: Vec::new(),
            },
        }
    }

    /// Queue a coalesced visible thread delta (post-OPT-7 coalescer) into the pull-drain queue.
    pub fn push_visible_delta(
        &mut self,
        environment_id: String,
        thread_id: String,
        item_id: String,
        offset_utf16: u64,
        text: String,
        is_final: bool,
    ) {
        let revision = self.queue.next_revision();
        self.visible_deltas_queued_total = self.visible_deltas_queued_total.saturating_add(1);
        self.queue.push(PipelineChange::VisibleThreadDelta {
            environment_id,
            thread_id,
            item_id,
            offset_utf16,
            text,
            is_final,
            revision,
        });
    }

    pub fn push_inbox_summary(
        &mut self,
        needs_you_count: u32,
        running_count: u32,
        unread_done_count: u32,
        total_unread_count: u32,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::InboxSummaryUpdated {
            needs_you_count,
            running_count,
            unread_done_count,
            total_unread_count,
            revision,
        });
    }

    pub fn push_workspace_invalidated(&mut self, environment_id: String) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::WorkspaceInvalidated {
            environment_id,
            revision,
        });
    }

    pub fn push_socket_state(
        &mut self,
        environment_id: String,
        socket_id: String,
        connected: bool,
        attachment_epoch: u64,
        close_code: Option<u16>,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::SocketStateChanged {
            environment_id,
            socket_id,
            connected,
            attachment_epoch,
            close_code,
            revision,
        });
    }

    pub fn push_rpc_response(
        &mut self,
        environment_id: String,
        request_id: String,
        method: String,
        ok: bool,
        result_json: Option<String>,
        error_code: Option<i64>,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::RpcResponseReceived {
            environment_id,
            request_id,
            method,
            ok,
            result_json,
            error_code,
            revision,
        });
    }

    pub fn push_rpc_progress(
        &mut self,
        environment_id: String,
        request_id: String,
        method: String,
        frame_type: String,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::RpcProgressReceived {
            environment_id,
            request_id,
            method,
            frame_type,
            revision,
        });
    }

    pub fn push_resync_requested(&mut self, sub_id: String, thread_id: String, item_id: String) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::ResyncRequested {
            sub_id,
            thread_id,
            item_id,
            revision,
        });
    }

    pub fn drain_changes(&mut self, byte_budget: u64) -> PipelineChangeBatch {
        self.queue.drain(byte_budget)
    }

    pub fn shrink_to_fit(&mut self) {
        self.queue.shrink_to_fit();
    }
}

fn append_preview(preview: &mut String, chunk: &str) {
    if preview.len() >= MAX_PREVIEW_BYTES {
        return;
    }
    let remaining = MAX_PREVIEW_BYTES.saturating_sub(preview.len());
    preview.push_str(&truncate_utf8(chunk, remaining));
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}
