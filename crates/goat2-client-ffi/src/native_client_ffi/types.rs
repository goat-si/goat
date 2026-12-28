//! Flat, sync-only UniFFI records, enums, errors, and wake listener for `NativeClientHandle`.

use goat2_client_core::pipeline::{PipelineChange, PipelineChangeBatch};

use crate::cache::{
    CachePhase, CacheQuiesceReport, ConversationCacheConfig, default_conversation_cache_config,
};
use crate::cache_shell_ffi::{CacheShellConfig, default_cache_shell_config};
use crate::pen_transport_ffi::{PenPathKind, PenTransportConfig, default_pen_transport_config};
use crate::records::EngineConfig;
use crate::shell_store_ffi::FfiCardQueryCursor;

const SAFE_LISTENER_FAILURE_REASON: &str = "native client wake listener callback failed";

/// Errors returned across UniFFI by [`super::NativeClientHandle`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiNativeClientError {
    #[error("invalid native client config: {reason}")]
    InvalidConfig { reason: String },
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("a native wake listener is already subscribed")]
    ListenerAlreadySubscribed,
    #[error("subsystem `{subsystem}` failed: {reason}")]
    SubsystemFailed { subsystem: String, reason: String },
    #[error("native client state lock was poisoned; rebuild the handle and resync")]
    Poisoned,
    #[error("internal native client error: {reason}")]
    Internal { reason: String },
}

/// Error returned by a foreign [`NativeClientWakeListener`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiNativeListenerError {
    #[error("native wake listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiNativeListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: SAFE_LISTENER_FAILURE_REASON.to_owned(),
        }
    }
}

/// Coalesced wake-up signal delivered at most once per drain cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeWakeSignal {
    pub revision: u64,
    pub pending_changes: u64,
}

/// Single unified foreign wake listener implemented by SwiftUI or Jetpack Compose.
///
/// Always invoked with ZERO Rust locks held; schedule `drain_changes(0)` serially until `!has_more`.
#[uniffi::export(with_foreign)]
pub trait NativeClientWakeListener: Send + Sync {
    fn on_native_changes_available(
        &self,
        signal: FfiNativeWakeSignal,
    ) -> Result<(), FfiNativeListenerError>;
}

/// Lock-free FFI boundary telemetry snapshot proving zero-ping-pong pipeline efficiency.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoundaryMetrics {
    pub rust_internal_events_total: u64,
    pub ffi_calls_total: u64,
    pub ffi_bytes_out_total: u64,
    pub wake_signals_total: u64,
    pub coalesced_batches_total: u64,
    pub offscreen_suppressed_events_total: u64,
}

/// Construction configuration for [`super::NativeClientHandle`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeClientConfig {
    /// Absolute path to `conversations.sqlite`.
    pub conversations_db_path: String,
    /// Optional explicit path to sibling `shell-store.sqlite`; derived next to
    /// `conversations_db_path` via `SiblingStoreLayout` when `None`.
    pub shell_store_path: Option<String>,
    pub engine: EngineConfig,
    pub conversation_cache: ConversationCacheConfig,
    pub shell_cache: CacheShellConfig,
    pub pen_transport: PenTransportConfig,
    /// Optional path to the persistent Pen direct-hint cache file (`goat-pen-direct-addrs.json`).
    /// When provided (or set on `pen_transport.direct_hints_path`), `NativeClientHandle` opens the
    /// shared `PenDirectHintCache` and wires it into both Pen transport and HTTP media.
    #[uniffi(default = None)]
    pub direct_hints_path: Option<String>,
    /// Opt-in default for offering SchemaBinary (`GSB1`, `codec.schema_binary/1` +
    /// `flow.credit_window/1`) alongside `client_ws.zstd/1` on non-speech sockets opened via
    /// `open_managed_socket`. Defaults to `false` for backward compatibility.
    #[uniffi(default = false)]
    pub include_schema_binary: bool,
    /// A `cards_reset` of a host with `zero_idle_bootstrap/1` leaves the saved threads of its machine, unless the machine
    /// left. Only for an app that removes the ones that the answer and the pages did not have, with a `card_removed` of
    /// its own. Defaults to `false`: a reset clears them, as it always does for an older host.
    #[uniffi(default = false)]
    pub keep_saved_cards_on_reset: bool,
}

