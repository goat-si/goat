//! Remote External MCP (`mcp.trygoat.ai`) caller identity, 3-level scope parsing, URL validation,
//! and token redaction helpers (`#363` / Lane M5-B).

use std::fmt;

use serde::{Deserialize, Serialize};
use url::Url;

use super::client_tokens::{
    AUTH_STANDARD_CLIENT_SCOPES, ClientTokenGrant, ClientTokenMode, SCOPE_ACCESS_READ,
    SCOPE_DIAGNOSTICS_READ, SCOPE_FILESYSTEM_READ, SCOPE_MEMORY_READ, SCOPE_ORCHESTRATION_READ,
    SCOPE_RELAY_READ, SCOPE_TERMINAL_READ,
};

/// Default Remote MCP gateway base URL.
pub const DEFAULT_REMOTE_MCP_GATEWAY_URL: &str = "https://mcp.trygoat.ai";

/// Host environment variable explicitly permitting a custom Remote MCP gateway origin.
pub const REMOTE_MCP_GATEWAY_URL_ENV: &str = "GOAT2_REMOTE_MCP_GATEWAY_URL";

/// Maximum accepted byte length for Remote MCP gateway/auth base URLs.
const MAX_REMOTE_MCP_BASE_URL_LEN: usize = 256;

/// Default GOAT cloud auth base URL for grant CRUD/revocation.
pub const DEFAULT_REMOTE_MCP_AUTH_URL: &str = "https://auth.trygoat.ai";

/// Dedicated file inside `<data_dir>` storing opt-in Remote MCP configuration (`0o600`).
pub const REMOTE_MCP_CONFIG_FILE: &str = "remote_mcp.json";

/// Stable encryption disclosure identifier surfaced to the local UI.
pub const REMOTE_MCP_ENCRYPTION_NOTICE: &str = "tls_not_e2ee";

/// Prefix for opaque Remote MCP grant tokens minted by `auth.trygoat.ai`.
pub const REMOTE_MCP_TOKEN_PREFIX: &str = "g2mcp_";

/// Strict 3-level scope hierarchy for external Remote MCP grants (`#363` Frozen Contracts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemoteMcpScope {
    /// Read-only allowlist (`"mcp:read"`).
    #[default]
    Read,
    /// Reads plus writes gated behind owner approval (fail-closed outside an approval, `"mcp:read mcp:act"`).
    Act,
    /// Full autonomous access to non-blocked tools (`"mcp:full"`). Permanent local-only
    /// control-plane tools remain structurally hard-blocked even under this scope.
    Full,
}

impl RemoteMcpScope {
    pub const READ_STR: &'static str = "mcp:read";
    pub const ACT_STR: &'static str = "mcp:read mcp:act";
    pub const FULL_STR: &'static str = "mcp:full";

    /// Wire string representation matching `auth.trygoat.ai` and `mcp-gateway`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Read => Self::READ_STR,
            Self::Act => Self::ACT_STR,
            Self::Full => Self::FULL_STR,
        }
    }

    /// Strict parser accepting ONLY the 3 frozen wire scope strings.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            Self::READ_STR => Some(Self::Read),
            Self::ACT_STR => Some(Self::Act),
            Self::FULL_STR => Some(Self::Full),
            _ => None,
        }
    }

    /// Synthesize a matching `ClientTokenGrant` for downstream host helpers that expect an
    /// outside-client grant. Security enforcement for Remote External MCP always runs through
    /// `check_remote_external_mcp_policy` first.
    pub fn to_client_token_grant(&self, grant_id: &str) -> ClientTokenGrant {
        let (mode, scopes): (ClientTokenMode, Vec<String>) = match self {
            Self::Read => (
                ClientTokenMode::ReadOnly,
                [
                    SCOPE_ORCHESTRATION_READ,
                    SCOPE_MEMORY_READ,
                    SCOPE_FILESYSTEM_READ,
                    SCOPE_TERMINAL_READ,
                    SCOPE_DIAGNOSTICS_READ,
                    SCOPE_RELAY_READ,
                    SCOPE_ACCESS_READ,
                ]
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            ),
            Self::Act => (
                ClientTokenMode::ApprovalRequired,
                AUTH_STANDARD_CLIENT_SCOPES
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            ),
            Self::Full => (
                ClientTokenMode::FullAccess,
                AUTH_STANDARD_CLIENT_SCOPES
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            ),
        };
        ClientTokenGrant {
            token_id: format!("remote:{grant_id}"),
            label: format!("remote-mcp:{grant_id}"),
            mode,
            scopes,
        }
    }
}

impl fmt::Display for RemoteMcpScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for RemoteMcpScope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RemoteMcpScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid Remote MCP scope '{raw}': expected 'mcp:read', 'mcp:read mcp:act', or 'mcp:full'"
            ))
        })
    }
}

/// Verified Remote External MCP caller identity passed by `mcp.trygoat.ai` over the host's
/// authenticated outbound WebSocket tunnel (`/host/connect`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteExternalMcp {
    pub grant_id: String,
    pub scope: RemoteMcpScope,
}

