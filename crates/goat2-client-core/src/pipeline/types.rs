//! Owned, flat, WASM-pure data types for the `M1-INT` Rust-internal zero-ping-pong pipeline.

use serde::{Deserialize, Serialize};

use crate::changes::CHANGE_OVERHEAD_BYTES;

/// Lightweight per-thread metadata kept synchronized in Rust for all active & offscreen threads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineThreadMeta {
    pub environment_id: String,
    pub thread_id: String,
    pub title: String,
    pub title_explicit: bool,
    pub preview: String,
    pub is_running: bool,
    pub needs_you: bool,
    pub last_activity_ms: u64,
    pub total_utf16_len: u64,
    pub is_final: bool,
}

/// Log lifecycle event decoded from `thread_event`, `thread_event_batch`, or a top-level log frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadLifecycleEvent {
    RunStarted {
        run_id: Option<String>,
        seq: Option<u64>,
    },
    ItemCompleted {
        run_id: Option<String>,
        item_id: String,
        item_type: Option<String>,
        seq: Option<u64>,
    },
    RunFinished {
        run_id: Option<String>,
        outcome: Option<String>,
        seq: Option<u64>,
    },
}

/// Decoded Rust-internal host frame payload routed by [`super::NativeClientRuntime`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedPipelineFrame {
    TextAppend {
        thread_id: String,
        item_id: String,
        offset: u64,
        text: String,
        stream_kind: Option<String>,
        is_final: bool,
        replace: bool,
        title: Option<String>,
        needs_you: Option<bool>,
    },
    ThreadStatus {
        thread_id: String,
        title: Option<String>,
        preview: Option<String>,
        is_running: Option<bool>,
        needs_you: Option<bool>,
    },
    ThreadLifecycle {
        thread_id: String,
        events: Vec<ThreadLifecycleEvent>,
    },
    ThreadReset {
        thread_id: String,
        epoch: Option<String>,
    },
    OutboxAck {
        client_request_id: String,
    },
    Other {
        frame_type: String,
    },
}

/// Unified pull-drain change item emitted by the Megazord pipeline to SwiftUI / Compose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PipelineChange {
    /// Coalesced streaming delta for the currently active visible thread ONLY.
    VisibleThreadDelta {
        environment_id: String,
        thread_id: String,
        item_id: String,
        offset_utf16: u64,
        text: String,
        is_final: bool,
        revision: u64,
    },
    /// Coalesced inbox badge summary reflecting updates across all (including offscreen) threads.
    InboxSummaryUpdated {
        needs_you_count: u32,
        running_count: u32,
        unread_done_count: u32,
        total_unread_count: u32,
        revision: u64,
    },
    /// Workspace list invalidation marker (coalesced to avoid flooding offscreen list churn).
    WorkspaceInvalidated {
        environment_id: String,
        revision: u64,
    },
    /// Connection / socket lifecycle transition handled internally between Pen, Supervisor & RPC.
    SocketStateChanged {
        environment_id: String,
        socket_id: String,
        connected: bool,
        attachment_epoch: u64,
        close_code: Option<u16>,
        revision: u64,
    },
    /// Correlated RPC response settled inside Rust without UI bounce.
    RpcResponseReceived {
        environment_id: String,
        request_id: String,
        method: String,
        ok: bool,
        result_json: Option<String>,
        error_code: Option<i64>,
        revision: u64,
    },
    /// Non-terminal RPC progress notification.
    RpcProgressReceived {
        environment_id: String,
        request_id: String,
        method: String,
        frame_type: String,
        revision: u64,
    },
    /// Outbox delivery acknowledgement processed internally in Rust.
    OutboxDelivered {
        client_request_id: String,
        revision: u64,
    },
    /// Stream gap requiring host item resync.
    ResyncRequested {
        sub_id: String,
        thread_id: String,
        item_id: String,
        revision: u64,
    },
}

