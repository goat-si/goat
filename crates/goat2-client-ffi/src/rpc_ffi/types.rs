//! UniFFI record, enum, and fixed-reason error types for `HostRpcClientHandle` (`M1-B`).

use goat2_client_core::contracts::{
    CoreContractError, RpcErrorPayload, RpcRequestSpec, RpcResponseEnvelope,
};
use goat2_client_core::rpc::{
    RpcAttachedSocket, RpcCloseReport, RpcError, RpcFailedRequest, RpcInboundEvent,
    RpcOutboundFrame, RpcSessionConfig, RpcSessionSnapshot, StreamTopic,
};

const SAFE_INVALID_REQUEST: &str = "invalid RPC request parameters";
const SAFE_MALFORMED_FRAME: &str = "malformed host RPC frame";
const SAFE_CONFLICT: &str = "RPC session state conflict";
const SAFE_INTERNAL: &str = "internal RPC multiplexer error";

/// Panic-safe, redacted UniFFI error taxonomy for Host WS JSON-RPC operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiRpcError {
    #[error("invalid RPC request: {reason}")]
    InvalidRequest { reason: String },
    #[error("RPC request `{request_id}` timed out after {timeout_ms} ms")]
    Timeout { request_id: String, timeout_ms: u64 },
    #[error("RPC request `{request_id}` was cancelled")]
    Cancelled { request_id: String },
    #[error("host rejected RPC `{method}` (code {code})")]
    HostError {
        method: String,
        code: i64,
        message: String,
        data_json: Option<String>,
    },
    #[error("session for `{environment_id}` was revoked")]
    Revoked { environment_id: String },
    #[error("no active matching socket attached for `{environment_id}`")]
    SocketNotAttached { environment_id: String },
    #[error("RPC frame of {bytes} bytes exceeds limit of {limit} bytes")]
    PayloadTooLarge { bytes: u64, limit: u64 },
    #[error("malformed host RPC frame: {reason}")]
    MalformedFrame { reason: String },
    #[error("RPC capacity exceeded for {resource} (limit {limit})")]
    CapacityExceeded { resource: String, limit: u64 },
    #[error("RPC state conflict: {reason}")]
    Conflict { reason: String },
    #[error("internal RPC error: {reason}")]
    Internal { reason: String },
    #[error("internal panic poisoned the RPC client handle; rebuild it and reconnect")]
    Poisoned,
}

impl From<RpcError> for FfiRpcError {
    fn from(error: RpcError) -> Self {
        match error {
            RpcError::InvalidRequest { .. } => Self::InvalidRequest {
                reason: SAFE_INVALID_REQUEST.into(),
            },
            RpcError::Timeout {
                request_id,
                timeout_ms,
            } => Self::Timeout {
                request_id,
                timeout_ms,
            },
            RpcError::Cancelled { request_id } => Self::Cancelled { request_id },
            RpcError::HostError { method, payload } => Self::HostError {
                method,
                code: payload.code,
                message: payload.message,
                data_json: payload.data_json,
            },
            RpcError::Revoked { environment_id } => Self::Revoked { environment_id },
            RpcError::SocketNotAttached { environment_id } => {
                Self::SocketNotAttached { environment_id }
            }
            RpcError::PayloadTooLarge { bytes, limit } => Self::PayloadTooLarge { bytes, limit },
            RpcError::MalformedFrame { .. } => Self::MalformedFrame {
                reason: SAFE_MALFORMED_FRAME.into(),
            },
            RpcError::Contract(contract) => match contract {
                CoreContractError::CapacityExceeded { resource, limit } => {
                    Self::CapacityExceeded { resource, limit }
                }
                CoreContractError::Conflict { .. } => Self::Conflict {
                    reason: SAFE_CONFLICT.into(),
                },
                CoreContractError::Revoked { environment_id, .. } => {
                    Self::Revoked { environment_id }
                }
                CoreContractError::InvalidInput { .. }
                | CoreContractError::InvalidJson { .. }
                | CoreContractError::InvalidUrl { .. } => Self::InvalidRequest {
                    reason: SAFE_INVALID_REQUEST.into(),
                },
                CoreContractError::NotFound { .. }
                | CoreContractError::Unauthorized { .. }
                | CoreContractError::SecretStore(_)
                | CoreContractError::Transport { .. }
                | CoreContractError::Internal { .. } => Self::Internal {
                    reason: SAFE_INTERNAL.into(),
                },
            },
        }
    }
}