tokio::task_local! {
    /// Active Remote External MCP caller context for the current in-flight dispatch.
    pub static ACTIVE_REMOTE_MCP: Option<RemoteExternalMcp>;
}

/// Returns the active [`RemoteExternalMcp`] caller for the current task, if any.
pub fn active_remote_mcp() -> Option<RemoteExternalMcp> {
    ACTIVE_REMOTE_MCP.try_with(Clone::clone).ok().flatten()
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// Validate and normalize a Remote MCP gateway or auth base URL.
///
/// Only `https://` URLs (or loopback `http://127.0.0.1` / `http://localhost` / `http://[::1]` for
/// local tests) with no embedded userinfo, non-root path, query string, fragment, or control
/// characters, and length `<= 256` bytes, are accepted.
pub fn validate_remote_mcp_base_url(raw: &str) -> Result<String, String> {
    if raw.chars().any(char::is_control) {
        return Err("URL must not contain control characters.".to_owned());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL must not be empty.".to_owned());
    }
    if trimmed.len() > MAX_REMOTE_MCP_BASE_URL_LEN {
        return Err(format!(
            "URL must be at most {MAX_REMOTE_MCP_BASE_URL_LEN} bytes."
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| "Invalid URL format.".to_owned())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL must not contain credentials.".to_owned());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("URL must not contain query parameters or fragments.".to_owned());
    }
    if !parsed.path().is_empty() && parsed.path() != "/" {
        return Err("URL must not contain a non-root path.".to_owned());
    }
    let Some(host) = parsed.host_str() else {
        return Err("URL must include a host.".to_owned());
    };
    let is_loopback = is_loopback_host(host);
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        _ => {
            return Err(
                "URL must use https:// (or loopback http:// for local testing).".to_owned(),
            );
        }
    }
    let normalized = parsed.as_str().trim_end_matches('/').to_owned();
    Ok(normalized)
}

/// Validate a Remote MCP gateway URL against the host trust boundary.
///
/// Prevents untrusted callers from redirecting the host's outbound WebSocket tunnel (and its
/// `Authorization: Bearer <Pen entitlement JWT>` header) to arbitrary third-party servers.
/// Permits ONLY:
/// 1. The official gateway origin (`https://mcp.trygoat.ai`).
/// 2. Loopback origins (`127.0.0.1`, `localhost`, `[::1]`) for local dev/tests.
/// 3. An exact origin explicitly configured by the host operator via `GOAT2_REMOTE_MCP_GATEWAY_URL`.
pub fn validate_trusted_remote_mcp_gateway_url(
    raw: &str,
    configured_gateway_url: Option<&str>,
) -> Result<String, String> {
    let normalized = validate_remote_mcp_base_url(raw)?;
    if normalized == DEFAULT_REMOTE_MCP_GATEWAY_URL {
        return Ok(normalized);
    }
    if let Ok(parsed) = Url::parse(&normalized)
        && parsed.host_str().is_some_and(is_loopback_host)
    {
        return Ok(normalized);
    }
    if let Some(allowed_raw) = configured_gateway_url
        && let Ok(allowed) = validate_remote_mcp_base_url(allowed_raw)
        && normalized == allowed
    {
        return Ok(normalized);
    }
    Err(format!(
        "Gateway URL must be {DEFAULT_REMOTE_MCP_GATEWAY_URL}, a loopback address, or match {REMOTE_MCP_GATEWAY_URL_ENV}."
    ))
}

fn is_remote_mcp_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Redact any `g2mcp_<id>.<secret>` bearer tokens from log or error strings.
pub fn redact_remote_mcp_tokens(text: &str) -> String {
    if !text.contains(REMOTE_MCP_TOKEN_PREFIX) {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let prefix_len = REMOTE_MCP_TOKEN_PREFIX.len();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(REMOTE_MCP_TOKEN_PREFIX) {
        let start = cursor + rel;
        let id_start = start + prefix_len;
        let mut id_end = id_start;
        while id_end < bytes.len()
            && id_end - id_start <= 64
            && is_remote_mcp_token_byte(bytes[id_end])
        {
            id_end += 1;
        }
        let id_len = id_end - id_start;
        if (1..=64).contains(&id_len) && bytes.get(id_end) == Some(&b'.') {
            let secret_start = id_end + 1;
            let mut secret_end = secret_start;
            while secret_end < bytes.len() && is_remote_mcp_token_byte(bytes[secret_end]) {
                secret_end += 1;
            }
            if secret_end - secret_start >= 8 {
                out.push_str(&text[cursor..start]);
                out.push_str("[REDACTED_G2MCP_TOKEN]");
                cursor = secret_end;
                continue;
            }
        }
        out.push_str(&text[cursor..id_start]);
        cursor = id_start;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_parse_and_roundtrip() {
        assert_eq!(
            RemoteMcpScope::parse("mcp:read"),
            Some(RemoteMcpScope::Read)
        );
        assert_eq!(
            RemoteMcpScope::parse("mcp:read mcp:act"),
            Some(RemoteMcpScope::Act)
        );
        assert_eq!(
            RemoteMcpScope::parse("mcp:full"),
            Some(RemoteMcpScope::Full)
        );
        assert_eq!(RemoteMcpScope::parse("mcp:admin"), None);
        assert_eq!(RemoteMcpScope::parse(""), None);
        assert_eq!(RemoteMcpScope::parse("mcp:act"), None);

        for scope in [
            RemoteMcpScope::Read,
            RemoteMcpScope::Act,
            RemoteMcpScope::Full,
        ] {
            let encoded = serde_json::to_string(&scope).expect("serialize");
            let decoded: RemoteMcpScope = serde_json::from_str(&encoded).expect("deserialize");
            assert_eq!(decoded, scope);
        }
    }

    #[test]
    fn base_url_validation_enforces_https_or_loopback() {
        assert_eq!(
            validate_remote_mcp_base_url("https://mcp.trygoat.ai/").unwrap(),
            "https://mcp.trygoat.ai"
        );
        assert_eq!(
            validate_remote_mcp_base_url("http://127.0.0.1:9090/").unwrap(),
            "http://127.0.0.1:9090"
        );
        assert!(validate_remote_mcp_base_url("http://mcp.trygoat.ai").is_err());
        assert!(validate_remote_mcp_base_url("https://user:pass@mcp.trygoat.ai").is_err());
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai?token=abc").is_err());
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai#frag").is_err());
    }

    #[test]
    fn base_url_validation_rejects_oversized_control_chars_and_paths() {
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai/evil").is_err());
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai/a/b").is_err());
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai\n").is_err());
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai\r\n").is_err());
        assert!(validate_remote_mcp_base_url("https://mcp.trygoat.ai\x00").is_err());
        let too_long = format!("https://{}.trygoat.ai", "a".repeat(260));
        assert!(validate_remote_mcp_base_url(&too_long).is_err());
    }

    #[test]
    fn trusted_gateway_url_enforces_origin_boundary() {
        assert_eq!(
            validate_trusted_remote_mcp_gateway_url("https://mcp.trygoat.ai/", None).unwrap(),
            "https://mcp.trygoat.ai"
        );
        assert_eq!(
            validate_trusted_remote_mcp_gateway_url("http://127.0.0.1:8787", None).unwrap(),
            "http://127.0.0.1:8787"
        );
        assert_eq!(
            validate_trusted_remote_mcp_gateway_url("http://[::1]:8787/", None).unwrap(),
            "http://[::1]:8787"
        );
        assert!(validate_trusted_remote_mcp_gateway_url("https://evil.example", None).is_err());
        assert!(
            validate_trusted_remote_mcp_gateway_url("https://mcp.trygoat.ai.evil.example", None)
                .is_err()
        );
        assert!(
            validate_trusted_remote_mcp_gateway_url("https://mcp.trygoat.ai:8443", None).is_err()
        );
        assert_eq!(
            validate_trusted_remote_mcp_gateway_url(
                "https://staging-mcp.trygoat.ai/",
                Some("https://staging-mcp.trygoat.ai")
            )
            .unwrap(),
            "https://staging-mcp.trygoat.ai"
        );
        assert!(
            validate_trusted_remote_mcp_gateway_url(
                "https://other.trygoat.ai",
                Some("https://staging-mcp.trygoat.ai")
            )
            .is_err()
        );
    }

    #[test]
    fn redacts_g2mcp_tokens() {
        let raw = "Authorization: Bearer g2mcp_grt123.abcdefghijklmnopqrstuvwxyz0123456789 failed";
        let redacted = redact_remote_mcp_tokens(raw);
        assert!(!redacted.contains("g2mcp_grt123"));
        assert!(redacted.contains("[REDACTED_G2MCP_TOKEN]"));

        // Boundary cases: short secret (<8) untouched, max id (64) redacted, overlong id (65) untouched,
        // repeated prefixes and surrounding UTF-8 handled cleanly.
        assert_eq!(
            redact_remote_mcp_tokens("g2mcp_a.1234567"),
            "g2mcp_a.1234567"
        );
        assert_eq!(
            redact_remote_mcp_tokens(&format!("토큰 g2mcp_{}.12345678 끝", "a".repeat(64))),
            "토큰 [REDACTED_G2MCP_TOKEN] 끝"
        );
        let overlong = format!("g2mcp_{}.12345678", "a".repeat(65));
        assert_eq!(redact_remote_mcp_tokens(&overlong), overlong);
        assert_eq!(
            redact_remote_mcp_tokens("g2mcp_bad.short g2mcp_ok-1.secret_99"),
            "g2mcp_bad.short [REDACTED_G2MCP_TOKEN]"
        );

        // Regression test (C4 P1): repeated `g2mcp_` prefixes must scan in linear time
        // (ID scan capped at 65 bytes) while still redacting a valid token at the tail.
        let repeated = format!("{} g2mcp_tail.secret1234", "g2mcp_".repeat(16_384));
        let expected = format!("{} [REDACTED_G2MCP_TOKEN]", "g2mcp_".repeat(16_384));
        assert_eq!(redact_remote_mcp_tokens(&repeated), expected);
    }
}