impl PipelineChange {
    /// Approximate UTF-8 byte cost used by the `64 KiB` byte-budgeted pull-drain queue.
    pub fn estimated_bytes(&self) -> u64 {
        let payload = match self {
            Self::VisibleThreadDelta {
                environment_id,
                thread_id,
                item_id,
                text,
                ..
            } => environment_id
                .len()
                .saturating_add(thread_id.len())
                .saturating_add(item_id.len())
                .saturating_add(text.len()),
            Self::InboxSummaryUpdated { .. } => 32,
            Self::WorkspaceInvalidated { environment_id, .. } => environment_id.len(),
            Self::SocketStateChanged {
                environment_id,
                socket_id,
                ..
            } => environment_id.len().saturating_add(socket_id.len()),
            Self::RpcResponseReceived {
                environment_id,
                request_id,
                method,
                result_json,
                ..
            } => environment_id
                .len()
                .saturating_add(request_id.len())
                .saturating_add(method.len())
                .saturating_add(result_json.as_ref().map_or(0, String::len)),
            Self::RpcProgressReceived {
                environment_id,
                request_id,
                method,
                frame_type,
                ..
            } => environment_id
                .len()
                .saturating_add(request_id.len())
                .saturating_add(method.len())
                .saturating_add(frame_type.len()),
            Self::OutboxDelivered {
                client_request_id, ..
            } => client_request_id.len(),
            Self::ResyncRequested {
                sub_id,
                thread_id,
                item_id,
                ..
            } => sub_id
                .len()
                .saturating_add(thread_id.len())
                .saturating_add(item_id.len()),
        };
        (payload as u64).saturating_add(CHANGE_OVERHEAD_BYTES)
    }
}

/// Byte-budgeted batch returned by [`super::NativeClientRuntime::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineChangeBatch {
    pub revision: u64,
    pub changes: Vec<PipelineChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

/// Streaming markdown / coalescer lifecycle directive emitted by [`super::NativeClientRuntime`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamLifecycleAction {
    /// Discard pending coalesced deltas and clear active streaming state for `(environment_id, thread_id)`.
    ResetStream {
        environment_id: String,
        thread_id: String,
    },
    /// Finish and clear active streaming state for a completed item (`item.completed`).
    FinishItem {
        environment_id: String,
        thread_id: String,
        item_id: String,
        is_assistant_message: bool,
    },
    /// Flush any pending deltas with `is_final: true` and clear active streaming state for the thread.
    FinishRun {
        environment_id: String,
        thread_id: String,
    },
}

/// Deterministic routing output returned by [`super::NativeClientRuntime::process_parsed_frame`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineDecision {
    pub is_visible_thread: bool,
    pub suppressed_offscreen: bool,
    pub thread_meta: Option<PipelineThreadMeta>,
    pub visible_delta: Option<VisibleDeltaEmit>,
    pub outbox_ack_client_request_id: Option<String>,
    pub persist_delta_text: Option<PersistDeltaDirective>,
    pub stream_actions: Vec<StreamLifecycleAction>,
}

/// Active visible thread delta routed to streaming Markdown and coalescer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleDeltaEmit {
    pub environment_id: String,
    pub thread_id: String,
    pub item_id: String,
    pub offset_utf16: u64,
    pub text: String,
    pub stream_kind: Option<String>,
    pub is_final: bool,
    pub replace: bool,
}

/// Lightweight persistence directive for `conversations.sqlite` when lifecycle is `Active`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistDeltaDirective {
    pub scope_key: String,
    pub thread_id: String,
    pub item_id: String,
    pub seq: u64,
    pub payload_json: String,
}

/// Pure deterministic telemetry snapshot maintained by [`super::NativeClientRuntime`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineTelemetry {
    pub rust_internal_events_total: u64,
    pub offscreen_suppressed_events_total: u64,
    pub visible_deltas_queued_total: u64,
    pub coalesced_batches_total: u64,
    pub pending_changes: u64,
    pub revision: u64,
    pub tracked_threads: u64,
}
