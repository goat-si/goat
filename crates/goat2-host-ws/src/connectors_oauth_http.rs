//! Owner-phone connector OAuth login, callback-URL paste completion, and revoke handlers.
//!
//! Security & UX invariants:
//! - Explicit `GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI` overrides must be strict `https://` URLs with
//!   a valid non-virtual host and no credentials, query string, fragment, or control characters
//!   (OAuth 2.1 §2.3.1 / RFC 6749 §3.1.2).
//! - Unconfigured stock hosts (desktop, CLI service, scratch Dev host) resolve their verified
//!   loopback HTTP port (`bound_port` -> `http_guard` -> mode-0600 `host.json` via
//!   [crate::ws::phone::live_host_bound_port]) to `http://127.0.0.1:<port>/api/mcp/oauth/callback`
//!   (RFC 8252 §7.3). Simulators and `adb reverse` emulators finish automatically via
//!   `GET /api/mcp/oauth/callback` -> `<mobileScheme>://oauth/connector-callback?state=...&result=...`;
//!   real phones whose browser cannot reach the computer's loopback port finish via
//!   `POST /api/connectors/oauth/complete` with either `{ callbackUrl }` (preserving RFC 9207 `iss`)
//!   or legacy `{ state, code, iss?, error? }`.
//! - Never logs or echoes raw authorization codes, state tokens, or pasted callback URLs.
//! - Every response carries `Cache-Control: no-store`, `Pragma: no-cache`, and
//!   `X-Content-Type-Options: nosniff`, with zero CORS headers on the Pen phone router.

use std::net::IpAddr;

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{
    MCP_OAUTH_CALLBACK_PATH, McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthRevokeRequest,
};
use goat2_host_ports::mcp_oauth::McpOAuthCallback;
use serde::Deserialize;
use serde_json::json;

use crate::account_http::json_response;

use super::{ConnectorsHttpState, finish, read_json, reject_remote_mutation};

pub(super) const MOBILE_OAUTH_REDIRECT_URI_ENV: &str = "GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI";
const MAX_REDIRECT_URI_BYTES: usize = 2048;
const MAX_PASTED_CALLBACK_URL_BYTES: usize = 8192;
const MAX_CALLBACK_PARAM_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PhoneOAuthCallbackMode {
    HostedHttps,
    HostLoopback,
}

impl PhoneOAuthCallbackMode {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::HostedHttps => "https",
            Self::HostLoopback => "loopback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedPhoneOAuthRedirect {
    pub(super) uri: String,
    pub(super) mode: PhoneOAuthCallbackMode,
}

/// Validates an explicit `GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI` override: strict `https://`,
/// non-empty host (never `pen.local`), no credentials, query string, fragment, whitespace, or
/// ASCII control characters.
pub(super) fn validate_mobile_https_redirect_uri(raw: &str) -> Option<String> {
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_REDIRECT_URI_BYTES
        || trimmed.bytes().any(|b| b.is_ascii_whitespace())
    {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() || host.eq_ignore_ascii_case("pen.local") {
        return None;
    }
    Some(parsed.to_string())
}

/// Resolves the provider `redirect_uri` for phone-initiated connector OAuth.
///
/// Priority:
/// 1. Validated explicit HTTPS override (`GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI`).
/// 2. Verified loopback HTTP port of this running host (`bound_port` -> `guard_port` -> `disk_port`).
pub(super) fn resolve_phone_oauth_redirect(
    env_override: Option<&str>,
    bound_port: Option<u16>,
    guard_port: Option<u16>,
    disk_port: impl FnOnce() -> Option<u16>,
) -> Option<ResolvedPhoneOAuthRedirect> {
    if let Some(raw) = env_override.map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(uri) = validate_mobile_https_redirect_uri(raw) {
            return Some(ResolvedPhoneOAuthRedirect {
                uri,
                mode: PhoneOAuthCallbackMode::HostedHttps,
            });
        }
        tracing::warn!(
            "ignoring invalid GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI (must be an https:// URL without credentials, query, or fragment)"
        );
    }
    let port = bound_port
        .filter(|&p| p != 0)
        .or_else(|| guard_port.filter(|&p| p != 0))
        .or_else(|| disk_port().filter(|&p| p != 0))?;
    Some(ResolvedPhoneOAuthRedirect {
        uri: format!("http://127.0.0.1:{port}{MCP_OAUTH_CALLBACK_PATH}"),
        mode: PhoneOAuthCallbackMode::HostLoopback,
    })
}

