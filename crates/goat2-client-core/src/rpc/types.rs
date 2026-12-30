//! Shared data types, wire protocol mode, limits, and error taxonomy for Host WS RPC (`M1-B`).

use crate::contracts::{CoreContractError, RpcErrorPayload, RpcResponseEnvelope};
use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

/// JSON-RPC protocol version emitted and validated when `RpcWireProtocol::JsonRpc2` is selected.
pub const JSONRPC_VERSION: &str = "2.0";

pub const DEFAULT_RPC_TIMEOUT_MS: u64 = 30_000;

pub const MAX_RPC_TIMEOUT_MS: u64 = 300_000;

pub const WS_CLOSE_REVOKED: u16 = 4401;

/// Default maximum inbound/outbound frame size in bytes (8 MiB, matching host wire cap).
pub const MAX_RPC_FRAME_BYTES: usize = 8 * 1024 * 1024;

pub const DEFAULT_MAX_PENDING_REQUESTS: usize = 1024;

pub const DEFAULT_MAX_PENDING_PER_ENV: usize = 128;

fn default_max_pending_per_env() -> usize {
    DEFAULT_MAX_PENDING_PER_ENV
}

pub const DEFAULT_MAX_ACTIVE_SUBSCRIPTIONS: usize = 512;

pub const MAX_RPC_IDENTIFIER_BYTES: usize = 256;

pub const MAX_RPC_CURSOR_BYTES: usize = 64 * 1024;

/// Wire protocol spoken by a multiplexer instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcWireProtocol {
    #[default]
    HostWs,
    JsonRpc2,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamTopic {
    pub environment_id: String,
    pub topic: String,
    pub cursor: Option<String>,
}

/// Both `Display` and `Debug` redact untrusted host error messages and `data_json` so sensitive
/// payloads never leak into diagnostic logs.
#[derive(Clone, PartialEq, Eq, Error)]
pub enum RpcError {
    #[error("invalid RPC request `{field}`: {reason}")]
    InvalidRequest { field: String, reason: String },
    #[error("RPC request `{request_id}` timed out after {timeout_ms} ms")]
    Timeout { request_id: String, timeout_ms: u64 },
    #[error("RPC request `{request_id}` was cancelled")]
    Cancelled { request_id: String },
    #[error("host rejected RPC `{method}` (code {})", payload.code)]
    HostError {
        method: String,
        payload: RpcErrorPayload,
    },
    #[error("session for `{environment_id}` closed with revocation code {WS_CLOSE_REVOKED}")]
    Revoked { environment_id: String },
    #[error("no active matching socket attached for `{environment_id}`")]
    SocketNotAttached { environment_id: String },
    #[error("RPC frame of {bytes} bytes exceeds limit of {limit} bytes")]
    PayloadTooLarge { bytes: u64, limit: u64 },
    #[error("malformed RPC frame: {reason}")]
    MalformedFrame { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}

impl fmt::Debug for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest { field, reason } => f
                .debug_struct("InvalidRequest")
                .field("field", field)
                .field("reason", reason)
                .finish(),
            Self::Timeout {
                request_id,
                timeout_ms,
            } => f
                .debug_struct("Timeout")
                .field("request_id", request_id)
                .field("timeout_ms", timeout_ms)
                .finish(),
            Self::Cancelled { request_id } => f
                .debug_struct("Cancelled")
                .field("request_id", request_id)
                .finish(),
            Self::HostError { method, payload } => f
                .debug_struct("HostError")
                .field("method", method)
                .field("code", &payload.code)
                .field("message", &"[REDACTED]")
                .field("has_data_json", &payload.data_json.is_some())
                .finish(),
            Self::Revoked { environment_id } => f
                .debug_struct("Revoked")
                .field("environment_id", environment_id)
                .finish(),
            Self::SocketNotAttached { environment_id } => f
                .debug_struct("SocketNotAttached")
                .field("environment_id", environment_id)
                .finish(),
            Self::PayloadTooLarge { bytes, limit } => f
                .debug_struct("PayloadTooLarge")
                .field("bytes", bytes)
                .field("limit", limit)
                .finish(),
            Self::MalformedFrame { reason } => f
                .debug_struct("MalformedFrame")
                .field("reason", reason)
                .finish(),
            Self::Contract(err) => f.debug_tuple("Contract").field(err).finish(),
        }
    }
}

