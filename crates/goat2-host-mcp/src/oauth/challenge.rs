//! Dynamic mid-tool MCP OAuth challenge parsing, strict metadata URL validation, and typed
//! re-authentication handoff actions (RFC 6750 / RFC 9728 / MCP Auth Spec).
//!
//! Secret & SSRF rules:
//! - Untrusted header text (`error_description`, `realm`) is stripped of control characters,
//!   length-bounded, and passed through `goat2_secret_redaction::redact_text`.
//! - `resource_metadata` URLs are accepted only over HTTPS or loopback HTTP (`127.0.0.1`, `[::1]`,
//!   `localhost`) when the server's [`EndpointPolicy`] permits loopback; private RFC1918/CGNAT/ULA
//!   and forbidden/link-local/metadata IP literals are always rejected fail-closed.

use std::collections::HashMap;

use reqwest::header::{HeaderMap, WWW_AUTHENTICATE};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::net_guard::{EndpointPolicy, IpClass, classify_ip};

/// Maximum number of active mid-tool OAuth challenges retained in memory.
pub const MAX_PENDING_CHALLENGES: usize = 128;
/// How long a recorded mid-tool challenge stays valid for a follow-up `begin_login`.
pub const CHALLENGE_TTL_MS: i64 = 15 * 60 * 1000;

const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_URL_BYTES: usize = 2_048;
const MAX_ERROR_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 256;
const MAX_REALM_CHARS: usize = 128;
const MAX_SCOPES: usize = 64;
const MAX_SCOPE_LEN: usize = 128;

/// Why a challenge's `resource_metadata` URL was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataUrlRejection {
    Malformed,
    UnsupportedScheme,
    InsecureScheme,
    LoopbackNotAllowed,
    PrivateOrForbiddenAddress,
}

/// Parsed, sanitized RFC 6750 / RFC 9728 `Bearer` challenge from an upstream MCP response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthChallenge {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_metadata: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm: Option<String>,
    #[serde(default)]
    pub rejected_resource_metadata: bool,
}

impl McpOAuthChallenge {
    /// Whether the upstream server explicitly asked for stepped-up OAuth scopes.
    pub fn is_insufficient_scope(&self) -> bool {
        self.error.as_deref() == Some("insufficient_scope")
    }

    /// Builds a typed re-authentication handoff action for callers/engines instead of an opaque
    /// HTTP 401/403 failure.
    pub fn reauth_action(&self, server: &str, account_id: Option<&str>) -> McpOAuthReauthAction {
        McpOAuthReauthAction {
            kind: "mcp_oauth_reauth",
            server: server.to_owned(),
            account_id: account_id.map(str::to_owned),
            error: self.error.clone(),
            resource_metadata: self.resource_metadata.clone(),
            required_scopes: self.scopes.clone(),
            retry_after_auth: true,
        }
    }
}

/// Typed re-authentication/handoff action returned in MCP gateway error payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthReauthAction {
    pub kind: &'static str,
    pub server: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_metadata: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_scopes: Vec<String>,
    pub retry_after_auth: bool,
}

impl McpOAuthReauthAction {
    /// Fallback typed action when a 401/sign-in error occurred without a parsed challenge header.
    pub fn sign_in(server: &str, account_id: Option<&str>) -> Self {
        Self {
            kind: "mcp_oauth_reauth",
            server: server.to_owned(),
            account_id: account_id.map(str::to_owned),
            error: None,
            resource_metadata: None,
            required_scopes: Vec::new(),
            retry_after_auth: true,
        }
    }
}

/// Strictly validates a `resource_metadata` URL from an untrusted `WWW-Authenticate` header.
///
/// - Rejects control chars, whitespace, userinfo, raw `@` in authority, and `#fragment`.
/// - Accepts `https://` for public hosts (and loopback when `policy.allow_loopback` is true).
/// - Accepts `http://` strictly for literal loopback (`127.0.0.1`, `[::1]`, `localhost`) when
///   `policy.allow_loopback` is true.
/// - Always rejects private RFC1918/CGNAT/ULA and forbidden/link-local/metadata IP literals as
///   well as `.local` / `.internal` hostnames.
pub fn validate_challenge_metadata_url(
    raw: &str,
    policy: EndpointPolicy,
) -> Result<String, MetadataUrlRejection> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_URL_BYTES
        || goat2_contracts::has_control_or_outer_whitespace(raw)
        || trimmed.chars().any(char::is_whitespace)
        || goat2_contracts::url_has_raw_userinfo_at(trimmed)
    {
        return Err(MetadataUrlRejection::Malformed);
    }
    let parsed = Url::parse(trimmed).map_err(|_| MetadataUrlRejection::Malformed)?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err(MetadataUrlRejection::Malformed);
    }
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(MetadataUrlRejection::UnsupportedScheme);
    }
    let host = parsed.host().ok_or(MetadataUrlRejection::Malformed)?;
    let is_loopback_host = match &host {
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
    };

    if parsed.scheme() == "http" {
        if !is_loopback_host {
            return Err(MetadataUrlRejection::InsecureScheme);
        }
        if !policy.allow_loopback {
            return Err(MetadataUrlRejection::LoopbackNotAllowed);
        }
    }

    match host {
        Host::Ipv4(ip) => match classify_ip(std::net::IpAddr::V4(ip)) {
            IpClass::Public => {}
            IpClass::Loopback if policy.allow_loopback => {}
            IpClass::Loopback => return Err(MetadataUrlRejection::LoopbackNotAllowed),
            IpClass::Private | IpClass::Forbidden => {
                return Err(MetadataUrlRejection::PrivateOrForbiddenAddress);
            }
        },
        Host::Ipv6(ip) => match classify_ip(std::net::IpAddr::V6(ip)) {
            IpClass::Public => {}
            IpClass::Loopback if policy.allow_loopback => {}
            IpClass::Loopback => return Err(MetadataUrlRejection::LoopbackNotAllowed),
            IpClass::Private | IpClass::Forbidden => {
                return Err(MetadataUrlRejection::PrivateOrForbiddenAddress);
            }
        },
        Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty() {
                return Err(MetadataUrlRejection::Malformed);
            }
            if lower == "localhost" || lower.ends_with(".localhost") {
                if !policy.allow_loopback {
                    return Err(MetadataUrlRejection::LoopbackNotAllowed);
                }
            } else if lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower.ends_with(".home.arpa")
            {
                return Err(MetadataUrlRejection::PrivateOrForbiddenAddress);
            }
        }
    }

    Ok(parsed.to_string())
}

