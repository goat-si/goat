//! UniFFI record and enum types for `HostRpcClientHandle` (`M1-B`).

use crate::rpc_ffi::errors::{
    FfiRpcError, FfiRpcErrorPayload, SAFE_INTERNAL, SAFE_INVALID_REQUEST,
};
use goat2_client_core::contracts::{RpcRequestSpec, RpcResponseEnvelope};
use goat2_client_core::rpc::{
    RpcAttachOutcome, RpcAttachedSocket, RpcCloseReport, RpcError, RpcFailedRequest,
    RpcInboundEvent, RpcOutboundFrame, RpcSessionConfig, RpcSessionSnapshot, RpcWireProtocol,
    StreamTopic,
};
use std::fmt;

/// Wire protocol spoken by `HostRpcClientHandle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRpcWireProtocol {
    HostWs,
    JsonRpc2,
}

impl From<RpcWireProtocol> for FfiRpcWireProtocol {
    fn from(p: RpcWireProtocol) -> Self {
        match p {
            RpcWireProtocol::HostWs => Self::HostWs,
            RpcWireProtocol::JsonRpc2 => Self::JsonRpc2,
        }
    }
}

impl From<FfiRpcWireProtocol> for RpcWireProtocol {
    fn from(p: FfiRpcWireProtocol) -> Self {
        match p {
            FfiRpcWireProtocol::HostWs => Self::HostWs,
            FfiRpcWireProtocol::JsonRpc2 => Self::JsonRpc2,
        }
    }
}

/// Bounded multiplexer configuration passed across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcSessionConfig {
    pub wire_protocol: FfiRpcWireProtocol,
    pub max_frame_bytes: u64,
    pub max_pending_requests: u32,
    pub max_pending_per_env: u32,
    pub max_active_subscriptions: u32,
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
}

impl From<RpcSessionConfig> for FfiRpcSessionConfig {
    fn from(cfg: RpcSessionConfig) -> Self {
        Self {
            wire_protocol: cfg.wire_protocol.into(),
            max_frame_bytes: cfg.max_frame_bytes as u64,
            max_pending_requests: cfg.max_pending_requests as u32,
            max_pending_per_env: cfg.max_pending_per_env as u32,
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
            wire_protocol: cfg.wire_protocol.into(),
            max_frame_bytes,
            max_pending_requests: cfg.max_pending_requests as usize,
            max_pending_per_env: cfg.max_pending_per_env as usize,
            max_active_subscriptions: cfg.max_active_subscriptions as usize,
            default_timeout_ms: cfg.default_timeout_ms,
            max_timeout_ms: cfg.max_timeout_ms,
        };
        core.validate().map_err(FfiRpcError::from)?;
        Ok(core)
    }
}

/// Typed host RPC request descriptor across UniFFI (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcRequestSpec {
    pub environment_id: String,
    pub method: String,
    pub params_json: String,
    pub timeout_ms: Option<u64>,
}

impl fmt::Debug for FfiRpcRequestSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiRpcRequestSpec")
            .field("environment_id", &self.environment_id)
            .field("method", &self.method)
            .field("params_json", &"[REDACTED]")
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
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

impl From<RpcRequestSpec> for FfiRpcRequestSpec {
    fn from(spec: RpcRequestSpec) -> Self {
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

/// Serialized wire frame produced for transmission on a fenced socket (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcOutboundFrame {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub request_id: Option<String>,
    pub client_request_id: Option<String>,
    pub subscription_id: Option<String>,
    pub payload_json: String,
}

impl fmt::Debug for FfiRpcOutboundFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiRpcOutboundFrame")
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

impl From<RpcOutboundFrame> for FfiRpcOutboundFrame {
    fn from(frame: RpcOutboundFrame) -> Self {
        Self {
            environment_id: frame.environment_id,
            socket_id: frame.socket_id,
            attachment_epoch: frame.attachment_epoch,
            request_id: frame.request_id,
            client_request_id: frame.client_request_id,
            subscription_id: frame.subscription_id,
            payload_json: frame.payload_json,
        }
    }
}

/// Typed host response envelope across UniFFI (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcResponseEnvelope {
    pub request_id: String,
    pub result_json: Option<String>,
    pub error: Option<FfiRpcErrorPayload>,
}

