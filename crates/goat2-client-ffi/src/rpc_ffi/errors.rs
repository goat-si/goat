//! Panic-safe, fixed-reason redacted UniFFI error types for `HostRpcClientHandle` (`M1-B`).

use goat2_client_core::contracts::{CoreContractError, RpcErrorPayload};
use goat2_client_core::rpc::{RpcError, extract_host_error_details};
use std::fmt;

pub(crate) const SAFE_INVALID_REQUEST: &str = "invalid RPC request parameters";
const SAFE_MALFORMED_FRAME: &str = "malformed host RPC frame";
const SAFE_HOST_ERROR: &str = "host rejected RPC request";
const SAFE_CONFLICT: &str = "RPC session state conflict";
pub(crate) const SAFE_INTERNAL: &str = "internal RPC multiplexer error";

/// Panic-safe, redacted UniFFI error taxonomy for Host WS RPC operations.
///
/// No variant carries a field named `message`, preventing Kotlin `Exception.message` declaration
/// collisions, and untrusted host text/data is never interpolated into exception messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiRpcError {
    #[error("invalid RPC request: {reason}")]
    InvalidRequest { reason: String },
    #[error("RPC request `{request_id}` timed out after {timeout_ms} ms")]
    Timeout { request_id: String, timeout_ms: u64 },
    #[error("RPC request `{request_id}` was cancelled")]
    Cancelled { request_id: String },
    #[error("host rejected RPC `{method}` (code {code}): {reason}")]
    HostError {
        method: String,
        code: i64,
        reason: String,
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
                reason: SAFE_HOST_ERROR.into(),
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

/// Structured host error payload across UniFFI (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRpcErrorPayload {
    pub code: i64,
    pub detail_message: String,
    pub error_code: Option<String>,
    pub error_reason: Option<String>,
    pub data_json: Option<String>,
}

impl fmt::Debug for FfiRpcErrorPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiRpcErrorPayload")
            .field("code", &self.code)
            .field("has_error_code", &self.error_code.is_some())
            .field("has_error_reason", &self.error_reason.is_some())
            .field("detail_message", &"[REDACTED]")
            .field("has_data_json", &self.data_json.is_some())
            .finish()
    }
}

impl From<RpcErrorPayload> for FfiRpcErrorPayload {
    fn from(payload: RpcErrorPayload) -> Self {
        let details = extract_host_error_details(&payload);
        Self {
            code: payload.code,
            detail_message: payload.message,
            error_code: details.error_code,
            error_reason: details.error_reason,
            data_json: payload.data_json,
        }
    }
}
