//! Authenticated paired-phone Live Voice HTTP and WebSocket routes.
//!
//! Mounted under `speech_routes` in `phone.rs`, so every request passes both
//! `require_paired_phone` (Pen 2 Noise proof + `Phones::lists`) and
//! `require_phone_speech_scope` (`orchestration:operate`).
//!
//! Paired phone sessions always run with `remote_audio = Some(true)` so a mobile call
//! never contends with the host machine's local hardware microphone capture lock, and
//! every WebSocket attaches `spawn_phone_cancel_watcher` so phone revocation or
//! `PhoneGate` closure stops the host Live Voice session immediately.

use axum::extract::Query;
use goat2_contracts::{LiveVoiceBargeInRequest, LiveVoiceSessionStartRequest};
use serde::Deserialize;

use crate::speech::realtime::{
    MAX_LIVE_CONTROL_BODY_BYTES, map_live_error, run_live_ws_with_cancel,
};

use super::*;

#[derive(Deserialize)]
pub(super) struct PhoneLiveWsQuery {
    #[serde(default, rename = "sampleRateHz")]
    sample_rate_hz: Option<u32>,
}

fn live_json_error(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(json!({ "ok": false, "code": code, "message": message.into() })),
    )
        .into_response()
}

pub(super) async fn phone_live_capabilities(State(app): State<PhoneApp>) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return live_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is not available on this host.",
        );
    };
    axum::Json(service.live_voice().capabilities(service)).into_response()
}

pub(super) async fn phone_live_start_session(State(app): State<PhoneApp>, body: Body) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return live_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is not available on this host.",
        );
    };
    let Ok(bytes) = axum::body::to_bytes(body, MAX_LIVE_CONTROL_BODY_BYTES).await else {
        return live_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "Live voice start payload exceeds 256 KiB limit.",
        );
    };
    let mut req = match serde_json::from_slice::<LiveVoiceSessionStartRequest>(&bytes) {
        Ok(req) => req,
        Err(err) => {
            return live_json_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("Invalid live voice start payload: {err}"),
            );
        }
    };
    // Paired phone audio originates on the mobile device, never the host's local microphone.
    req.remote_audio = Some(true);
    match service.live_voice().start_session(service, req).await {
        Ok(started) => (StatusCode::CREATED, axum::Json(started)).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_barge_in(
    State(app): State<PhoneApp>,
    Path(session_id): Path<String>,
    body: Body,
) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return live_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is not available on this host.",
        );
    };
    if !crate::speech::is_valid_session_id(&session_id) {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_session_id",
            "Invalid live voice session_id.",
        );
    }
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024).await else {
        return live_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "Barge-in payload is too large.",
        );
    };
    let req = if bytes.is_empty() {
        Ok(LiveVoiceBargeInRequest::default())
    } else {
        serde_json::from_slice::<LiveVoiceBargeInRequest>(&bytes)
    };
    let Ok(req) = req else {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid barge-in JSON payload.",
        );
    };
    match service.live_voice().barge_in(&session_id, &req) {
        Ok(resp) => (StatusCode::OK, axum::Json(resp)).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_stop_session(
    State(app): State<PhoneApp>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return live_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is not available on this host.",
        );
    };
    if !crate::speech::is_valid_session_id(&session_id) {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_session_id",
            "Invalid live voice session_id.",
        );
    }
    match service
        .live_voice()
        .stop_session(&session_id, "phone_client_stop")
        .await
    {
        Ok(()) => (StatusCode::OK, axum::Json(json!({ "ok": true }))).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_ws_upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    Path(session_id): Path<String>,
    Query(query): Query<PhoneLiveWsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let client = Arc::new(client.clone());
    if app.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !client_admitted(&app.phones, &client) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !crate::speech::is_valid_session_id(&session_id) {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_session_id",
            "Invalid live voice session_id.",
        );
    }
    let Some(service) = app.services.speech.clone() else {
        return live_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is not available on this host.",
        );
    };
    let Some(session) = service.live_voice().get_session(&session_id) else {
        return live_json_error(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "Live voice session not found.",
        );
    };
    let sample_rate_hz = query
        .sample_rate_hz
        .unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ)
        .clamp(8_000, 48_000);
    let phones = app.phones.clone();
    let gate = app.gate.clone();
    ws.max_message_size(crate::speech::relay::MAX_WS_FRAME_BYTES)
        .max_frame_size(crate::speech::relay::MAX_WS_FRAME_BYTES)
        .on_upgrade(move |mut socket| async move {
            let (cancel_rx, watcher) =
                spawn_phone_cancel_watcher(phones.clone(), &gate, client.clone());
            let _watcher_guard = AbortOnDrop(watcher);
            if *cancel_rx.borrow() {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            }
            let _phone_guard = if client.account_verified {
                None
            } else {
                let Some(guard) = phones.connect(&client.id, &client.noise_pub) else {
                    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                    return;
                };
                Some(guard)
            };
            run_live_ws_with_cancel(socket, service, session, sample_rate_hz, Some(cancel_rx))
                .await;
        })
}
