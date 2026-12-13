//! HTTP read endpoints for 3-use chaptered proof playback (`ChapteredProofRecorder`):
//! - `GET /api/control/proofs/{thread_id}` (`Cache-Control: no-store`, Bearer `ui_token`, `HttpGuard`)
//! - `GET /api/control/proofs/{thread_id}/frames/{frame_ref}` (`Cache-Control: no-store`, strict
//!   hex-64 validation + per-thread chapter membership check -> 404 if not owned by `{thread_id}`).

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
};
use crate::http_guard::HttpGuard;
use crate::screen::proof_recorder::{
    ChapteredProofRecorder, is_valid_frame_ref, shared_proof_recorder_for_data_dir,
};

pub const CONTROL_PROOFS_LIST_PATH: &str = "/api/control/proofs/{thread_id}";
pub const CONTROL_PROOFS_FRAME_PATH: &str = "/api/control/proofs/{thread_id}/frames/{frame_ref}";

#[derive(Clone)]
struct ControlProofsState {
    recorder: Arc<ChapteredProofRecorder>,
    ui_token: String,
    http_guard: HttpGuard,
}

/// Mount `/api/control/proofs/*` inside `auth_routing_router` behind `HttpGuard` + Bearer auth.
pub fn router(data_dir: PathBuf, ui_token: String, http_guard: HttpGuard) -> Router {
    let recorder = shared_proof_recorder_for_data_dir(&data_dir);
    router_with_recorder(recorder, ui_token, http_guard)
}

pub(crate) fn router_with_recorder(
    recorder: Arc<ChapteredProofRecorder>,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let state = ControlProofsState {
        recorder,
        ui_token,
        http_guard,
    };
    Router::new()
        .route(
            CONTROL_PROOFS_LIST_PATH,
            get(handle_list_proofs).options(handle_options),
        )
        .route(
            CONTROL_PROOFS_FRAME_PATH,
            get(handle_get_frame).options(handle_options),
        )
        .with_state(state)
}

async fn handle_options(State(state): State<ControlProofsState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "GET, OPTIONS",
        "authorization, content-type",
    )
}

async fn handle_list_proofs(
    State(state): State<ControlProofsState>,
    AxumPath(thread_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut resp = json_response(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }
    if thread_id.trim().is_empty() || thread_id.len() > 256 {
        let mut resp = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_thread_id" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }
    let proofs = state.recorder.list_for_thread(&thread_id);
    let mut resp = json_response(
        StatusCode::OK,
        json!({
            "threadId": thread_id,
            "sessionScoped": true,
            "proofs": proofs,
        }),
    );
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    attach_no_store_headers(&mut resp);
    resp
}

async fn handle_get_frame(
    State(state): State<ControlProofsState>,
    AxumPath((thread_id, frame_ref)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut resp = json_response(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }
    if !is_valid_frame_ref(&frame_ref) {
        let mut resp = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_frame_ref" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }
    let Some(blob) = state.recorder.get_thread_frame(&thread_id, &frame_ref) else {
        let mut resp = json_response(StatusCode::NOT_FOUND, json!({ "error": "frame_not_found" }));
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    };
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static(blob.mime_type),
        )
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
        .body(Body::from(blob.bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    attach_no_store_headers(&mut resp);
    resp
}