/// Parses all `WWW-Authenticate` headers on an upstream response and extracts the first valid
/// RFC 6750 / RFC 9728 `Bearer` challenge.
pub fn parse_bearer_challenge_headers(
    headers: &HeaderMap,
    policy: EndpointPolicy,
) -> Option<McpOAuthChallenge> {
    for value in headers.get_all(WWW_AUTHENTICATE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        if let Some(challenge) = parse_bearer_challenge(raw, policy) {
            return Some(challenge);
        }
    }
    None
}

/// Parses one `WWW-Authenticate` header value (possibly containing multiple comma-separated auth
/// challenges) and extracts its `Bearer` challenge parameters.
pub fn parse_bearer_challenge(raw: &str, policy: EndpointPolicy) -> Option<McpOAuthChallenge> {
    if raw.len() > MAX_HEADER_BYTES {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        skip_ows_and_commas(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        let scheme_start = i;
        while i < bytes.len() && is_token_char(bytes[i]) {
            i += 1;
        }
        let scheme = &raw[scheme_start..i];
        if scheme.is_empty() {
            // Advance by a full UTF-8 scalar value so multi-byte characters never split a boundary.
            i += raw[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        skip_ows(bytes, &mut i);
        let is_bearer = scheme.eq_ignore_ascii_case("bearer");

        // Handle bare `Bearer` with no parameters or next challenge immediately following.
        if i >= bytes.len() || bytes[i] == b',' {
            if is_bearer {
                return Some(McpOAuthChallenge {
                    error: None,
                    error_description: None,
                    resource_metadata: None,
                    scopes: Vec::new(),
                    realm: None,
                    rejected_resource_metadata: false,
                });
            }
            continue;
        }

        let mut params: Vec<(String, String)> = Vec::new();
        let mut parsed_any = false;
        while i < bytes.len() {
            skip_ows_and_commas(bytes, &mut i);
            if i >= bytes.len() {
                break;
            }
            let checkpoint = i;
            let key_start = i;
            while i < bytes.len() && is_token_char(bytes[i]) {
                i += 1;
            }
            let key = &raw[key_start..i];
            if key.is_empty() {
                i += raw[i..].chars().next().map_or(1, char::len_utf8);
                break;
            }
            let after_key = i;
            skip_ows(bytes, &mut i);
            if i >= bytes.len() || bytes[i] != b'=' {
                // This token is the start of the next challenge scheme (e.g. `Basic ..., Bearer ...`).
                if parsed_any {
                    i = checkpoint;
                    break;
                }
                // Token68 single-value challenge (e.g. `Bearer <token68>`) or another scheme's arg.
                i = after_key;
                while i < bytes.len() && bytes[i] != b',' {
                    i += 1;
                }
                break;
            }
            i += 1; // consume '='
            skip_ows(bytes, &mut i);
            let value = if i < bytes.len() && bytes[i] == b'"' {
                parse_quoted_string(raw, &mut i)?
            } else {
                let val_start = i;
                while i < bytes.len() && is_token_char(bytes[i]) {
                    i += 1;
                }
                raw[val_start..i].to_owned()
            };
            parsed_any = true;
            if is_bearer {
                params.push((key.to_ascii_lowercase(), value));
            }
            skip_ows(bytes, &mut i);
            if i < bytes.len() && bytes[i] == b',' {
                i += 1;
            } else {
                break;
            }
        }

        if is_bearer {
            return Some(build_challenge(&params, policy));
        }
    }

    None
}

fn build_challenge(params: &[(String, String)], policy: EndpointPolicy) -> McpOAuthChallenge {
    let mut error = None;
    let mut error_description = None;
    let mut realm = None;
    let mut scopes = Vec::new();
    let mut resource_metadata = None;
    let mut rejected_resource_metadata = false;

    for (key, value) in params {
        match key.as_str() {
            "error" if error.is_none() => {
                let cleaned = sanitize_token(value, MAX_ERROR_CHARS);
                if !cleaned.is_empty() {
                    error = Some(cleaned.to_ascii_lowercase());
                }
            }
            "error_description" if error_description.is_none() => {
                let cleaned = sanitize_text(value, MAX_DESCRIPTION_CHARS);
                if !cleaned.is_empty() {
                    error_description = Some(goat2_secret_redaction::redact_text(&cleaned));
                }
            }
            "realm" if realm.is_none() => {
                let cleaned = sanitize_text(value, MAX_REALM_CHARS);
                if !cleaned.is_empty() {
                    realm = Some(goat2_secret_redaction::redact_text(&cleaned));
                }
            }
            "scope" if scopes.is_empty() => {
                scopes = parse_scopes(value);
            }
            "resource_metadata" if resource_metadata.is_none() && !rejected_resource_metadata => {
                match validate_challenge_metadata_url(value, policy) {
                    Ok(valid) => resource_metadata = Some(valid),
                    Err(_) => rejected_resource_metadata = true,
                }
            }
            _ => {}
        }
    }

    McpOAuthChallenge {
        error,
        error_description,
        resource_metadata,
        scopes,
        realm,
        rejected_resource_metadata,
    }
}

fn parse_quoted_string(raw: &str, i: &mut usize) -> Option<String> {
    let bytes = raw.as_bytes();
    if *i >= bytes.len() || bytes[*i] != b'"' {
        return None;
    }
    *i += 1; // opening quote
    let mut out = String::new();
    let mut chars = raw[*i..].char_indices();
    while let Some((offset, ch)) = chars.next() {
        if ch == '\\' {
            let (_, escaped) = chars.next()?;
            out.push(escaped);
        } else if ch == '"' {
            *i += offset + 1;
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn skip_ows(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && matches!(bytes[*i], b' ' | b'\t') {
        *i += 1;
    }
}

fn skip_ows_and_commas(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && matches!(bytes[*i], b' ' | b'\t' | b',') {
        *i += 1;
    }
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn sanitize_token(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .take(max_chars)
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect()
}

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn is_rfc6749_scope_token(scope: &str) -> bool {
    !scope.is_empty()
        && scope.len() <= MAX_SCOPE_LEN
        && scope
            .bytes()
            .all(|b| b == 0x21 || (0x23..=0x5B).contains(&b) || (0x5D..=0x7E).contains(&b))
}

fn parse_scopes(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(' ') {
        if out.len() >= MAX_SCOPES {
            break;
        }
        if is_rfc6749_scope_token(part) && !out.iter().any(|s: &String| s == part) {
            out.push(part.to_owned());
        }
    }
    out
}

/// Unions scope lists while preserving order and deduplicating.
pub fn merge_scopes(base: &[String], extra: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for scope in base.iter().chain(extra.iter()) {
        if out.len() >= MAX_SCOPES {
            break;
        }
        if is_rfc6749_scope_token(scope) && !out.iter().any(|existing| existing == scope) {
            out.push(scope.clone());
        }
    }
    out
}

#[derive(Debug, Clone)]
struct StoredChallenge {
    server_url: String,
    challenge: McpOAuthChallenge,
    recorded_at_ms: i64,
}

/// Bounded in-memory store of active mid-tool OAuth challenges keyed by `oauth_storage_key`.
#[derive(Debug, Default)]
pub(crate) struct PendingChallengeStore {
    entries: HashMap<String, StoredChallenge>,
}

impl PendingChallengeStore {
    pub(crate) fn record(
        &mut self,
        storage_key: String,
        server_url: String,
        challenge: McpOAuthChallenge,
        now_ms: i64,
    ) {
        self.prune_expired(now_ms);
        if self.entries.len() >= MAX_PENDING_CHALLENGES
            && !self.entries.contains_key(&storage_key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.recorded_at_ms)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(
            storage_key,
            StoredChallenge {
                server_url,
                challenge,
                recorded_at_ms: now_ms,
            },
        );
    }

    pub(crate) fn get_for_url(
        &mut self,
        storage_key: &str,
        server_url: &str,
        now_ms: i64,
    ) -> Option<McpOAuthChallenge> {
        self.prune_expired(now_ms);
        let entry = self.entries.get(storage_key)?;
        if entry.server_url != server_url {
            self.entries.remove(storage_key);
            return None;
        }
        Some(entry.challenge.clone())
    }

    pub(crate) fn remove(&mut self, storage_key: &str) {
        self.entries.remove(storage_key);
    }

    pub(crate) fn remove_server_all(&mut self, server: &str) {
        let acct_prefix = format!("{server}#account-");
        self.entries
            .retain(|k, _| k != server && !k.starts_with(&acct_prefix));
    }

    fn prune_expired(&mut self, now_ms: i64) {
        self.entries
            .retain(|_, entry| now_ms.saturating_sub(entry.recorded_at_ms) <= CHALLENGE_TTL_MS);
    }
}