/// Bounded configuration for [`crate::rpc::RpcMultiplexer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcSessionConfig {
    pub wire_protocol: RpcWireProtocol,
    pub max_frame_bytes: usize,
    pub max_pending_requests: usize,
    #[serde(default = "default_max_pending_per_env")]
    pub max_pending_per_env: usize,
    pub max_active_subscriptions: usize,
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
}

impl Default for RpcSessionConfig {
    fn default() -> Self {
        Self {
            wire_protocol: RpcWireProtocol::HostWs,
            max_frame_bytes: MAX_RPC_FRAME_BYTES,
            max_pending_requests: DEFAULT_MAX_PENDING_REQUESTS,
            max_pending_per_env: DEFAULT_MAX_PENDING_PER_ENV,
            max_active_subscriptions: DEFAULT_MAX_ACTIVE_SUBSCRIPTIONS,
            default_timeout_ms: DEFAULT_RPC_TIMEOUT_MS,
            max_timeout_ms: MAX_RPC_TIMEOUT_MS,
        }
    }
}

impl RpcSessionConfig {
    /// Validate configuration invariants, failing closed on zero or out-of-range caps.
    pub fn validate(&self) -> Result<(), RpcError> {
        if self.max_frame_bytes == 0 || self.max_frame_bytes > MAX_RPC_FRAME_BYTES {
            return Err(RpcError::InvalidRequest {
                field: "max_frame_bytes".into(),
                reason: format!("must be in 1..={MAX_RPC_FRAME_BYTES}"),
            });
        }
        if self.max_pending_requests == 0 {
            return Err(RpcError::InvalidRequest {
                field: "max_pending_requests".into(),
                reason: "must be greater than 0".into(),
            });
        }
        if self.max_pending_per_env == 0 {
            return Err(RpcError::InvalidRequest {
                field: "max_pending_per_env".into(),
                reason: "must be greater than 0".into(),
            });
        }
        if self.max_active_subscriptions == 0 {
            return Err(RpcError::InvalidRequest {
                field: "max_active_subscriptions".into(),
                reason: "must be greater than 0".into(),
            });
        }
        if self.max_timeout_ms == 0 || self.max_timeout_ms > MAX_RPC_TIMEOUT_MS {
            return Err(RpcError::InvalidRequest {
                field: "max_timeout_ms".into(),
                reason: format!("must be in 1..={MAX_RPC_TIMEOUT_MS}"),
            });
        }
        if self.default_timeout_ms == 0 || self.default_timeout_ms > self.max_timeout_ms {
            return Err(RpcError::InvalidRequest {
                field: "default_timeout_ms".into(),
                reason: format!("must be in 1..={}", self.max_timeout_ms),
            });
        }
        Ok(())
    }
}

/// Serialized wire frame produced by the multiplexer for transmission over a fenced socket.
/// `Debug` redacts `payload_json` so application payloads never leak into logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcOutboundFrame {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub request_id: Option<String>,
    pub client_request_id: Option<String>,
    pub subscription_id: Option<String>,
    pub payload_json: String,
}

impl fmt::Debug for RpcOutboundFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcOutboundFrame")
            .field("environment_id", &self.environment_id)
            .field("socket_id", &self.socket_id)
            .field("attachment_epoch", &self.attachment_epoch)
            .field("request_id", &self.request_id)
            .field("client_request_id", &self.client_request_id)
            .field("subscription_id", &self.subscription_id)
            .field("payload_json", &"[REDACTED]")
            .finish()
    }
}

