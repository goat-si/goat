//! `POST /diagnostics/problem-report.zip` (Settings › Developer): the host-built, redacted Problem
//! Report bundle as a `.zip` download (goat2-host-diagnostics `problem_report_zip`).
//!
//! The renderer calls it cross-origin (`goat2://app`, the Vite dev server) with a bearer token, so the
//! route answers the CORS preflight through the host's [`HttpGuard`] and every answer (refusals too)
//! carries the allowed origin and `no-store`. The body is read here, bounded like the JSON route,
//! so a malformed request is refused with those headers as well.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::diagnostics::{
    MAX_PROBLEM_REPORT_BODY_BYTES, PROBLEM_REPORT_ZIP_CONTENT_TYPE, ProblemReportRequest,
    build_problem_report_zip, problem_report_zip_file_name,
};
use crate::http_guard::HttpGuard;

/// The route's path.
pub const PROBLEM_REPORT_ZIP_PATH: &str = "/diagnostics/problem-report.zip";

#[derive(Clone)]
struct ZipState {
    host: Arc<dyn WsHost>,
    ui_token: String,
    guard: HttpGuard,
}

pub(crate) fn router(host: Arc<dyn WsHost>, ui_token: String, guard: HttpGuard) -> Router {
    Router::new()
        .route(
            PROBLEM_REPORT_ZIP_PATH,
            post(handle_zip).options(handle_preflight),
        )
        .with_state(ZipState {
            host,
            ui_token,
            guard,
        })
}

async fn handle_preflight(State(state): State<ZipState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.guard,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    )
}

async fn handle_zip(State(state): State<ZipState>, headers: HeaderMap, body: Body) -> Response {
    let mut response = zip_response(&state, &headers, body).await;
    attach_no_store_headers(&mut response);
    attach_origin_cors(&state.guard, &headers, &mut response);
    response
}

async fn zip_response(state: &ZipState, headers: &HeaderMap, body: Body) -> Response {
    if !auth_ok(headers, &state.ui_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let bytes = match read_bounded_body(headers, body, MAX_PROBLEM_REPORT_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(refused) => return *refused,
    };
    let request: ProblemReportRequest = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(err) => {
            return json_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": err.to_string() }),
            );
        }
    };
    if let Err(err) = request.validate() {
        return json_response(StatusCode::BAD_REQUEST, json!({ "error": err.to_string() }));
    }
    let Some(bundle) = state.host.build_problem_report(request).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match build_problem_report_zip(&bundle) {
        Ok(zip) => {
            let mut response = zip.into_response();
            let h = response.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(PROBLEM_REPORT_ZIP_CONTENT_TYPE),
            );
            // The name holds only [A-Za-z0-9_-] and the fixed prefix and suffix.
            if let Ok(value) = HeaderValue::from_str(&format!(
                "attachment; filename=\"{}\"",
                problem_report_zip_file_name(&bundle)
            )) {
                h.insert(header::CONTENT_DISPOSITION, value);
            }
            // A cross-origin renderer reads the file name only when the response exposes it.
            h.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static("content-disposition"),
            );
            response
        }
        Err(err) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": err.to_string() }),
        ),
    }
}
