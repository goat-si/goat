//! Persistent MCP client bearer tokens for external clients (lane N16).
//!
//! Tokens use the `goat_mcp_<43 base64url chars>` format (256 bits of CSPRNG entropy) and are
//! persisted only as per-token salted HMAC-SHA256 digests in `<data_dir>/client-tokens.json` with
//! `0600` permissions. Verification scans every stored record in constant time without
//! short-circuiting so token position, revocation status, and expiry do not leak via timing.

use std::fmt;
use std::io;

use goat2_engine_api::goat_turn::{remove_goat_turns, without_goat_turns};
use serde::{Deserialize, Serialize};

#[path = "client_token_store.rs"]
mod client_token_store;

#[cfg(test)]
#[path = "client_token_store_tests.rs"]
mod tests;

pub use client_token_store::ClientTokenStore;

/// Prefix for every issued external MCP client bearer token.
pub const CLIENT_TOKEN_PREFIX: &str = "goat_mcp_";
/// CSPRNG entropy in bytes for each client token (256 bits -> 43 base64url chars, 52 chars total).
pub const CLIENT_TOKEN_ENTROPY_BYTES: usize = 32;
/// Default client token lifetime in days (matching GOAT v1 `MCP_CLIENT_TOKEN_TTL`).
pub const DEFAULT_CLIENT_TOKEN_TTL_DAYS: u64 = 90;
/// Minimum interval in milliseconds between persisted `lastUsedAt` updates per token.
pub const MARK_USED_INTERVAL_MS: u64 = 60_000;
/// Filename for the persisted client token store inside `<data_dir>`.
pub const CLIENT_TOKENS_FILE: &str = "client-tokens.json";
/// Filename for the exclusive advisory lock protecting writes to [`CLIENT_TOKENS_FILE`].
pub const CLIENT_TOKENS_LOCK_FILE: &str = "client-tokens.lock";
/// Maximum character length of a client token label.
pub const MAX_LABEL_CHARS: usize = 120;
/// Maximum number of concurrently active client tokens.
pub const MAX_CLIENT_TOKENS: usize = 256;

const CLIENT_TOKEN_SALT_BYTES: usize = 16;
const CLIENT_TOKEN_HMAC_DOMAIN: &[u8] = b"goat2-client-token-v1:";
const CLIENT_TOKENS_STORE_VERSION: u32 = 1;
const DEFAULT_CLIENT_TOKEN_TTL_SECS: u64 = DEFAULT_CLIENT_TOKEN_TTL_DAYS * 86_400;
const MAX_CLIENT_TOKEN_TTL_SECS: u64 = 3650 * 86_400;
const MAX_RAW_TOKEN_LEN: usize = 256;

pub const SCOPE_ORCHESTRATION_READ: &str = "orchestration:read";
pub const SCOPE_ORCHESTRATION_OPERATE: &str = "orchestration:operate";
pub const SCOPE_ORCHESTRATION_APPROVE: &str = "orchestration:approve";
pub const SCOPE_SETTINGS_WRITE: &str = "settings:write";
pub const SCOPE_SOURCE_CONTROL_WRITE: &str = "source-control:write";
pub const SCOPE_MEMORY_READ: &str = "memory:read";
pub const SCOPE_MEMORY_WRITE: &str = "memory:write";
pub const SCOPE_FILESYSTEM_READ: &str = "filesystem:read";
pub const SCOPE_FILESYSTEM_WRITE: &str = "filesystem:write";
pub const SCOPE_TERMINAL_READ: &str = "terminal:read";
pub const SCOPE_TERMINAL_OPERATE: &str = "terminal:operate";
pub const SCOPE_PROVIDERS_MANAGE: &str = "providers:manage";
pub const SCOPE_ENVIRONMENT_MAINTAIN: &str = "environment:maintain";
pub const SCOPE_DIAGNOSTICS_READ: &str = "diagnostics:read";
pub const SCOPE_RELAY_READ: &str = "relay:read";
pub const SCOPE_RELAY_WRITE: &str = "relay:write";
pub const SCOPE_ACCESS_READ: &str = "access:read";
pub const SCOPE_ACCESS_WRITE: &str = "access:write";
pub const SCOPE_PREVIEW_OPERATE: &str = "preview:operate";

