//! Authenticated HTTP endpoints for per-thread opt-in auto-resume (Spec L1-P2-03).
//!
//! - `GET /api/threads/auto-resume`: returns `{ "threads": ["thr_..."] }` for this host.
//! - `POST /api/threads/auto-resume`: toggles opt-in for one thread without mutating the
//!   host-wide `autoResumeLimitedThreads` setting.

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use goat2_contracts::ThreadId;
use goat2_host_core::core::Host;
use goat2_host_core::http_guard::HttpGuard;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct AutoResumeHttpState {
    host: Host,
    ui_token: String,
    http_guard: HttpGuard,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToggleBody {
    thread_id: String,
    enabled: bool,
}

fn auth_ok(headers: &HeaderMap, ui_token: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|given| goat2_host_kit::util::token_eq(given, ui_token))
}

fn attach_cors(guard: &HttpGuard, headers: &HeaderMap, resp: &mut Response) {
    if let Some(origin) = guard.allowed_origin_header(headers) {
        resp.headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        resp.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Origin"));
    }
}

fn respond(
    guard: &HttpGuard,
    headers: &HeaderMap,
    status: StatusCode,
    body: serde_json::Value,
) -> Response {
    let mut resp = (status, axum::Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    attach_cors(guard, headers, &mut resp);
    resp
}

async fn get_opted_in(State(state): State<AutoResumeHttpState>, headers: HeaderMap) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return respond(
            &state.http_guard,
            &headers,
            StatusCode::UNAUTHORIZED,
            json!({ "error": { "code": "unauthorized", "message": "Invalid or missing UI token." } }),
        );
    }
    match crate::auto_resume::list_opted_in_threads_for_host(&state.host) {
        Ok(threads) => respond(
            &state.http_guard,
            &headers,
            StatusCode::OK,
            json!({ "threads": threads }),
        ),
        Err(goat2_thread_store::limit_auto_resume::LimitAutoResumeError::InvalidThreadId(msg)) => {
            respond(
                &state.http_guard,
                &headers,
                StatusCode::NOT_FOUND,
                json!({ "error": { "code": "not_found", "message": msg } }),
            )
        }
        Err(err) => respond(
            &state.http_guard,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": { "code": "internal", "message": err.to_string() } }),
        ),
    }
}

async fn post_toggle(
    State(state): State<AutoResumeHttpState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return respond(
            &state.http_guard,
            &headers,
            StatusCode::UNAUTHORIZED,
            json!({ "error": { "code": "unauthorized", "message": "Invalid or missing UI token." } }),
        );
    }
    let parsed: ToggleBody = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            return respond(
                &state.http_guard,
                &headers,
                StatusCode::BAD_REQUEST,
                json!({ "error": { "code": "invalid_request", "message": "request body must be { threadId, enabled }" } }),
            );
        }
    };
    let trimmed = parsed.thread_id.trim();
    if trimmed.is_empty() {
        return respond(
            &state.http_guard,
            &headers,
            StatusCode::BAD_REQUEST,
            json!({ "error": { "code": "invalid_request", "message": "threadId must not be empty" } }),
        );
    }
    let tid = ThreadId::from(trimmed);
    match crate::auto_resume::set_thread_opt_in_for_host(&state.host, &tid, parsed.enabled) {
        Ok(status) => respond(
            &state.http_guard,
            &headers,
            StatusCode::OK,
            serde_json::to_value(status).unwrap_or_else(|_| json!({})),
        ),
        Err(goat2_thread_store::limit_auto_resume::LimitAutoResumeError::InvalidThreadId(msg)) => {
            respond(
                &state.http_guard,
                &headers,
                StatusCode::NOT_FOUND,
                json!({ "error": { "code": "not_found", "message": msg } }),
            )
        }
        Err(err) => respond(
            &state.http_guard,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": { "code": "internal", "message": err.to_string() } }),
        ),
    }
}

async fn preflight(State(state): State<AutoResumeHttpState>, headers: HeaderMap) -> Response {
    if headers.contains_key(header::ORIGIN)
        && state.http_guard.allowed_origin_header(&headers).is_none()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    attach_cors(&state.http_guard, &headers, &mut resp);
    resp.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    resp.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    resp
}

pub fn router(host: Host, ui_token: String, http_guard: HttpGuard) -> Router {
    Router::new()
        .route(
            "/api/threads/auto-resume",
            get(get_opted_in).post(post_toggle).options(preflight),
        )
        .with_state(AutoResumeHttpState {
            host,
            ui_token,
            http_guard,
        })
}
