//! `GET /help/docs`: the user guides bundled with the host, for the Help dialog.
//!
//! The renderer calls it cross-origin (`goat2://app`, the Vite dev server) with a bearer token, so the
//! route answers the CORS preflight through the host's [`HttpGuard`] and every answer (refusals too)
//! carries the allowed origin. The guides hold no secret, so [`crate::http_wire::snapshot`] gives them
//! an `ETag` and zstd.

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::json;

use crate::account_http::{attach_origin_cors, auth_ok, cors_preflight_response};
use crate::http_guard::HttpGuard;

#[derive(Clone)]
struct HelpDocsState {
    ui_token: String,
    guard: HttpGuard,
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
    cors_preflight_response(
        &state.guard,
        &headers,
        "GET, OPTIONS",
        "authorization, content-type",
    )
}

async fn handle_docs(State(state): State<HelpDocsState>, headers: HeaderMap) -> Response {
    let mut response = if auth_ok(&headers, &state.ui_token) {
        axum::Json(json!({ "docs": goat2_host_ports::mcp::docs::USER_GUIDE_DOCS })).into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    };
    // This answer may be cached, so one without an origin says too that it depends on the origin.
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Origin"));
    attach_origin_cors(&state.guard, &headers, &mut response);
    response
}
