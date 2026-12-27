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

/// Default namespace in `shell-store.sqlite` `kv_entries` for per-environment shell snapshots.
pub const SHELL_SNAPSHOT_NAMESPACE: &str = "shell_snapshot";

/// Maximum UTF-8 byte length of a single decoded shell card's `json_blob` (512 KiB).
pub const MAX_SHELL_CARD_JSON_BYTES: usize = 512 * 1024;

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
    RequestOpened {
        request_id: String,
        run_id: Option<String>,
        kind: Option<String>,
        summary: Option<String>,
        seq: Option<u64>,
    },
    RequestResolved {
        request_id: String,
        outcome: Option<String>,
        seq: Option<u64>,
    },
    ProposedPlan {
        item_id: Option<String>,
        run_id: Option<String>,
        seq: Option<u64>,
    },
}

/// Decoded thread or bot shell card ready for persistence into `shell-store.sqlite` (`shell_cards`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedShellCard {
    /// Optional explicit environment/machine override from `card.machine.nodeId` or `environmentId`.
    pub environment_id: Option<String>,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub project_id: String,
    pub status: String,
    pub owned: bool,
    pub unread_count: u32,
    pub sort_ts_ms: Option<i64>,
    pub json_blob: String,
    pub is_running: bool,
    pub needs_you: bool,
    pub is_archived: bool,
    /// Pre-extracted pinned flag (`pinned: true` or non-empty/positive `pinnedAt`) so downstream
    /// v3 indexing never re-parses `json_blob`.
    #[serde(default)]
    pub is_pinned: bool,
    /// Pre-extracted parent thread ID (`parentThreadId` > `parent` > `launchedBy` > `forkedFrom`).
    #[serde(default)]
    pub parent_thread_id: Option<String>,
    /// Pre-extracted canonical launcher key for child-thread rollups and indexing.
    #[serde(default)]
    pub launcher_key: Option<String>,
}

/// Multipart `inbox` snapshot metadata (`C5-20`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxPartInfo {
    pub snapshot_id: String,
    pub index: u32,
    pub last: bool,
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
        machine_node_id: Option<String>,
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
        machine_node_id: Option<String>,
        events: Vec<ThreadLifecycleEvent>,
    },
    ThreadReset {
        thread_id: String,
        machine_node_id: Option<String>,
        epoch: Option<String>,
    },
    ThreadCaughtUp {
        thread_id: String,
        machine_id: Option<String>,
        active_run_id: Option<String>,
        has_open_requests: Option<bool>,
        open_request_ids: Vec<String>,
        has_fold: bool,
        card: Option<ParsedShellCard>,
    },
    OutboxAck {
        client_request_id: String,
    },
    CardsSnapshot {
        machine_id: Option<String>,
        cards: Vec<ParsedShellCard>,
    },
    CardsChanged {
        cards: Vec<ParsedShellCard>,
    },
    CardRemoved {
        machine_id: Option<String>,
        thread_id: String,
    },
    CardsReset {
        machine_id: Option<String>,
        epoch: Option<String>,
        /// The machine left (reason `thread_missing`), so none of its cards come again.
        has_left: bool,
        cards: Vec<ParsedShellCard>,
    },
    InboxSnapshot {
        sub_id: Option<String>,
        part: Option<InboxPartInfo>,
        items_json: Vec<String>,
        unreadable_json: Option<String>,
        raw_json: String,
    },
    ProjectsSnapshot {
        raw_json: String,
    },
    FleetSnapshot {
        is_summary: bool,
        raw_json: String,
    },
    HostStatusSnapshot {
        raw_json: String,
    },
    BotRosterSnapshot {
        machine_id: Option<String>,
        bots: Vec<ParsedShellCard>,
        raw_json: String,
    },
    BotChanged {
        machine_id: Option<String>,
        bot: ParsedShellCard,
        archived: bool,
    },
    BotRemoved {
        machine_id: Option<String>,
        bot_id: String,
    },
    UsageSnapshot {
        raw_json: String,
    },
    SettingsSnapshot {
        machine_id: Option<String>,
        raw_json: String,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream_kind: Option<String>,
        #[serde(default)]
        replace: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine_node_id: Option<String>,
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
        error_code: Option<String>,
        error_message: Option<String>,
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
                stream_kind,
                machine_node_id,
                ..
            } => environment_id
                .len()
                .saturating_add(thread_id.len())
                .saturating_add(item_id.len())
                .saturating_add(text.len())
                .saturating_add(stream_kind.as_ref().map_or(0, String::len))
                .saturating_add(machine_node_id.as_ref().map_or(0, String::len)),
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
                error_code,
                error_message,
                ..
            } => environment_id
                .len()
                .saturating_add(request_id.len())
                .saturating_add(method.len())
                .saturating_add(result_json.as_ref().map_or(0, String::len))
                .saturating_add(error_code.as_ref().map_or(0, String::len))
                .saturating_add(error_message.as_ref().map_or(0, String::len)),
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

/// Persistence directive for `shell-store.sqlite` (`shell_cards` + `kv_entries`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellPersistAction {
    /// Atomically replace cards of `kind_filter` in `environment_id` only, preserving all other
    /// offline environments and other card kinds.
    SyncEnvironmentCards {
        environment_id: String,
        kind_filter: Option<String>,
        cards: Vec<ParsedShellCard>,
    },
    /// Upsert one or more shell cards.
    UpsertCards { cards: Vec<ParsedShellCard> },
    /// Delete a single shell card by `(environment_id, thread_id)`.
    DeleteCard {
        environment_id: String,
        thread_id: String,
    },
    /// Persist a per-environment shell snapshot JSON payload into `shell-store.sqlite` `kv_entries`.
    PutKv {
        namespace: String,
        key: String,
        value: String,
        updated_at_ms: i64,
    },
}

/// Deterministic routing output returned by [`super::NativeClientRuntime::process_parsed_frame`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineDecision {
    pub is_visible_thread: bool,
    pub suppressed_offscreen: bool,
    pub thread_meta: Option<PipelineThreadMeta>,
    /// True when Workspace & Priority Inbox metadata should be synchronized for `thread_meta`
    /// (throttled on offscreen `TextAppend` frames to prevent 21-machine wake storms).
    pub sync_thread_metadata: bool,
    /// Present when `proposed_plan` / `item.completed(proposed_plan)` updates actionable plan state.
    pub has_actionable_proposed_plan: Option<bool>,
    pub visible_delta: Option<VisibleDeltaEmit>,
    pub outbox_ack_client_request_id: Option<String>,
    pub persist_delta_text: Option<PersistDeltaDirective>,
    pub stream_actions: Vec<StreamLifecycleAction>,
    pub shell_persist_actions: Vec<ShellPersistAction>,
}

impl PipelineDecision {
    pub fn empty() -> Self {
        Self {
            is_visible_thread: false,
            suppressed_offscreen: false,
            thread_meta: None,
            sync_thread_metadata: false,
            has_actionable_proposed_plan: None,
            visible_delta: None,
            outbox_ack_client_request_id: None,
            persist_delta_text: None,
            stream_actions: Vec::new(),
            shell_persist_actions: Vec::new(),
        }
    }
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
    pub machine_node_id: Option<String>,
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
