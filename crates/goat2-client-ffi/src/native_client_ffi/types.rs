//! Flat, sync-only UniFFI records, enums, errors, and wake listener for `NativeClientHandle`.

use goat2_client_core::pipeline::{PipelineChange, PipelineChangeBatch};

use crate::cache::{
    CachePhase, CacheQuiesceReport, ConversationCacheConfig, default_conversation_cache_config,
};
use crate::cache_shell_ffi::{CacheShellConfig, default_cache_shell_config};
use crate::pen_transport_ffi::{PenTransportConfig, default_pen_transport_config};
use crate::records::EngineConfig;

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
