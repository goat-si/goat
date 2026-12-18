//! Host WebSocket JSON-RPC session, stream subscriptions, and Z1/SchemaBinary negotiation (`M1-B`).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-core/src/rpc/**` and
//! `crates/goat2-client-ffi/src/rpc_ffi.rs`.

use crate::contracts::{CoreContractError, RpcErrorPayload};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default host JSON-RPC request timeout in milliseconds.
pub const DEFAULT_RPC_TIMEOUT_MS: u64 = 30_000;

/// WebSocket close code emitted by the host when client credentials are revoked.
pub const WS_CLOSE_REVOKED: u16 = 4401;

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
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
