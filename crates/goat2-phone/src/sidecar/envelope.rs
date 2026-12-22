//! NDJSON envelopes matching `agent-iphone`'s `uds.rs` wire protocol.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// NDJSON request envelope matching `agent-iphone`'s `uds.rs` wire protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsRequest {
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl UdsRequest {
    pub fn new(id: impl Into<Value>, method: impl Into<String>, params: Value) -> Self {
        Self {
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// Structured error payload returned inside [`UdsResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsError {
    pub code: String,
    pub message: String,
    /// Whether the sidecar had started sending input when it failed. Only an explicit
    /// false proves nothing was sent; an absent value (older sidecars) proves nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched: Option<bool>,
}

/// NDJSON response envelope matching `agent-iphone`'s `uds.rs` wire protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsResponse {
    pub id: Value,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<UdsError>,
}