/// Controls which non-ping inbound frames are forwarded to a [`ManagedSocketListener`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiManagedPassthroughMode {
    /// Zero frame passthrough callbacks; listener receives only `on_open` and `on_close`.
    #[default]
    None,
    /// Forward only frames not consumed by the Rust pipeline (e.g. `phone_hello`, `phone_alert`,
    /// `transport_negotiated`, `appearance_updated`, `live_view_control_changed`).
    UnhandledOnly,
    /// Forward every non-ping frame after Rust ingestion (transitional migration aid).
    AllNonPing,
}

/// Configuration for [`super::NativeClientHandle::open_managed_socket_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiManagedSocketOptions {
    /// Which inbound non-ping frames (if any) are forwarded to the optional [`ManagedSocketListener`].
    pub passthrough_mode: FfiManagedPassthroughMode,
    /// Offer SchemaBinary (`GSB1`) alongside `client_ws.zstd/1` on non-speech sockets.
    /// Defaults to `false` for backward compatibility; set `true` to opt into `GSB1`.
    #[uniffi(default = false)]
    pub include_schema_binary: bool,
    /// Automatically reply `{"type":"pong","at":...}` inline inside Rust on host `ping` frames
    /// without crossing FFI. Defaults to `true`.
    #[uniffi(default = true)]
    pub auto_reply_ping: bool,
}

/// Default managed socket options (`passthrough_mode = None`, `include_schema_binary = false`,
/// `auto_reply_ping = true`).
#[uniffi::export]
pub fn default_managed_socket_options() -> FfiManagedSocketOptions {
    FfiManagedSocketOptions {
        passthrough_mode: FfiManagedPassthroughMode::None,
        include_schema_binary: false,
        auto_reply_ping: true,
    }
}

/// Open lifecycle event delivered to [`ManagedSocketListener::on_open`] with winning Pen path.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiManagedSocketOpenEvent {
    pub environment_id: String,
    pub socket_id: String,
    pub generation: u64,
    pub attachment_epoch: u64,
    pub path: PenPathKind,
}

/// Close lifecycle event delivered to [`ManagedSocketListener::on_close`] preserving Noise
/// `refusal_reason` and close diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiManagedSocketCloseEvent {
    pub environment_id: String,
    pub socket_id: String,
    pub generation: u64,
    pub attachment_epoch: u64,
    pub code: u16,
    pub reason: String,
    pub clean: bool,
    pub refusal_reason: Option<String>,
    pub error: Option<String>,
}

/// Inbound frame forwarded to [`ManagedSocketListener::on_passthrough_frame`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiManagedPassthroughFrame {
    pub environment_id: String,
    pub socket_id: String,
    pub generation: u64,
    pub attachment_epoch: u64,
    pub frame_type: String,
    pub raw_json: String,
}

/// Snapshot of a managed Pen socket's last known open path and close/refusal diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiManagedSocketInfo {
    pub environment_id: String,
    pub socket_id: String,
    pub generation: u64,
    pub attachment_epoch: u64,
    pub connected: bool,
    pub path: PenPathKind,
    pub close_code: Option<u16>,
    pub close_reason: Option<String>,
    pub clean: Option<bool>,
    pub refusal_reason: Option<String>,
    pub error: Option<String>,
    #[uniffi(default = false)]
    pub include_schema_binary: bool,
}