fn oauth_error_status(code: McpOAuthErrorCode) -> StatusCode {
    match code {
        McpOAuthErrorCode::InvalidRequest
        | McpOAuthErrorCode::NotHttpServer
        | McpOAuthErrorCode::InvalidState
        | McpOAuthErrorCode::AccessDenied
        | McpOAuthErrorCode::IssuerMismatch => StatusCode::BAD_REQUEST,
        McpOAuthErrorCode::StoreLocked => StatusCode::LOCKED,
        McpOAuthErrorCode::TooManySignIns => StatusCode::TOO_MANY_REQUESTS,
        McpOAuthErrorCode::Store => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_GATEWAY,
    }
}

pub(super) async fn post_phone_oauth_login(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: McpOAuthLoginRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(api) = s.host.mcp_oauth_api() else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "code": "oauth_unavailable", "message": "OAuth broker unavailable." }),
            ),
        );
    };
    let env_override = std::env::var(MOBILE_OAUTH_REDIRECT_URI_ENV).ok();
    let guard_port = s.http_guard.as_ref().and_then(|g| g.config().bound_port);
    let resolved =
        resolve_phone_oauth_redirect(env_override.as_deref(), s.bound_port, guard_port, || {
            crate::ws::phone::live_host_bound_port(&s.data_dir, &s.host.ui_token())
        });
    let Some(resolved) = resolved else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::PRECONDITION_FAILED,
                json!({
                    "code": "mobile_oauth_redirect_unconfigured",
                    "message": "This computer cannot receive mobile sign-in callbacks right now. Complete sign-in on GOAT Desktop, or paste the callback URL in the manual completion fallback."
                }),
            ),
        );
    };
    match api.begin_login(req, &resolved.uri).await {
        Ok(res) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::OK,
                json!({
                    "server": res.server,
                    "authorizationUrl": res.authorization_url,
                    "expiresAtMs": res.expires_at_ms,
                    "callbackMode": resolved.mode.as_str(),
                    "pasteCallbackSupported": true,
                }),
            ),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                oauth_error_status(err),
                json!({ "error": err, "message": err.message() }),
            ),
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PhoneOAuthCompleteRequest {
    /// Full callback URL pasted from the phone browser (supports both loopback and HTTPS callbacks,
    /// and preserves RFC 9207 `iss`).
    #[serde(default)]
    callback_url: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    iss: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

fn is_loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

fn sanitize_param(
    value: Option<String>,
    trim_whitespace: bool,
) -> Result<Option<String>, (&'static str, &'static str)> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let s = if trim_whitespace {
        raw.trim()
    } else {
        raw.as_str()
    };
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() > MAX_CALLBACK_PARAM_BYTES || s.bytes().any(|b| b.is_ascii_control()) {
        return Err((
            "invalid_callback_input",
            "OAuth callback parameter is malformed.",
        ));
    }
    Ok(Some(s.to_owned()))
}