/// Bounded multiplexer configuration passed across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcSessionConfig {
    pub max_frame_bytes: u64,
    pub max_pending_requests: u32,
    pub max_active_subscriptions: u32,
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
}

impl From<RpcSessionConfig> for FfiRpcSessionConfig {
    fn from(cfg: RpcSessionConfig) -> Self {
        Self {
            max_frame_bytes: cfg.max_frame_bytes as u64,
            max_pending_requests: cfg.max_pending_requests as u32,
            max_active_subscriptions: cfg.max_active_subscriptions as u32,
            default_timeout_ms: cfg.default_timeout_ms,
            max_timeout_ms: cfg.max_timeout_ms,
        }
    }
}

impl TryFrom<FfiRpcSessionConfig> for RpcSessionConfig {
    type Error = FfiRpcError;

    fn try_from(cfg: FfiRpcSessionConfig) -> Result<Self, Self::Error> {
        let max_frame_bytes =
            usize::try_from(cfg.max_frame_bytes).map_err(|_| FfiRpcError::InvalidRequest {
                reason: SAFE_INVALID_REQUEST.into(),
            })?;
        let core = Self {
            max_frame_bytes,
            max_pending_requests: cfg.max_pending_requests as usize,
            max_active_subscriptions: cfg.max_active_subscriptions as usize,
            default_timeout_ms: cfg.default_timeout_ms,
            max_timeout_ms: cfg.max_timeout_ms,
        };
        core.validate().map_err(FfiRpcError::from)?;
        Ok(core)
    }
}

/// Typed host JSON-RPC request descriptor across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcRequestSpec {
    pub environment_id: String,
    pub method: String,
    pub params_json: String,
    pub timeout_ms: Option<u64>,
}

impl From<FfiRpcRequestSpec> for RpcRequestSpec {
    fn from(spec: FfiRpcRequestSpec) -> Self {
        Self {
            environment_id: spec.environment_id,
            method: spec.method,
            params_json: spec.params_json,
            timeout_ms: spec.timeout_ms,
        }
    }
}

/// Logical stream subscription topic across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStreamTopic {
    pub environment_id: String,
    pub topic: String,
    pub cursor: Option<String>,
}

impl From<FfiStreamTopic> for StreamTopic {
    fn from(topic: FfiStreamTopic) -> Self {
        Self {
            environment_id: topic.environment_id,
            topic: topic.topic,
            cursor: topic.cursor,
        }
    }
}

impl From<StreamTopic> for FfiStreamTopic {
    fn from(topic: StreamTopic) -> Self {
        Self {
            environment_id: topic.environment_id,
            topic: topic.topic,
            cursor: topic.cursor,
        }
    }
}

/// Serialized JSON-RPC frame produced for transmission on a fenced socket.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcOutboundFrame {
    pub environment_id: String,
    pub socket_id: String,
    pub request_id: Option<String>,
    pub subscription_id: Option<String>,
    pub payload_json: String,
}

impl From<RpcOutboundFrame> for FfiRpcOutboundFrame {
    fn from(frame: RpcOutboundFrame) -> Self {
        Self {
            environment_id: frame.environment_id,
            socket_id: frame.socket_id,
            request_id: frame.request_id,
            subscription_id: frame.subscription_id,
            payload_json: frame.payload_json,
        }
    }
}

/// Structured JSON-RPC error payload across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcErrorPayload {
    pub code: i64,
    pub message: String,
    pub data_json: Option<String>,
}

impl From<RpcErrorPayload> for FfiRpcErrorPayload {
    fn from(payload: RpcErrorPayload) -> Self {
        Self {
            code: payload.code,
            message: payload.message,
            data_json: payload.data_json,
        }
    }
}

/// Typed host JSON-RPC response envelope across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcResponseEnvelope {
    pub request_id: String,
    pub result_json: Option<String>,
    pub error: Option<FfiRpcErrorPayload>,
}

impl From<RpcResponseEnvelope> for FfiRpcResponseEnvelope {
    fn from(env: RpcResponseEnvelope) -> Self {
        Self {
            request_id: env.request_id,
            result_json: env.result_json,
            error: env.error.map(Into::into),
        }
    }
}

/// Outcome of feeding one raw inbound host WebSocket frame across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRpcInboundEvent {
    Response {
        environment_id: String,
        socket_id: String,
        method: String,
        envelope: FfiRpcResponseEnvelope,
    },
    SubscriptionEvent {
        environment_id: String,
        socket_id: String,
        subscription_id: String,
        scope_id: String,
        topic: FfiStreamTopic,
        payload_json: String,
    },
    HostNotification {
        environment_id: String,
        socket_id: String,
        method: String,
        params_json: String,
    },
    IgnoredStaleSocket {
        environment_id: String,
        socket_id: String,
    },
    IgnoredUnknownId {
        environment_id: String,
        socket_id: String,
        id: String,
    },
}