/// `Debug` redacts payload/result/error bodies so application payloads never leak into logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RpcInboundEvent {
    Response {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        method: String,
        envelope: RpcResponseEnvelope,
    },
    RequestProgress {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        request_id: String,
        method: String,
        frame_type: String,
        payload_json: String,
    },
    SubscriptionEvent {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        subscription_id: String,
        scope_id: String,
        frame_type: String,
        topic: StreamTopic,
        payload_json: String,
    },
    HostNotification {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        method: String,
        params_json: String,
    },
    IgnoredStaleSocket {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
    },
    IgnoredUnknownId {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        id: String,
    },
}

impl fmt::Debug for RpcInboundEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Response {
                environment_id,
                socket_id,
                attachment_epoch,
                method,
                envelope,
            } => f
                .debug_struct("Response")
                .field("environment_id", environment_id)
                .field("socket_id", socket_id)
                .field("attachment_epoch", attachment_epoch)
                .field("method", method)
                .field("request_id", &envelope.request_id)
                .field("has_result", &envelope.result_json.is_some())
                .field("error_code", &envelope.error.as_ref().map(|e| e.code))
                .finish(),
            Self::RequestProgress {
                environment_id,
                socket_id,
                attachment_epoch,
                request_id,
                method,
                frame_type,
                ..
            } => f
                .debug_struct("RequestProgress")
                .field("environment_id", environment_id)
                .field("socket_id", socket_id)
                .field("attachment_epoch", attachment_epoch)
                .field("request_id", request_id)
                .field("method", method)
                .field("frame_type", frame_type)
                .field("payload_json", &"[REDACTED]")
                .finish(),
            Self::SubscriptionEvent {
                environment_id,
                socket_id,
                attachment_epoch,
                subscription_id,
                scope_id,
                frame_type,
                topic,
                ..
            } => f
                .debug_struct("SubscriptionEvent")
                .field("environment_id", environment_id)
                .field("socket_id", socket_id)
                .field("attachment_epoch", attachment_epoch)
                .field("subscription_id", subscription_id)
                .field("scope_id", scope_id)
                .field("frame_type", frame_type)
                .field("topic", topic)
                .field("payload_json", &"[REDACTED]")
                .finish(),
            Self::HostNotification {
                environment_id,
                socket_id,
                attachment_epoch,
                method,
                ..
            } => f
                .debug_struct("HostNotification")
                .field("environment_id", environment_id)
                .field("socket_id", socket_id)
                .field("attachment_epoch", attachment_epoch)
                .field("method", method)
                .field("params_json", &"[REDACTED]")
                .finish(),
            Self::IgnoredStaleSocket {
                environment_id,
                socket_id,
                attachment_epoch,
            } => f
                .debug_struct("IgnoredStaleSocket")
                .field("environment_id", environment_id)
                .field("socket_id", socket_id)
                .field("attachment_epoch", attachment_epoch)
                .finish(),
            Self::IgnoredUnknownId {
                environment_id,
                socket_id,
                attachment_epoch,
                id,
            } => f
                .debug_struct("IgnoredUnknownId")
                .field("environment_id", environment_id)
                .field("socket_id", socket_id)
                .field("attachment_epoch", attachment_epoch)
                .field("id", id)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcFailedRequest {
    pub request_id: String,
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub method: String,
    pub error: RpcError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcCloseReport {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub was_active: bool,
    pub revoked: bool,
    pub failed_requests: Vec<RpcFailedRequest>,
    pub removed_subscription_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcAttachOutcome {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub previous_socket: Option<RpcCloseReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcSessionSnapshot {
    pub attached_sockets: Vec<RpcAttachedSocket>,
    pub pending_request_count: u64,
    pub active_subscription_count: u64,
    pub revoked_environments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcAttachedSocket {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
}