impl fmt::Debug for FfiRpcResponseEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiRpcResponseEnvelope")
            .field("request_id", &self.request_id)
            .field("has_result", &self.result_json.is_some())
            .field("error", &self.error)
            .finish()
    }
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

/// Outcome of feeding one raw inbound host WebSocket frame across UniFFI (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRpcInboundEvent {
    Response {
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        method: String,
        envelope: FfiRpcResponseEnvelope,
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
        topic: FfiStreamTopic,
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

impl fmt::Debug for FfiRpcInboundEvent {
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
                .field("envelope", envelope)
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

impl From<RpcInboundEvent> for FfiRpcInboundEvent {
    fn from(ev: RpcInboundEvent) -> Self {
        match ev {
            RpcInboundEvent::Response {
                environment_id,
                socket_id,
                attachment_epoch,
                method,
                envelope,
            } => Self::Response {
                environment_id,
                socket_id,
                attachment_epoch,
                method,
                envelope: envelope.into(),
            },
            RpcInboundEvent::RequestProgress {
                environment_id,
                socket_id,
                attachment_epoch,
                request_id,
                method,
                frame_type,
                payload_json,
            } => Self::RequestProgress {
                environment_id,
                socket_id,
                attachment_epoch,
                request_id,
                method,
                frame_type,
                payload_json,
            },
            RpcInboundEvent::SubscriptionEvent {
                environment_id,
                socket_id,
                attachment_epoch,
                subscription_id,
                scope_id,
                frame_type,
                topic,
                payload_json,
            } => Self::SubscriptionEvent {
                environment_id,
                socket_id,
                attachment_epoch,
                subscription_id,
                scope_id,
                frame_type,
                topic: topic.into(),
                payload_json,
            },
            RpcInboundEvent::HostNotification {
                environment_id,
                socket_id,
                attachment_epoch,
                method,
                params_json,
            } => Self::HostNotification {
                environment_id,
                socket_id,
                attachment_epoch,
                method,
                params_json,
            },
            RpcInboundEvent::IgnoredStaleSocket {
                environment_id,
                socket_id,
                attachment_epoch,
            } => Self::IgnoredStaleSocket {
                environment_id,
                socket_id,
                attachment_epoch,
            },
            RpcInboundEvent::IgnoredUnknownId {
                environment_id,
                socket_id,
                attachment_epoch,
                id,
            } => Self::IgnoredUnknownId {
                environment_id,
                socket_id,
                attachment_epoch,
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
    pub attachment_epoch: u64,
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
            attachment_epoch: req.attachment_epoch,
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
    pub attachment_epoch: u64,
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
            attachment_epoch: report.attachment_epoch,
            was_active: report.was_active,
            revoked: report.revoked,
            failed_requests: report.failed_requests.into_iter().map(Into::into).collect(),
            removed_subscription_ids: report.removed_subscription_ids,
        }
    }
}

/// Outcome of attaching a socket, carrying its fresh monotonic `attachment_epoch`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcAttachOutcome {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub previous_socket: Option<FfiRpcCloseReport>,
}

impl From<RpcAttachOutcome> for FfiRpcAttachOutcome {
    fn from(out: RpcAttachOutcome) -> Self {
        Self {
            environment_id: out.environment_id,
            socket_id: out.socket_id,
            attachment_epoch: out.attachment_epoch,
            previous_socket: out.previous_socket.map(Into::into),
        }
    }
}

/// Active `environment_id -> (socket_id, attachment_epoch)` fence entry.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcAttachedSocket {
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
}

impl From<RpcAttachedSocket> for FfiRpcAttachedSocket {
    fn from(s: RpcAttachedSocket) -> Self {
        Self {
            environment_id: s.environment_id,
            socket_id: s.socket_id,
            attachment_epoch: s.attachment_epoch,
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
