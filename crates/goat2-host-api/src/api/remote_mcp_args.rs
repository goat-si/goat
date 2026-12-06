//! Structured HTTP error type for local-UI Remote MCP (`/api/fleet/remote-mcp/*`) host methods.

use serde::{Deserialize, Serialize};

/// Structured error returned by `WsHost::remote_mcp_*` methods and mapped directly to local-UI HTTP
/// JSON responses. Never contains raw JWTs or plaintext `g2mcp_` tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMcpHttpError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl RemoteMcpHttpError {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn bad_request(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(400, code, message)
    }

    pub fn unauthorized(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(401, code, message)
    }

    pub fn forbidden(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(403, code, message)
    }

    pub fn unavailable(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(503, code, message)
    }

    pub fn upstream(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(status, code, message)
    }

    pub fn not_supported() -> Self {
        Self::new(
            501,
            "not_supported",
            "Remote MCP Connect is not enabled on this host instance.",
        )
    }
}