/// All 18 standard client scopes matching GOAT v1 `AuthStandardClientScopes`.
pub const AUTH_STANDARD_CLIENT_SCOPES: &[&str] = &[
    SCOPE_ORCHESTRATION_READ,
    SCOPE_ORCHESTRATION_OPERATE,
    SCOPE_SETTINGS_WRITE,
    SCOPE_SOURCE_CONTROL_WRITE,
    SCOPE_MEMORY_READ,
    SCOPE_MEMORY_WRITE,
    SCOPE_FILESYSTEM_READ,
    SCOPE_FILESYSTEM_WRITE,
    SCOPE_TERMINAL_READ,
    SCOPE_TERMINAL_OPERATE,
    SCOPE_PROVIDERS_MANAGE,
    SCOPE_ENVIRONMENT_MAINTAIN,
    SCOPE_DIAGNOSTICS_READ,
    SCOPE_RELAY_READ,
    SCOPE_RELAY_WRITE,
    SCOPE_ACCESS_READ,
    SCOPE_ACCESS_WRITE,
    SCOPE_PREVIEW_OPERATE,
];

/// Default scopes granted when neither `--mode` nor explicit scopes are provided.
pub const DEFAULT_CLIENT_SCOPES: &[&str] = &[SCOPE_ORCHESTRATION_READ, SCOPE_ORCHESTRATION_OPERATE];

const READ_ONLY_SCOPES: &[&str] = &[
    SCOPE_ORCHESTRATION_READ,
    SCOPE_MEMORY_READ,
    SCOPE_FILESYSTEM_READ,
    SCOPE_TERMINAL_READ,
    SCOPE_DIAGNOSTICS_READ,
    SCOPE_RELAY_READ,
    SCOPE_ACCESS_READ,
];

/// Permission mode ceiling bound to an external MCP client token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientTokenMode {
    ReadOnly,
    #[default]
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
    /// The connection of this computer's Aside. Alone it lists GOAT's tools, and with the ID of a running Aside turn it
    /// acts as that thread. Saved as a kind beside [Self::ReadOnly] without scopes, which gives an older GOAT nothing.
    #[serde(skip_deserializing)]
    AsideConnection,
    /// A kind that a newer GOAT saved. It signs in nowhere.
    #[serde(skip_deserializing)]
    Unknown,
}

/// How [ClientTokenMode::AsideConnection] is saved.
pub(super) const ASIDE_CONNECTION_KIND: &str = "aside-connection";

impl ClientTokenMode {
    /// Kebab-case wire representation of this mode.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ApprovalRequired => "approval-required",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::Auto => "auto",
            Self::FullAccess => "full-access",
            Self::AsideConnection => ASIDE_CONNECTION_KIND,
            Self::Unknown => "unknown",
        }
    }

    /// Parse a kebab-case mode string.
    pub fn parse(s: &str) -> Result<Self, ClientTokenError> {
        match s.trim() {
            "read-only" => Ok(Self::ReadOnly),
            "approval-required" => Ok(Self::ApprovalRequired),
            "auto-accept-edits" => Ok(Self::AutoAcceptEdits),
            "auto" => Ok(Self::Auto),
            "full-access" => Ok(Self::FullAccess),
            other => Err(ClientTokenError::InvalidMode(format!(
                "unknown client token mode '{other}'"
            ))),
        }
    }

    /// Thread runtime mode ceiling permitted for this token mode (`None` for `ReadOnly`).
    pub fn runtime_mode_ceiling(&self) -> Option<goat2_contracts::RuntimeMode> {
        match self {
            Self::ReadOnly | Self::AsideConnection | Self::Unknown => None,
            Self::ApprovalRequired => Some(goat2_contracts::RuntimeMode::ApprovalRequired),
            Self::AutoAcceptEdits => Some(goat2_contracts::RuntimeMode::AutoAcceptEdits),
            Self::Auto => Some(goat2_contracts::RuntimeMode::Auto),
            Self::FullAccess => Some(goat2_contracts::RuntimeMode::FullAccess),
        }
    }

    /// Default scope set granted for this mode when no explicit scopes are specified.
    pub fn default_scopes(&self) -> Vec<String> {
        match self {
            Self::ReadOnly => vec![SCOPE_ORCHESTRATION_READ.to_owned()],
            Self::AsideConnection | Self::Unknown => Vec::new(),
            Self::ApprovalRequired | Self::AutoAcceptEdits | Self::Auto => DEFAULT_CLIENT_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            Self::FullAccess => AUTH_STANDARD_CLIENT_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }
}

