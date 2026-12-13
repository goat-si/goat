//! Authenticated HTTP handlers for Unified Realtime Live Voice:
//! - `GET  /api/speech/live/capabilities`
//! - `POST /api/speech/live/sessions`
//! - `POST /api/speech/live/sessions/{session_id}/barge-in`
//! - `POST /api/speech/live/sessions/{session_id}/stop`

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use goat2_contracts::{LiveVoiceBargeInRequest, LiveVoiceSessionStartRequest};

use crate::speech::relay::{
    SpeechRouteState, attach_origin_cors, is_bearer_authorized, is_valid_session_id, json_error,
    preflight_response,
};

use super::LiveVoiceError;

/// Maximum JSON request body accepted on live voice control endpoints (256 KiB).
const MAX_LIVE_CONTROL_BODY_BYTES: usize = 256 * 1024;

pub(crate) async fn preflight_live_get(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "GET, OPTIONS")
}

pub(crate) async fn preflight_live_post(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "POST, OPTIONS")
}

fn map_live_error(err: LiveVoiceError) -> Response {
    match err {
        LiveVoiceError::InvalidRequest(msg) => {
            json_error(StatusCode::BAD_REQUEST, "invalid_request", msg)
        }
        LiveVoiceError::ShuttingDown => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "shutting_down",
            "Speech service is shutting down.",
        ),
        LiveVoiceError::CapacityReached => json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "live_voice_busy",
            "Maximum concurrent live voice sessions reached.",
        ),
        LiveVoiceError::AudioBusy(msg) => json_error(StatusCode::CONFLICT, "audio_busy", msg),
        LiveVoiceError::NotFound => json_error(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "Live voice session not found.",
        ),
        LiveVoiceError::ActiveWriterConflict(msg) => {
            json_error(StatusCode::CONFLICT, "active_writer_conflict", msg)
        }
        LiveVoiceError::AuthForbidden(msg) => {
            json_error(StatusCode::FORBIDDEN, "consumer_oauth_forbidden", msg)
        }
        LiveVoiceError::Unavailable(msg) => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "transport_unavailable",
            msg,
        ),
        LiveVoiceError::Upstream(msg) => json_error(StatusCode::BAD_GATEWAY, "upstream_error", msg),
    }
}

pub(crate) async fn capabilities_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        Json(state.service.live_voice().capabilities(&state.service)).into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn start_session_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        match axum::body::to_bytes(body, MAX_LIVE_CONTROL_BODY_BYTES).await {
            Err(_) => json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Live voice start payload exceeds 256 KiB limit.",
            ),
            Ok(bytes) => match serde_json::from_slice::<LiveVoiceSessionStartRequest>(&bytes) {
                Err(err) => json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!("Invalid live voice start payload: {err}"),
                ),
                Ok(req) => match state
                    .service
                    .live_voice()
                    .start_session(&state.service, req)
                    .await
                {
                    Ok(started) => (StatusCode::CREATED, Json(started)).into_response(),
                    Err(err) => map_live_error(err),
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn barge_in_http(
    State(state): State<SpeechRouteState>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else if !is_valid_session_id(&session_id) {
        json_error(
            StatusCode::BAD_REQUEST,
            "invalid_session_id",
            "Invalid live voice session_id.",
        )
    } else {
        match axum::body::to_bytes(body, 16 * 1024).await {
            Err(_) => json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Barge-in payload is too large.",
            ),
            Ok(bytes) => {
                let req = if bytes.is_empty() {
                    Ok(LiveVoiceBargeInRequest::default())
                } else {
                    serde_json::from_slice::<LiveVoiceBargeInRequest>(&bytes)
                };
                match req {
                    Err(_) => json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "Invalid barge-in JSON payload.",
                    ),
                    Ok(req) => match state.service.live_voice().barge_in(&session_id, &req) {
                        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
                        Err(err) => map_live_error(err),
                    },
                }
            }
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn stop_session_http(
    State(state): State<SpeechRouteState>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else if !is_valid_session_id(&session_id) {
        json_error(
            StatusCode::BAD_REQUEST,
            "invalid_session_id",
            "Invalid live voice session_id.",
        )
    } else {
        match state
            .service
            .live_voice()
            .stop_session(&session_id, "client_stop")
            .await
        {
            Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
            Err(err) => map_live_error(err),
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}
