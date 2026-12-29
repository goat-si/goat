//! `GET /help/docs`: the user guides bundled with the host, for the Help dialog.
//!
//! The renderer calls it cross-origin (`goat2://app`, the Vite dev server) with a bearer token, so the
//! route answers the CORS preflight through the host's [`HttpGuard`] and every answer (refusals too)
//! carries the allowed origin. The guides hold no secret, so [`crate::http_wire::snapshot`] gives them
//! an `ETag` and zstd.

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::json;

use crate::http_common::{
    ErrorEnvelope, HttpSurfaceGuard, allow_origin, check_bearer_auth, preflight,
};
use crate::http_guard::HttpGuard;

#[derive(Clone)]
struct HelpDocsState {
    ui_token: String,
    guard: HttpGuard,
}

impl HttpSurfaceGuard for HelpDocsState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::StatusOnly;
    fn http_guard(&self) -> Option<&HttpGuard> {
        Some(&self.guard)
    }
    fn ui_token(&self) -> Option<&str> {
        Some(&self.ui_token)
    }
}

pub(crate) fn router(ui_token: String, guard: HttpGuard) -> Router {
    Router::new()
        .route(
            "/help/docs",
            get(handle_docs)
                .options(handle_preflight)
                .layer(axum::middleware::from_fn(crate::http_wire::snapshot)),
        )
        .with_state(HelpDocsState { ui_token, guard })
}

async fn handle_preflight(State(state): State<HelpDocsState>, headers: HeaderMap) -> Response {
    preflight(
        &state,
        &headers,
        "GET, OPTIONS",
        "authorization, content-type",
    )
}

async fn handle_docs(State(state): State<HelpDocsState>, headers: HeaderMap) -> Response {
    let mut response = match check_bearer_auth(&state, &headers) {
        Ok(()) => axum::Json(json!({ "docs": goat2_host_ports::mcp::docs::USER_GUIDE_DOCS }))
            .into_response(),
        Err(refused) => *refused,
    };
    // This answer may be cached, so one without an origin says too that it depends on the origin.
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Origin"));
    allow_origin(&state, &headers, &mut response);
    response
}