/// Ergonomic indexed query over SQLite v3 `shell_cards` via `NativeClientHandle::query_root_cards_page`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRootCardsPageQuery {
    #[uniffi(default = None)]
    pub environment_id: Option<String>,
    #[uniffi(default = None)]
    pub project_key: Option<String>,
    #[uniffi(default = None)]
    pub parent_thread_id: Option<String>,
    #[uniffi(default = None)]
    pub launcher_key: Option<String>,
    #[uniffi(default = None)]
    pub root_only: Option<bool>,
    #[uniffi(default = None)]
    pub priority_only: Option<bool>,
    #[uniffi(default = None)]
    pub needs_you: Option<bool>,
    #[uniffi(default = None)]
    pub running: Option<bool>,
    #[uniffi(default = None)]
    pub archived: Option<bool>,
    #[uniffi(default = None)]
    pub search: Option<String>,
    #[uniffi(default = None)]
    pub cursor: Option<FfiCardQueryCursor>,
    #[uniffi(default = 60)]
    pub limit: u32,
}

impl Default for FfiRootCardsPageQuery {
    fn default() -> Self {
        Self {
            environment_id: None,
            project_key: None,
            parent_thread_id: None,
            launcher_key: None,
            root_only: Some(true),
            priority_only: None,
            needs_you: None,
            running: None,
            archived: Some(false),
            search: None,
            cursor: None,
            limit: 60,
        }
    }
}

/// Default root-cards query (`root_only = Some(true)`, `archived = Some(false)`, `limit = 60`).
#[uniffi::export]
pub fn default_root_cards_page_query() -> FfiRootCardsPageQuery {
    FfiRootCardsPageQuery::default()
}

/// Optional foreign lifecycle & passthrough callback for `open_managed_socket_with_options`.
///
/// Always invoked unlocked inside `catch_unwind`; keep callbacks short and non-blocking.
#[uniffi::export(with_foreign)]
pub trait ManagedSocketListener: Send + Sync {
    fn on_open(&self, event: FfiManagedSocketOpenEvent) -> Result<(), FfiNativeListenerError>;
    fn on_close(&self, event: FfiManagedSocketCloseEvent) -> Result<(), FfiNativeListenerError>;
    fn on_passthrough_frame(
        &self,
        frame: FfiManagedPassthroughFrame,
    ) -> Result<(), FfiNativeListenerError>;
}

/// Translate a logical M1-H2 domain RPC method onto the exact `goat2-contracts::ClientFrame` tag.
#[uniffi::export]
pub fn canonical_host_ws_method(method: String) -> String {
    goat2_client_core::pipeline::canonical_host_ws_method(&method).to_owned()
}

/// Default configuration for [`super::NativeClientHandle`].
#[uniffi::export]
pub fn default_native_client_config(conversations_db_path: String) -> FfiNativeClientConfig {
    FfiNativeClientConfig {
        conversations_db_path,
        shell_store_path: None,
        engine: EngineConfig::default(),
        conversation_cache: default_conversation_cache_config(),
        shell_cache: default_cache_shell_config(),
        pen_transport: default_pen_transport_config(),
        direct_hints_path: None,
        include_schema_binary: false,
        keep_saved_cards_on_reset: false,
    }
}

/// Unified pull-drain change emitted across FFI from the Megazord Rust pipeline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNativeClientChange {
    VisibleThreadDelta {
        environment_id: String,
        thread_id: String,
        item_id: String,
        offset_utf16: u64,
        text: String,
        is_final: bool,
        revision: u64,
        stream_kind: Option<String>,
        replace: bool,
        machine_node_id: Option<String>,
    },
    InboxSummaryUpdated {
        needs_you_count: u32,
        running_count: u32,
        unread_done_count: u32,
        total_unread_count: u32,
        revision: u64,
    },
    WorkspaceInvalidated {
        environment_id: String,
        revision: u64,
    },
    SocketStateChanged {
        environment_id: String,
        socket_id: String,
        connected: bool,
        attachment_epoch: u64,
        close_code: Option<u16>,
        revision: u64,
    },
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
    RpcProgressReceived {
        environment_id: String,
        request_id: String,
        method: String,
        frame_type: String,
        revision: u64,
    },
    OutboxDelivered {
        client_request_id: String,
        revision: u64,
    },
    ResyncRequested {
        sub_id: String,
        thread_id: String,
        item_id: String,
        revision: u64,
    },
}

