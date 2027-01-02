//! Local-UI authenticated HTTP RPCs for consent-gated, origin-scoped browser state handoff:
//! - `POST /api/browser/state-handoff/consent`: registers a human-approved, origin-scoped consent
//! - `POST /api/browser/state-handoff/consent/revoke`: revokes a registered consent immediately
//! - `POST /api/browser/state-handoff/export`: exports an opaque sealed state handle (zero plaintext)
//! - `POST /api/browser/state-handoff/import`: imports sealed state into a consented target tab
//!
//! Security invariants:
//! - Constant-time Bearer `ui_token` verification and `HttpGuard` Origin check run BEFORE reading
//!   any request body. MCP tools never receive `ui_token` and instead route consent through the
//!   host's approval-card flow; note that on the local machine `ui_token` is stored in `host.json`
//!   under the local OS user's permissions.
//! - Every response carries `Cache-Control: no-store`, `Pragma: no-cache`, and
//!   `X-Content-Type-Options: nosniff`.
//! - Zero raw cookie or storage values appear in responses, errors, or logs.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use goat2_contracts::ThreadId;
use goat2_host_screen::direct_cdp::state_handoff::StateHandoffOp;
use goat2_host_screen::screen::state_handoff::{
    BrowserStateHandoffError, BrowserStateImportSource, DEFAULT_STATE_HANDOFF_TTL_MS,
};
use goat2_host_secrets::state_seal::SealedBrowserStateEnvelope;
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;

use crate::account_http::{json_response, read_bounded_body};
use crate::api::WsHost;
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, check_bearer_auth, error_json, finish_no_store,
    preflight,
};
use crate::http_guard::HttpGuard;

const CONSENT_PATH: &str = "/api/browser/state-handoff/consent";
const REVOKE_PATH: &str = "/api/browser/state-handoff/consent/revoke";
const EXPORT_PATH: &str = "/api/browser/state-handoff/export";
const IMPORT_PATH: &str = "/api/browser/state-handoff/import";
const MAX_BODY_BYTES: usize = 256 * 1024;
const DEFAULT_OP_TIMEOUT_MS: u64 = 15_000;
const MAX_OP_TIMEOUT_MS: u64 = 60_000;

#[derive(Clone)]
struct BrowserStateHttpState {
    host: Arc<dyn WsHost>,
    ui_token: String,
    http_guard: HttpGuard,
}

impl HttpSurfaceGuard for BrowserStateHttpState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Nested;
    const UNAUTHORIZED: &'static str = "Invalid or missing authorization token.";
    fn http_guard(&self) -> Option<&HttpGuard> {
        Some(&self.http_guard)
    }
    fn ui_token(&self) -> Option<&str> {
        Some(&self.ui_token)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegisterConsentRequest {
    thread_id: String,
    op: StateHandoffOp,
    origins: Vec<String>,
    #[serde(default = "default_true")]
    include_cookies: bool,
    #[serde(default)]
    include_storage: bool,
    #[serde(default)]
    ttl_ms: Option<u64>,
    #[serde(default)]
    consent_id: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevokeConsentRequest {
    consent_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportStateRequest {
    thread_id: String,
    tab_id: String,
    consent_id: String,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportStateRequest {
    thread_id: String,
    tab_id: String,
    consent_id: String,
    #[serde(default)]
    state_handle: Option<String>,
    #[serde(default)]
    sealed_state: Option<SealedBrowserStateEnvelope>,
    #[serde(default)]
    navigate_url: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

pub fn router(host: Arc<dyn WsHost>, ui_token: String, http_guard: HttpGuard) -> Router {
    let state = BrowserStateHttpState {
        host,
        ui_token,
        http_guard,
    };
    Router::new()
        .route(CONSENT_PATH, post(register_consent).options(allow_post))
        .route(REVOKE_PATH, post(revoke_consent).options(allow_post))
        .route(EXPORT_PATH, post(export_state).options(allow_post))
        .route(IMPORT_PATH, post(import_state).options(allow_post))
        .with_state(state)
}

async fn allow_post(State(state): State<BrowserStateHttpState>, headers: HeaderMap) -> Response {
    preflight(
        &state,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    )
}

fn handoff_error_status(err: &BrowserStateHandoffError) -> StatusCode {
    match err {
        BrowserStateHandoffError::ConsentRequired(_)
        | BrowserStateHandoffError::BlockedHost(_)
        | BrowserStateHandoffError::BrowserDisabled(_)
        | BrowserStateHandoffError::OriginRevoked(_) => StatusCode::FORBIDDEN,
        BrowserStateHandoffError::InvalidParams(_) => StatusCode::BAD_REQUEST,
        BrowserStateHandoffError::TabNotFound(_) => StatusCode::NOT_FOUND,
        BrowserStateHandoffError::BotChallenge(_) => StatusCode::CONFLICT,
        BrowserStateHandoffError::OutcomeUnknown(_) => StatusCode::BAD_GATEWAY,
        BrowserStateHandoffError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn map_handoff_error(
    state: &BrowserStateHttpState,
    headers: &HeaderMap,
    err: BrowserStateHandoffError,
) -> Response {
    error_json(
        state,
        headers,
        handoff_error_status(&err),
        err.wire_code(),
        &err.to_string(),
    )
}

fn op_deadline(timeout_ms: Option<u64>) -> Result<Instant, &'static str> {
    let ms = timeout_ms.unwrap_or(DEFAULT_OP_TIMEOUT_MS);
    if !(1_000..=MAX_OP_TIMEOUT_MS).contains(&ms) {
        return Err("timeoutMs must be between 1000 and 60000.");
    }
    Ok(Instant::now() + Duration::from_millis(ms))
}

async fn parse_json_body<T: serde::de::DeserializeOwned>(
    state: &BrowserStateHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
    let bytes = read_bounded_body(headers, body, MAX_BODY_BYTES)
        .await
        .map_err(|_| {
            error_json(
                state,
                headers,
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Request body exceeded maximum size.",
            )
        })?;
    serde_json::from_slice::<T>(&bytes).map_err(|_| {
        error_json(
            state,
            headers,
            StatusCode::BAD_REQUEST,
            "params_not_allowed",
            "Invalid request payload.",
        )
    })
}

async fn register_consent(
    State(state): State<BrowserStateHttpState>,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let req: RegisterConsentRequest = match parse_json_body(&state, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return Ok(resp),
    };
    if req.thread_id.trim().is_empty() {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "params_not_allowed",
            "threadId must be a non-empty string.",
        ));
    }
    let Some(supervisor) = state.host.desktop_screen_supervisor() else {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Browser automation supervisor is unavailable on this host.",
        ));
    };
    let thread = ThreadId::new(req.thread_id.trim());
    let ttl_ms = req.ttl_ms.unwrap_or(DEFAULT_STATE_HANDOFF_TTL_MS);
    match supervisor.register_state_handoff_consent(
        &thread,
        req.op,
        &req.origins,
        req.include_cookies,
        req.include_storage,
        ttl_ms,
        req.consent_id.as_deref(),
    ) {
        Ok(consent) => Ok(finish_no_store(
            &state,
            &headers,
            json_response(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "consentId": consent.consent_id,
                    "threadId": req.thread_id.trim(),
                    "op": consent.op,
                    "allowedOrigins": consent.allowed_origins,
                    "includeCookies": consent.include_cookies,
                    "includeStorage": consent.include_storage,
                    "expiresAtMs": consent.expires_at_ms,
                }),
            ),
        )),
        Err(err) => Ok(map_handoff_error(&state, &headers, err)),
    }
}