impl From<RpcInboundEvent> for FfiRpcInboundEvent {
    fn from(ev: RpcInboundEvent) -> Self {
        match ev {
            RpcInboundEvent::Response {
                environment_id,
                socket_id,
                method,
                envelope,
            } => Self::Response {
                environment_id,
                socket_id,
                method,
                envelope: envelope.into(),
            },
            RpcInboundEvent::SubscriptionEvent {
                environment_id,
                socket_id,
                subscription_id,
                scope_id,
                topic,
                payload_json,
            } => Self::SubscriptionEvent {
                environment_id,
                socket_id,
                subscription_id,
                scope_id,
                topic: topic.into(),
                payload_json,
            },
            RpcInboundEvent::HostNotification {
                environment_id,
                socket_id,
                method,
                params_json,
            } => Self::HostNotification {
                environment_id,
                socket_id,
                method,
                params_json,
            },
            RpcInboundEvent::IgnoredStaleSocket {
                environment_id,
                socket_id,
            } => Self::IgnoredStaleSocket {
                environment_id,
                socket_id,
            },
            RpcInboundEvent::IgnoredUnknownId {
                environment_id,
                socket_id,
                id,
            } => Self::IgnoredUnknownId {
                environment_id,
                socket_id,
                id,
            },
        }
    }
}

/// Locally failed in-flight request returned on timeout, cancel, or teardown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcFailedRequest {
    pub request_id: String,
    pub environment_id: String,
    pub socket_id: String,
    pub method: String,
    pub reason: String,
    pub is_revoked: bool,
    pub is_timeout: bool,
}

impl From<RpcFailedRequest> for FfiRpcFailedRequest {
    fn from(req: RpcFailedRequest) -> Self {
        let (reason, is_revoked, is_timeout) = match req.error {
            RpcError::Timeout { .. } => ("request timed out".to_owned(), false, true),
            RpcError::Revoked { .. } => ("session revoked".to_owned(), true, false),
            RpcError::Cancelled { .. } => ("request cancelled".to_owned(), false, false),
            _ => (SAFE_INTERNAL.to_owned(), false, false),
        };
        Self {
            request_id: req.request_id,
            environment_id: req.environment_id,
            socket_id: req.socket_id,
            method: req.method,
            reason,
            is_revoked,
            is_timeout,
        }
    }
}

/// Cleanup report emitted when a socket closes or is superseded.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcCloseReport {
    pub environment_id: String,
    pub socket_id: String,
    pub was_active: bool,
    pub revoked: bool,
    pub failed_requests: Vec<FfiRpcFailedRequest>,
    pub removed_subscription_ids: Vec<String>,
}

impl From<RpcCloseReport> for FfiRpcCloseReport {
    fn from(report: RpcCloseReport) -> Self {
        Self {
            environment_id: report.environment_id,
            socket_id: report.socket_id,
            was_active: report.was_active,
            revoked: report.revoked,
            failed_requests: report.failed_requests.into_iter().map(Into::into).collect(),
            removed_subscription_ids: report.removed_subscription_ids,
        }
    }
}

/// Active `environment_id -> socket_id` fence entry.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcAttachedSocket {
    pub environment_id: String,
    pub socket_id: String,
}

impl From<RpcAttachedSocket> for FfiRpcAttachedSocket {
    fn from(s: RpcAttachedSocket) -> Self {
        Self {
            environment_id: s.environment_id,
            socket_id: s.socket_id,
        }
    }
}

/// Point-in-time multiplexer state snapshot across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcSessionSnapshot {
    pub attached_sockets: Vec<FfiRpcAttachedSocket>,
    pub pending_request_count: u64,
    pub active_subscription_count: u64,
    pub revoked_environments: Vec<String>,
}

impl From<RpcSessionSnapshot> for FfiRpcSessionSnapshot {
    fn from(snap: RpcSessionSnapshot) -> Self {
        Self {
            attached_sockets: snap.attached_sockets.into_iter().map(Into::into).collect(),
            pending_request_count: snap.pending_request_count,
            active_subscription_count: snap.active_subscription_count,
            revoked_environments: snap.revoked_environments,
        }
    }
}
