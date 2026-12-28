//! The host-built, redacted Problem Report bundle: `POST /diagnostics/problem-report` as JSON (the
//! Report a Problem dialog) and `POST /diagnostics/problem-report.zip` as a `.zip` download
//! (Settings › Developer, goat2-host-diagnostics `problem_report_zip`).
//!
//! The renderer calls both cross-origin (`goat2://app`, the Vite dev server) with a bearer token, so
//! the routes answer the CORS preflight through the host's [`HttpGuard`] and every answer (refusals
//! too) carries the allowed origin and `no-store`. The body is read here, so a malformed or oversized
//! request is refused with those headers as well.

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
    MAX_PROBLEM_REPORT_BODY_BYTES, PROBLEM_REPORT_ZIP_CONTENT_TYPE, ProblemReportBundle,
    ProblemReportRequest, build_problem_report_zip, problem_report_zip_file_name,
};
use crate::http_guard::HttpGuard;

/// The JSON bundle's path.
pub const PROBLEM_REPORT_PATH: &str = "/diagnostics/problem-report";
/// The `.zip` download's path.
pub const PROBLEM_REPORT_ZIP_PATH: &str = "/diagnostics/problem-report.zip";

#[derive(Clone)]
struct ProblemReportState {
    host: Arc<dyn WsHost>,
    ui_token: String,
    guard: HttpGuard,
}

pub(crate) fn router(host: Arc<dyn WsHost>, ui_token: String, guard: HttpGuard) -> Router {
    Router::new()
        .route(
            PROBLEM_REPORT_PATH,
            post(handle_json).options(handle_preflight),
        )
        .route(
            PROBLEM_REPORT_ZIP_PATH,
            post(handle_zip).options(handle_preflight),
        )
        .with_state(ProblemReportState {
            host,
            ui_token,
            guard,
        })
}

async fn handle_preflight(State(state): State<ProblemReportState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.guard,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    )
}

async fn handle_json(
    State(state): State<ProblemReportState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let response = match requested_bundle(&state, &headers, body).await {
        Ok(bundle) => json_response(StatusCode::OK, bundle),
        Err(refused) => *refused,
    };
    for_renderer(&state, &headers, response)
}

async fn handle_zip(
    State(state): State<ProblemReportState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let response = match requested_bundle(&state, &headers, body).await {
        Ok(bundle) => zip_response(&bundle),
        Err(refused) => *refused,
    };
    for_renderer(&state, &headers, response)
}

fn for_renderer(
    state: &ProblemReportState,
    headers: &HeaderMap,
    mut response: Response,
) -> Response {
    attach_no_store_headers(&mut response);
    attach_origin_cors(&state.guard, headers, &mut response);
    response
}

/// The bundle an authorized, well-formed request asks for, or the answer that refuses it.
async fn requested_bundle(
    state: &ProblemReportState,
    headers: &HeaderMap,
    body: Body,
) -> Result<ProblemReportBundle, Box<Response>> {
    if !auth_ok(headers, &state.ui_token) {
        return Err(Box::new(StatusCode::UNAUTHORIZED.into_response()));
    }
    let bytes = read_bounded_body(headers, body, MAX_PROBLEM_REPORT_BODY_BYTES).await?;
    let refuse = |status, why: String| Box::new(json_response(status, json!({ "error": why })));
    let request: ProblemReportRequest = serde_json::from_slice(&bytes)
        .map_err(|err| refuse(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    request
        .validate()
        .map_err(|err| refuse(StatusCode::BAD_REQUEST, err.to_string()))?;
    state
        .host
        .build_problem_report(request)
        .await
        .ok_or_else(|| Box::new(StatusCode::SERVICE_UNAVAILABLE.into_response()))
}

fn zip_response(bundle: &ProblemReportBundle) -> Response {
    match build_problem_report_zip(bundle) {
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
                problem_report_zip_file_name(bundle)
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