impl fmt::Display for ClientTokenMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for ClientTokenMode {
    type Err = ClientTokenError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// Errors returned by [`ClientTokenStore`] and token mode/scope validation helpers.
#[derive(Debug, thiserror::Error)]
pub enum ClientTokenError {
    #[error("invalid client token label: {0}")]
    InvalidLabel(String),
    #[error("invalid client token mode: {0}")]
    InvalidMode(String),
    #[error("invalid client token scope: {0}")]
    InvalidScope(String),
    #[error("invalid client token ttl: {0}")]
    InvalidTtl(String),
    #[error("client token limit exceeded (max {0})")]
    LimitExceeded(usize),
    #[error("client token store I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("client token store serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("client token store security check failed: {0}")]
    Security(String),
}

/// Validate and resolve an optional `(mode, scopes)` pair into an effective `(ClientTokenMode, Vec<String>)`.
pub fn resolve_mode_and_scopes(
    mode: Option<ClientTokenMode>,
    scopes: Option<&[String]>,
) -> Result<(ClientTokenMode, Vec<String>), ClientTokenError> {
    if mode == Some(ClientTokenMode::Unknown)
        || (mode == Some(ClientTokenMode::AsideConnection) && scopes.is_some())
    {
        return Err(ClientTokenError::InvalidMode(
            "this kind of token takes no scopes and cannot be chosen by name".to_owned(),
        ));
    }
    let Some(raw_scopes) = scopes else {
        let resolved_mode = mode.unwrap_or_default();
        return Ok((resolved_mode, resolved_mode.default_scopes()));
    };

    if raw_scopes.is_empty() {
        return Err(ClientTokenError::InvalidScope(
            "at least one scope is required".to_owned(),
        ));
    }

    let mut deduped = Vec::with_capacity(raw_scopes.len());
    for scope in raw_scopes {
        let is_allowed = scope == SCOPE_ORCHESTRATION_APPROVE
            || AUTH_STANDARD_CLIENT_SCOPES.contains(&scope.as_str());
        if !is_allowed {
            return Err(ClientTokenError::InvalidScope(format!(
                "unknown or disallowed scope '{scope}'"
            )));
        }
        if !deduped.iter().any(|existing| existing == scope) {
            deduped.push(scope.clone());
        }
    }

    let has_operate = deduped.iter().any(|s| s == SCOPE_ORCHESTRATION_OPERATE);
    let has_approve = deduped.iter().any(|s| s == SCOPE_ORCHESTRATION_APPROVE);
    if has_approve && !has_operate {
        return Err(ClientTokenError::InvalidScope(
            "orchestration:approve needs orchestration:operate.".to_owned(),
        ));
    }

    match mode {
        Some(ClientTokenMode::ReadOnly) => {
            for scope in &deduped {
                if !READ_ONLY_SCOPES.contains(&scope.as_str()) {
                    return Err(ClientTokenError::InvalidMode(format!(
                        "read-only mode does not allow non-read scope '{scope}'"
                    )));
                }
            }
            Ok((ClientTokenMode::ReadOnly, deduped))
        }
        None => {
            let effective_mode = if has_operate {
                ClientTokenMode::ApprovalRequired
            } else {
                ClientTokenMode::ReadOnly
            };
            Ok((effective_mode, deduped))
        }
        Some(non_read_only) => {
            if !has_operate {
                return Err(ClientTokenError::InvalidMode(format!(
                    "mode '{}' requires '{SCOPE_ORCHESTRATION_OPERATE}' scope",
                    non_read_only.as_str()
                )));
            }
            Ok((non_read_only, deduped))
        }
    }
}

/// Public metadata summary of a stored client token (never includes raw token, salt, or hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientTokenSummary {
    pub id: String,
    pub label: String,
    pub mode: ClientTokenMode,
    pub scopes: Vec<String>,
    pub created_at: String,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub last_used_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<String>,
    /// The Aside account a key of Aside was made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// Result returned once on token creation, carrying the raw bearer token.
#[derive(Clone, PartialEq, Eq)]
pub struct CreatedClientToken {
    pub summary: ClientTokenSummary,
    pub token: String,
}

impl fmt::Debug for CreatedClientToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedClientToken")
            .field("summary", &self.summary)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

/// Authenticated grant attached to an active external MCP client request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientTokenGrant {
    pub token_id: String,
    pub label: String,
    pub mode: ClientTokenMode,
    pub scopes: Vec<String>,
}

