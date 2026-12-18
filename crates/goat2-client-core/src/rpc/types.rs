//! Shared data types, limits, and error taxonomy for Host WS JSON-RPC (`M1-B`).

use crate::contracts::{CoreContractError, RpcErrorPayload, RpcResponseEnvelope};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// JSON-RPC protocol version emitted and validated on host frames.
pub const JSONRPC_VERSION: &str = "2.0";

/// Default host JSON-RPC request timeout in milliseconds.
pub const DEFAULT_RPC_TIMEOUT_MS: u64 = 30_000;

/// Upper bound on any single host JSON-RPC request timeout in milliseconds.
pub const MAX_RPC_TIMEOUT_MS: u64 = 300_000;

/// WebSocket close code emitted by the host when client credentials are revoked.
pub const WS_CLOSE_REVOKED: u16 = 4401;

/// Default maximum inbound/outbound JSON-RPC frame size in bytes (8 MiB, matching host wire cap).
pub const MAX_RPC_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Default maximum number of concurrent in-flight JSON-RPC requests tracked by one multiplexer.
pub const DEFAULT_MAX_PENDING_REQUESTS: usize = 256;

/// Default maximum number of active stream subscriptions tracked by one multiplexer.
pub const DEFAULT_MAX_ACTIVE_SUBSCRIPTIONS: usize = 512;

/// Maximum UTF-8 byte length for logical identifiers (`environment_id`, `socket_id`, `method`, `scope_id`, `topic`).
pub const MAX_RPC_IDENTIFIER_BYTES: usize = 256;

/// Maximum UTF-8 byte length for a stream cursor token.
pub const MAX_RPC_CURSOR_BYTES: usize = 512;

/// Logical stream subscription topic routed over a host WebSocket session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamTopic {
    pub environment_id: String,
    pub topic: String,
    pub cursor: Option<String>,
}

/// Typed error surface for `M1-B` host JSON-RPC operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RpcError {
    #[error("invalid RPC request `{field}`: {reason}")]
    InvalidRequest { field: String, reason: String },
    #[error("RPC request `{request_id}` timed out after {timeout_ms} ms")]
    Timeout { request_id: String, timeout_ms: u64 },
    #[error("RPC request `{request_id}` was cancelled")]
    Cancelled { request_id: String },
    #[error("host rejected RPC `{method}` ({}): {}", payload.code, payload.message)]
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

/// Bounded configuration for [`crate::rpc::RpcMultiplexer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcSessionConfig {
    pub max_frame_bytes: usize,
    pub max_pending_requests: usize,
    pub max_active_subscriptions: usize,
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
}

impl Default for RpcSessionConfig {
    fn default() -> Self {
        Self {
            max_frame_bytes: MAX_RPC_FRAME_BYTES,
            max_pending_requests: DEFAULT_MAX_PENDING_REQUESTS,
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

/// Serialized JSON-RPC frame produced by the multiplexer for transmission over a specific socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcOutboundFrame {
    pub environment_id: String,
    pub socket_id: String,
    pub request_id: Option<String>,
    pub subscription_id: Option<String>,
    pub payload_json: String,
}

/// Outcome of feeding one raw host WebSocket frame into [`crate::rpc::RpcMultiplexer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RpcInboundEvent {
    /// Settled response matching an in-flight request on the active socket.
    Response {
        environment_id: String,
        socket_id: String,
        method: String,
        envelope: RpcResponseEnvelope,
    },
    /// Stream event routed to an active, socket-fenced subscription.
    SubscriptionEvent {
        environment_id: String,
        socket_id: String,
        subscription_id: String,
        scope_id: String,
        topic: StreamTopic,
        payload_json: String,
    },
    /// Unsolicited host JSON-RPC notification on the active socket.
    HostNotification {
        environment_id: String,
        socket_id: String,
        method: String,
        params_json: String,
    },
    /// Frame belonged to a detached, superseded, or mismatched `socket_id` and was dropped.
    IgnoredStaleSocket {
        environment_id: String,
        socket_id: String,
    },
    /// Frame referenced an unknown, already-settled, or unsubscribed correlation/subscription ID.
    IgnoredUnknownId {
        environment_id: String,
        socket_id: String,
        id: String,
    },
}

/// Record describing an in-flight request that failed locally (timeout, cancellation, teardown, or revocation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcFailedRequest {
    pub request_id: String,
    pub environment_id: String,
    pub socket_id: String,
    pub method: String,
    pub error: RpcError,
}

/// Summary of state cleaned up when a socket detaches or closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcCloseReport {
    pub environment_id: String,
    pub socket_id: String,
    pub was_active: bool,
    pub revoked: bool,
    pub failed_requests: Vec<RpcFailedRequest>,
    pub removed_subscription_ids: Vec<String>,
}

/// Deterministic point-in-time snapshot of multiplexer attachments and resource counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcSessionSnapshot {
    pub attached_sockets: Vec<RpcAttachedSocket>,
    pub pending_request_count: u64,
    pub active_subscription_count: u64,
    pub revoked_environments: Vec<String>,
}

/// One active `environment_id -> socket_id` 1:1 fence binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcAttachedSocket {
    pub environment_id: String,
    pub socket_id: String,
}