impl From<PipelineChange> for FfiNativeClientChange {
    fn from(change: PipelineChange) -> Self {
        match change {
            PipelineChange::VisibleThreadDelta {
                environment_id,
                thread_id,
                item_id,
                offset_utf16,
                text,
                is_final,
                revision,
                stream_kind,
                replace,
                machine_node_id,
            } => Self::VisibleThreadDelta {
                environment_id,
                thread_id,
                item_id,
                offset_utf16,
                text,
                is_final,
                revision,
                stream_kind,
                replace,
                machine_node_id,
            },
            PipelineChange::InboxSummaryUpdated {
                needs_you_count,
                running_count,
                unread_done_count,
                total_unread_count,
                revision,
            } => Self::InboxSummaryUpdated {
                needs_you_count,
                running_count,
                unread_done_count,
                total_unread_count,
                revision,
            },
            PipelineChange::WorkspaceInvalidated {
                environment_id,
                revision,
            } => Self::WorkspaceInvalidated {
                environment_id,
                revision,
            },
            PipelineChange::SocketStateChanged {
                environment_id,
                socket_id,
                connected,
                attachment_epoch,
                close_code,
                revision,
            } => Self::SocketStateChanged {
                environment_id,
                socket_id,
                connected,
                attachment_epoch,
                close_code,
                revision,
            },
            PipelineChange::RpcResponseReceived {
                environment_id,
                request_id,
                method,
                ok,
                result_json,
                error_code,
                error_message,
                revision,
            } => Self::RpcResponseReceived {
                environment_id,
                request_id,
                method,
                ok,
                result_json,
                error_code,
                error_message,
                revision,
            },
            PipelineChange::RpcProgressReceived {
                environment_id,
                request_id,
                method,
                frame_type,
                revision,
            } => Self::RpcProgressReceived {
                environment_id,
                request_id,
                method,
                frame_type,
                revision,
            },
            PipelineChange::OutboxDelivered {
                client_request_id,
                revision,
            } => Self::OutboxDelivered {
                client_request_id,
                revision,
            },
            PipelineChange::ResyncRequested {
                sub_id,
                thread_id,
                item_id,
                revision,
            } => Self::ResyncRequested {
                sub_id,
                thread_id,
                item_id,
                revision,
            },
        }
    }
}

/// Byte-budgeted batch returned by [`super::NativeClientHandle::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeChangeBatch {
    pub revision: u64,
    pub changes: Vec<FfiNativeClientChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

impl From<PipelineChangeBatch> for FfiNativeChangeBatch {
    fn from(batch: PipelineChangeBatch) -> Self {
        Self {
            revision: batch.revision,
            changes: batch.changes.into_iter().map(Into::into).collect(),
            has_more: batch.has_more,
            approx_bytes: batch.approx_bytes,
        }
    }
}

/// Summary of one raw host frame processed inside the Rust pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeIngestOutcome {
    pub rust_internal_consumed: bool,
    pub is_visible_thread: bool,
    pub suppressed_offscreen: bool,
    pub wake_queued: bool,
}

/// Coordinated non-quiescing lifecycle transition report (`will_resign_active`, `resume_writes`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeLifecycleReport {
    pub lifecycle_generation: u64,
    pub conversations_phase: CachePhase,
    pub shell_store_phase: CachePhase,
}

/// Coordinated dual-SQLite `0xdead10cc` quiesce report covering BOTH `conversations.sqlite`
/// and sibling `shell-store.sqlite`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeQuiesceReport {
    pub conversations: CacheQuiesceReport,
    pub shell_store: CacheQuiesceReport,
    pub total_open_connections_after: u32,
    pub total_active_transactions_after: u32,
    pub safe_to_suspend: bool,
}

/// Coordinated memory-pressure trim report across engine, sessions, markdown, and both SQLite caches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeTrimReport {
    pub engine_scopes: u64,
    pub evicted_sessions: u32,
    pub evicted_markdown_sessions: u32,
    pub conversations_trimmed: bool,
    pub shell_store_closed_readers: u32,
}