impl ClientTokenGrant {
    /// Returns `true` if this grant contains `scope`.
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }

    /// Whether this grant changes nothing by itself.
    pub fn is_read_only(&self) -> bool {
        self.mode.runtime_mode_ceiling().is_none()
    }

    pub fn is_aside_connection(&self) -> bool {
        self.mode == ClientTokenMode::AsideConnection
    }

    /// Thread runtime mode ceiling permitted by this grant.
    pub fn runtime_mode_ceiling(&self) -> Option<goat2_contracts::RuntimeMode> {
        self.mode.runtime_mode_ceiling()
    }
}

tokio::task_local! {
    /// Task-local grant for the active external MCP client request, when authenticated via a client token.
    pub static ACTIVE_OUTSIDE_CLIENT: Option<ClientTokenGrant>;
    /// The client token behind a call that acts as an Aside thread. It may be revoked while the call runs.
    pub static ACTIVE_ASIDE_TOKEN: Option<String>;
}

pub fn active_aside_token() -> Option<String> {
    ACTIVE_ASIDE_TOKEN.try_with(Clone::clone).ok().flatten()
}

/// Return the currently active external MCP client grant for this Tokio task, if any.
pub fn active_outside_client() -> Option<ClientTokenGrant> {
    ACTIVE_OUTSIDE_CLIENT.try_with(Clone::clone).ok().flatten()
}

/// Parameters for creating a new persistent MCP client token.
#[derive(Debug, Clone)]
pub struct CreateClientTokenRequest {
    pub label: String,
    pub mode: Option<ClientTokenMode>,
    pub scopes: Option<Vec<String>>,
    pub ttl_secs: Option<u64>,
}

fn is_client_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Scrub every bare `goat_mcp_<16+ base64url chars>` token and the id of every GOAT turn from `text`.
pub fn redact_client_tokens(text: &str) -> String {
    let text = without_goat_turns(text);
    if !text.contains(CLIENT_TOKEN_PREFIX) {
        return text.into_owned();
    }
    let bytes = text.as_bytes();
    let prefix_len = CLIENT_TOKEN_PREFIX.len();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(CLIENT_TOKEN_PREFIX) {
        let start = cursor + rel;
        let body_start = start + prefix_len;
        let mut end = body_start;
        while end < bytes.len() && is_client_token_byte(bytes[end]) {
            end += 1;
        }
        if end - body_start >= 16 {
            out.push_str(&text[cursor..start]);
            out.push_str("[REDACTED]");
            cursor = end;
        } else {
            out.push_str(&text[cursor..body_start]);
            cursor = body_start;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// [redact_client_tokens] for a JSON value (strings, arrays, objects).
pub fn redact_client_tokens_value(value: &mut serde_json::Value) {
    remove_goat_turns(value);
    redact_token_values(value);
}

fn redact_token_values(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) if s.contains(CLIENT_TOKEN_PREFIX) => {
            *s = redact_client_tokens(s);
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_token_values(item);
            }
        }
        serde_json::Value::Object(map) => {
            let any_key_dirty = map.keys().any(|k| k.contains(CLIENT_TOKEN_PREFIX));
            if any_key_dirty {
                let old = std::mem::take(map);
                for (k, mut v) in old {
                    redact_token_values(&mut v);
                    map.insert(redact_client_tokens(&k), v);
                }
            } else {
                for v in map.values_mut() {
                    redact_token_values(v);
                }
            }
        }
        _ => {}
    }
}

fn validate_label(raw: &str) -> Result<String, ClientTokenError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ClientTokenError::InvalidLabel(
            "label must not be empty".to_owned(),
        ));
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS {
        return Err(ClientTokenError::InvalidLabel(format!(
            "label must be at most {MAX_LABEL_CHARS} characters"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ClientTokenError::InvalidLabel(
            "label must not contain control characters".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod scanner_tests {
    use super::redact_client_tokens;

    #[test]
    fn redact_client_tokens_handles_boundaries_and_utf8() {
        let short = "prefix goat_mcp_123456789012345 end";
        assert_eq!(redact_client_tokens(short), short);

        let exact = "헤더 goat_mcp_0123456789abcdef 꼬리";
        assert_eq!(redact_client_tokens(exact), "헤더 [REDACTED] 꼬리");

        let multi = "goat_mcp_short goat_mcp_aaaaaaaaaaaaaaaa and goat_mcp_bbbbbbbbbbbbbbbb_12-34!";
        assert_eq!(
            redact_client_tokens(multi),
            "goat_mcp_short [REDACTED] and [REDACTED]!"
        );

        let nested = "goat_mcp_goat_mcp_0123456789abcdef";
        assert_eq!(redact_client_tokens(nested), "[REDACTED]");
    }
}