fn parse_pasted_callback_url(
    raw_url: &str,
) -> Result<McpOAuthCallback, (&'static str, &'static str)> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_PASTED_CALLBACK_URL_BYTES
        || trimmed.bytes().any(|b| b.is_ascii_control())
    {
        return Err(("invalid_callback_url", "Callback URL is malformed."));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|_| ("invalid_callback_url", "Callback URL is not a valid URL."))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err((
            "invalid_callback_url",
            "Callback URL must not contain credentials.",
        ));
    }
    match parsed.scheme() {
        "https" => {
            let Some(host) = parsed.host_str() else {
                return Err(("invalid_callback_url", "Callback URL must include a host."));
            };
            if host.is_empty() || host.eq_ignore_ascii_case("pen.local") {
                return Err(("invalid_callback_url", "Callback URL host is not allowed."));
            }
        }
        "http" => {
            if !is_loopback_host(&parsed) {
                return Err((
                    "invalid_callback_url",
                    "Plain HTTP callback URLs are allowed only for loopback addresses.",
                ));
            }
        }
        _ => {
            return Err((
                "invalid_callback_url",
                "Callback URL must use https:// or loopback http://.",
            ));
        }
    }

    let mut state: Option<String> = None;
    let mut code: Option<String> = None;
    let mut iss: Option<String> = None;
    let mut error: Option<String> = None;

    for (key, value) in parsed.query_pairs() {
        let target = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "iss" => &mut iss,
            "error" => &mut error,
            _ => continue,
        };
        if target.is_some() {
            return Err((
                "duplicate_callback_param",
                "Callback URL contains duplicate OAuth parameters.",
            ));
        }
        *target = Some(value.into_owned());
    }

    let state = sanitize_param(state, true)?;
    let code = sanitize_param(code, true)?;
    // RFC 9207 §2.4 compares `iss` verbatim; do not trim or normalize trailing slashes.
    let iss = sanitize_param(iss, false)?;
    let error = sanitize_param(error, true)?;

    if state.is_none() || (code.is_none() && error.is_none()) {
        return Err((
            "invalid_callback_url",
            "Callback URL must include state and either code or error.",
        ));
    }

    Ok(McpOAuthCallback {
        state,
        code,
        iss,
        error,
    })
}

pub(super) fn parse_phone_oauth_complete_request(
    req: PhoneOAuthCompleteRequest,
) -> Result<McpOAuthCallback, (&'static str, &'static str)> {
    if req
        .callback_url
        .as_deref()
        .is_some_and(|raw| raw.bytes().any(|b| b.is_ascii_control()))
    {
        return Err(("invalid_callback_url", "Callback URL is malformed."));
    }
    let callback_url = req
        .callback_url
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let has_explicit_fields = req.state.as_deref().is_some_and(|v| !v.trim().is_empty())
        || req.code.as_deref().is_some_and(|v| !v.trim().is_empty())
        || req.iss.as_deref().is_some_and(|v| !v.is_empty())
        || req.error.as_deref().is_some_and(|v| !v.trim().is_empty());

    if let Some(raw_url) = callback_url {
        if has_explicit_fields {
            return Err((
                "invalid_callback_input",
                "Provide either callbackUrl or explicit state/code fields, not both.",
            ));
        }
        return parse_pasted_callback_url(&raw_url);
    }

    let state = sanitize_param(req.state, true)?;
    let code = sanitize_param(req.code, true)?;
    let iss = sanitize_param(req.iss, false)?;
    let error = sanitize_param(req.error, true)?;
    if state.is_none() || (code.is_none() && error.is_none()) {
        return Err((
            "invalid_callback_input",
            "OAuth state and either authorization code or error are required.",
        ));
    }
    Ok(McpOAuthCallback {
        state,
        code,
        iss,
        error,
    })
}

pub(super) async fn post_phone_oauth_complete(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: PhoneOAuthCompleteRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let cb = match parse_phone_oauth_complete_request(req) {
        Ok(cb) => cb,
        Err((code, message)) => {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "code": code, "message": message }),
                ),
            );
        }
    };
    let Some(api) = s.host.mcp_oauth_api() else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "code": "oauth_unavailable", "message": "OAuth broker unavailable." }),
            ),
        );
    };
    let raw_state = cb.state.clone();
    let outcome = api.complete_login(cb).await;
    if let Some(st) = raw_state.as_deref() {
        let _ = api.take_mobile_return_scheme(st);
    }
    match outcome {
        Ok(server) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::OK,
                json!({ "server": server, "connected": true }),
            ),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                oauth_error_status(err),
                json!({ "error": err, "message": err.message() }),
            ),
        ),
    }
}

pub(super) async fn post_phone_oauth_revoke(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: McpOAuthRevokeRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(api) = s.host.mcp_oauth_api() else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "code": "oauth_unavailable", "message": "OAuth broker unavailable." }),
            ),
        );
    };
    match api
        .revoke_account(&req.server, req.account_id.as_deref())
        .await
    {
        Ok(()) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "revoked": true })),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                oauth_error_status(err),
                json!({ "error": err, "message": err.message() }),
            ),
        ),
    }
}

#[cfg(test)]
#[path = "connectors_oauth_http_tests.rs"]
mod tests;