async fn revoke_consent(
    State(state): State<BrowserStateHttpState>,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let req: RevokeConsentRequest = match parse_json_body(&state, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return Ok(resp),
    };
    if req.consent_id.trim().is_empty() {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "params_not_allowed",
            "consentId must be a non-empty string.",
        ));
    }
    let Some(supervisor) = state.host.desktop_screen_supervisor() else {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Browser automation supervisor is unavailable on this host.",
        ));
    };
    let revoked = supervisor.revoke_state_handoff_consent(req.consent_id.trim());
    Ok(finish_no_store(
        &state,
        &headers,
        json_response(StatusCode::OK, json!({ "ok": true, "revoked": revoked })),
    ))
}

async fn export_state(
    State(state): State<BrowserStateHttpState>,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let req: ExportStateRequest = match parse_json_body(&state, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return Ok(resp),
    };
    if req.thread_id.trim().is_empty() || req.tab_id.trim().is_empty() {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "params_not_allowed",
            "threadId and tabId must be non-empty strings.",
        ));
    }
    let deadline = match op_deadline(req.timeout_ms) {
        Ok(d) => d,
        Err(msg) => {
            return Ok(error_json(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "params_not_allowed",
                msg,
            ));
        }
    };
    let Some(supervisor) = state.host.desktop_screen_supervisor() else {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Browser automation supervisor is unavailable on this host.",
        ));
    };
    let thread = ThreadId::new(req.thread_id.trim());
    match supervisor
        .export_browser_state_handle(&thread, req.tab_id.trim(), req.consent_id.trim(), deadline)
        .await
    {
        Ok(receipt) => Ok(finish_no_store(
            &state,
            &headers,
            json_response(StatusCode::OK, json!(receipt)),
        )),
        Err(err) => Ok(map_handoff_error(&state, &headers, err)),
    }
}

async fn import_state(
    State(state): State<BrowserStateHttpState>,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let req: ImportStateRequest = match parse_json_body(&state, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return Ok(resp),
    };
    if req.thread_id.trim().is_empty() || req.tab_id.trim().is_empty() {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "params_not_allowed",
            "threadId and tabId must be non-empty strings.",
        ));
    }
    let source = match (req.state_handle, req.sealed_state) {
        (Some(handle), None) => BrowserStateImportSource::Handle(handle),
        (None, Some(envelope)) => BrowserStateImportSource::SealedEnvelope(envelope),
        _ => {
            return Ok(error_json(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "params_not_allowed",
                "Pass exactly one of stateHandle or sealedState.",
            ));
        }
    };
    let deadline = match op_deadline(req.timeout_ms) {
        Ok(d) => d,
        Err(msg) => {
            return Ok(error_json(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "params_not_allowed",
                msg,
            ));
        }
    };
    let Some(supervisor) = state.host.desktop_screen_supervisor() else {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Browser automation supervisor is unavailable on this host.",
        ));
    };
    let thread = ThreadId::new(req.thread_id.trim());
    match supervisor
        .import_browser_state_handle(
            &thread,
            req.tab_id.trim(),
            req.consent_id.trim(),
            source,
            req.navigate_url.as_deref(),
            deadline,
        )
        .await
    {
        Ok(receipt) => Ok(finish_no_store(
            &state,
            &headers,
            json_response(StatusCode::OK, json!(receipt)),
        )),
        Err(err) => Ok(map_handoff_error(&state, &headers, err)),
    }
}

#[cfg(test)]
#[path = "browser_state_http_tests.rs"]
mod tests;
