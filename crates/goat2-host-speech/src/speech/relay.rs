//! Authenticated WebSocket PCM16 audio relay (`/ws/speech/{session_id}`) with strict 128 KiB
//! per-session backpressure accounting, plus authenticated HTTP speech status, models, and
//! bounded one-shot transcription endpoints.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::{Body, BodyDataStream};
use axum::extract::DefaultBodyLimit;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::extract::{Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Version, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, watch};

use crate::http_guard::{HttpGuard, HttpGuardConfig, constant_time_token_eq};
use crate::speech::{
    SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES, SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES,
    SPEECH_MODELS_PATH, SPEECH_PCM_BACKPRESSURE_MAX_BYTES, SPEECH_STATUS_PATH,
    SPEECH_TRANSCRIBE_PATH, SPEECH_WS_PATH, SessionRegisterError, SpeechBackend,
    SpeechBackendError, SpeechService, SpeechSessionConfig,
};

/// Minimum allowed PCM16 sample rate in Hz.
pub const MIN_SAMPLE_RATE_HZ: u32 = 8_000;
/// Maximum allowed PCM16 sample rate in Hz.
pub const MAX_SAMPLE_RATE_HZ: u32 = 48_000;
/// Maximum WebSocket control/audio frame size accepted on the speech socket.
pub const MAX_WS_FRAME_BYTES: usize = 256 * 1024;
/// Bounded capacity for outbound server JSON events per WebSocket speech session.
pub const SPEECH_SERVER_EVENT_CHANNEL_CAPACITY: usize = 64;
/// Maximum consecutive coalesced (`Backpressure`/`Partial`) drops before disconnecting a stalled
/// WebSocket reader.
const MAX_CONSECUTIVE_OVERFLOW_DROPS: usize = 64;
/// Bounded write timeout when flushing a WebSocket frame to the client.
const WS_SEND_TIMEOUT: Duration = Duration::from_secs(15);
/// Short best-effort timeout when sending terminal `Closed`/close frames during teardown.
const WS_CLOSE_SEND_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum allowed length for a BCP-47 locale tag.
const MAX_LOCALE_LEN: usize = 64;
/// Maximum number of concurrent background tasks draining rejected oversized HTTP/1.x bodies.
const REJECTED_BODY_DRAIN_MAX_CONCURRENT: usize = 64;
/// Maximum bytes drained from a rejected oversized HTTP/1.x request body before pausing.
const REJECTED_BODY_DRAIN_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Idle timeout per chunk while draining a rejected HTTP/1.x request body.
const REJECTED_BODY_DRAIN_IDLE_TIMEOUT: Duration = Duration::from_millis(75);
/// Total wall-clock budget for draining and lingering on a rejected HTTP/1.x request body.
const REJECTED_BODY_DRAIN_TOTAL_TIMEOUT: Duration = Duration::from_millis(500);
/// Maximum linger duration after hitting `REJECTED_BODY_DRAIN_MAX_BYTES` so TCP flow control lets
/// the client read the `413` response before the connection closes.
const REJECTED_BODY_PAUSE_LINGER: Duration = Duration::from_millis(200);
/// Upper bound on initial `Vec::with_capacity` reservation when streaming a transcription body.
const BODY_RESERVE_CAP_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
struct AuthQuery {
    token: Option<String>,
    ticket: Option<String>,
}

impl axum::extract::FromRef<SpeechRouteState> for Arc<SpeechService> {
    fn from_ref(state: &SpeechRouteState) -> Self {
        state.service.clone()
    }
}

#[derive(Clone)]
struct SpeechRouteState {
    service: Arc<SpeechService>,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    http_guard: HttpGuard,
    rejected_body_drain_semaphore: Arc<Semaphore>,
}

#[derive(Deserialize)]
struct TranscribeQuery {
    #[serde(rename = "sampleRateHz")]
    sample_rate_hz: Option<u32>,
    locale: Option<String>,
}

#[derive(Deserialize)]
struct HttpTranscribeJsonRequest {
    #[serde(rename = "audioBase64")]
    audio_base64: String,
    #[serde(rename = "sampleRateHz")]
    sample_rate_hz: Option<u32>,
    locale: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpSpeechErrorBody {
    ok: bool,
    code: &'static str,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpTranscribeSuccessBody {
    ok: bool,
    text: String,
    accelerator: String,
    fallback_active: bool,
    total_bytes: u64,
}

fn json_error(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    (
        status,
        Json(HttpSpeechErrorBody {
            ok: false,
            code,
            message: message.into(),
        }),
    )
        .into_response()
}

fn is_bearer_authorized(service: &SpeechService, headers: &HeaderMap) -> bool {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let expected = service.ui_token();
    bearer.is_some_and(|t| constant_time_token_eq(t, expected))
}

/// Validates a speech `session_id` path parameter (1..=128 ASCII `[A-Za-z0-9._-]`).
pub fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Builds the Axum router mounting `/ws/speech/{session_id}` and `/api/speech/*` endpoints.
pub fn router(service: Arc<SpeechService>) -> Router {
    router_inner(
        service,
        None,
        HttpGuard::new(HttpGuardConfig::for_server(None)),
    )
}

/// Builds the Axum router mounting `/ws/speech/{session_id}` with single-use WebSocket ticket
/// authentication backed by `tickets`.
pub fn router_with_tickets(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    router_inner(
        service,
        Some(tickets),
        HttpGuard::new(HttpGuardConfig::for_server(None)),
    )
}

/// Builds the Axum router mounting `/ws/speech/{session_id}` and `/api/speech/*` with single-use
/// WebSocket ticket authentication backed by `tickets` and CORS origin validation backed by
/// `http_guard`.
pub fn router_with_tickets_and_guard(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
    http_guard: HttpGuard,
) -> Router {
    router_inner(service, Some(tickets), http_guard)
}

fn router_inner(
    service: Arc<SpeechService>,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    http_guard: HttpGuard,
) -> Router {
    let transcribe_route = Router::new()
        .route(
            SPEECH_TRANSCRIBE_PATH,
            post(transcribe_http).options(preflight_post_http),
        )
        .layer(DefaultBodyLimit::disable());

    Router::new()
        .route(SPEECH_WS_PATH, get(upgrade))
        .route(
            SPEECH_STATUS_PATH,
            get(status_http).options(preflight_get_http),
        )
        .route(
            SPEECH_MODELS_PATH,
            get(models_http).options(preflight_get_http),
        )
        .route(
            "/api/speech/catalog",
            get(catalog_http).options(preflight_get_http),
        )
        .route(
            "/api/speech/models/{action}",
            post(model_action_http).options(preflight_post_http),
        )
        .merge(transcribe_route)
        .with_state(SpeechRouteState {
            service,
            ws_tickets,
            http_guard,
            rejected_body_drain_semaphore: Arc::new(Semaphore::new(
                REJECTED_BODY_DRAIN_MAX_CONCURRENT,
            )),
        })
}

fn attach_origin_cors(guard: &HttpGuard, headers: &HeaderMap, response: &mut Response) {
    // Validate `Origin` against the exact local/desktop allowlist before echoing CORS headers.
    if let Some(origin) = guard.allowed_origin_header(headers) {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Origin"));
    }
}

fn preflight_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    allow_methods: &'static str,
) -> Response {
    if headers.contains_key(header::ORIGIN) && guard.allowed_origin_header(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_origin_cors(guard, headers, &mut response);
    let h = response.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allow_methods),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    response
}

async fn preflight_get_http(State(state): State<SpeechRouteState>, headers: HeaderMap) -> Response {
    preflight_response(&state.http_guard, &headers, "GET, OPTIONS")
}

async fn preflight_post_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "POST, OPTIONS")
}

async fn status_http(State(state): State<SpeechRouteState>, headers: HeaderMap) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        Json(state.service.capability_status()).into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

async fn models_http(State(state): State<SpeechRouteState>, headers: HeaderMap) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        Json(state.service.models_snapshot()).into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

async fn catalog_http(State(state): State<SpeechRouteState>, headers: HeaderMap) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else if let Ok(catalog) = super::catalog::catalog() {
        let selected = state.service.settings().model_id;
        let models: Vec<_> = catalog.models.iter().map(|m| serde_json::json!({
            "id": m.id, "name": m.name, "description": m.description, "size": m.size,
            "languages": m.languages, "recommended": m.recommended, "supportsStreaming": m.supports_streaming,
            "installed": state.service.model_installed(m), "selected": m.id == selected,
        })).collect();
        Json(serde_json::json!({"models": models, "selectedModelId": selected, "download": state.service.download_snapshot()})).into_response()
    } else {
        json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "catalog_error",
            "Speech catalog is invalid",
        )
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModelAction {
    model_id: String,
}

async fn model_action_http(
    State(state): State<SpeechRouteState>,
    Path(action): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let result = async {
        if !is_bearer_authorized(&state.service, &headers) {
            return json_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "valid bearer token is required",
            );
        }
        let Ok(bytes) = axum::body::to_bytes(body, 4096).await else {
            return json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "body_too_large",
                "Request body is too large",
            );
        };
        let Ok(request) = serde_json::from_slice::<ModelAction>(&bytes) else {
            return json_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Expected modelId",
            );
        };
        let Some(model) = state.service.model(&request.model_id) else {
            return json_error(
                StatusCode::NOT_FOUND,
                "unknown_model",
                "Unknown speech model",
            );
        };
        let service = &state.service;
        let result = match action.as_str() {
            "download" => service.start_download(
                &request.model_id,
                service
                    .model_source
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ),
            "cancel" => service.cancel_download(&request.model_id),
            "select" => {
                if !service.model_installed(&model) {
                    Err("not_installed")
                } else {
                    let mut settings = service.settings();
                    settings.model_id = model.id;
                    service.save_settings(settings).map_err(|_| "storage_error")
                }
            }
            "remove" => {
                let sessions = service
                    .active_sessions
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let downloads = service
                    .download_state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if !sessions.is_empty() || downloads.cancel.is_some() {
                    Err("speech_busy")
                } else {
                    let entry = model.download_entry();
                    let paths = service.models().final_path(&entry).and_then(|final_path| {
                        service
                            .models()
                            .part_path(&entry)
                            .map(|part_path| [final_path, part_path])
                    });
                    paths.map_err(|_| "storage_error").and_then(|paths| {
                        for path in paths {
                            match std::fs::remove_file(path) {
                                Ok(()) => (),
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                                Err(_) => return Err("storage_error"),
                            }
                        }
                        Ok(())
                    })
                }
            }
            _ => return json_error(StatusCode::NOT_FOUND, "not_found", "Unknown action"),
        };
        match result {
            Ok(()) => (
                if action == "download" {
                    StatusCode::ACCEPTED
                } else {
                    StatusCode::OK
                },
                Json(serde_json::json!({"ok":true})),
            )
                .into_response(),
            Err(code) => json_error(
                if code == "unknown_model" {
                    StatusCode::NOT_FOUND
                } else if code == "storage_error" {
                    StatusCode::INTERNAL_SERVER_ERROR
                } else {
                    StatusCode::CONFLICT
                },
                code,
                code,
            ),
        }
    }
    .await;
    let mut response = result;
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

fn validate_locale(locale: Option<String>) -> Result<Option<String>, &'static str> {
    match locale {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > MAX_LOCALE_LEN
                || !trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err("locale must be a valid BCP-47 tag up to 64 characters");
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

/// Extracts a borrowed PCM16 byte slice and sample rate from either a RIFF/WAVE container or raw
/// PCM16 bytes without copying the underlying audio buffer.
fn extract_pcm16_audio<'a>(
    raw: &'a [u8],
    requested_sample_rate: Option<u32>,
) -> Result<(&'a [u8], u32), String> {
    if raw.is_empty() {
        return Err("audio payload must not be empty".to_owned());
    }
    if raw.len() > SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES {
        return Err(format!(
            "decoded audio exceeds maximum {} bytes",
            SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES
        ));
    }

    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WAVE" {
        let mut offset = 12usize;
        let mut wav_sample_rate: Option<u32> = None;
        let mut pcm_data: Option<&'a [u8]> = None;

        while offset + 8 <= raw.len() {
            let chunk_id = &raw[offset..offset + 4];
            let chunk_size = u32::from_le_bytes([
                raw[offset + 4],
                raw[offset + 5],
                raw[offset + 6],
                raw[offset + 7],
            ]) as usize;
            let data_start = offset + 8;
            let Some(data_end) = data_start.checked_add(chunk_size) else {
                return Err("invalid WAV chunk length".to_owned());
            };
            if data_end > raw.len() {
                return Err("truncated WAV chunk payload".to_owned());
            }
            if chunk_id == b"fmt " {
                if chunk_size < 16 {
                    return Err("WAV fmt chunk is too short".to_owned());
                }
                let audio_format = u16::from_le_bytes([raw[data_start], raw[data_start + 1]]);
                let channels = u16::from_le_bytes([raw[data_start + 2], raw[data_start + 3]]);
                let sample_rate = u32::from_le_bytes([
                    raw[data_start + 4],
                    raw[data_start + 5],
                    raw[data_start + 6],
                    raw[data_start + 7],
                ]);
                let bits_per_sample =
                    u16::from_le_bytes([raw[data_start + 14], raw[data_start + 15]]);
                if audio_format != 1 || bits_per_sample != 16 {
                    return Err("WAV audio must be uncompressed 16-bit PCM".to_owned());
                }
                if channels != 1 {
                    return Err("WAV audio must be mono (1-channel) 16-bit PCM".to_owned());
                }
                wav_sample_rate = Some(sample_rate);
            } else if chunk_id == b"data" {
                pcm_data = Some(&raw[data_start..data_end]);
            }
            // RIFF chunks are word-aligned (pad byte when chunk_size is odd).
            offset = data_end.saturating_add(chunk_size & 1);
        }

        let Some(rate) = wav_sample_rate else {
            return Err("WAV payload is missing fmt chunk".to_owned());
        };
        if let Some(requested) = requested_sample_rate
            && requested != rate
        {
            return Err(
                "sampleRateHz query parameter does not match WAV header sample rate".to_owned(),
            );
        }
        if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
            return Err(format!(
                "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
            ));
        }
        let Some(data) = pcm_data else {
            return Err("WAV payload is missing data chunk".to_owned());
        };
        if data.is_empty() || !data.len().is_multiple_of(2) {
            return Err(
                "WAV PCM16 data chunk must be non-empty with an even byte length".to_owned(),
            );
        }
        return Ok((data, rate));
    }

    let rate = requested_sample_rate.unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ);
    if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
        return Err(format!(
            "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
        ));
    }
    if !raw.len().is_multiple_of(2) {
        return Err("PCM16 audio payload must have an even byte length".to_owned());
    }
    Ok((raw, rate))
}

enum ReadBodyError {
    TooLarge(BodyDataStream),
    StreamIo,
}

fn has_expect_100_continue(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::EXPECT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.trim().eq_ignore_ascii_case("100-continue"))
}

async fn drain_rejected_body(
    mut stream: BodyDataStream,
    mut shutdown_rx: watch::Receiver<bool>,
    _permit: OwnedSemaphorePermit,
) {
    let deadline = tokio::time::Instant::now() + REJECTED_BODY_DRAIN_TOTAL_TIMEOUT;
    let mut drained: usize = 0;

    loop {
        if *shutdown_rx.borrow() {
            return;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::select! {
            biased;
            _ = shutdown_rx.changed() => return,
            next = tokio::time::timeout(
                remaining.min(REJECTED_BODY_DRAIN_IDLE_TIMEOUT),
                stream.next(),
            ) => {
                match next {
                    Ok(Some(Ok(chunk))) => {
                        drained = drained.saturating_add(chunk.len());
                        if drained >= REJECTED_BODY_DRAIN_MAX_BYTES {
                            break;
                        }
                    }
                    Ok(None) | Ok(Some(Err(_))) | Err(_) => return,
                }
            }
        }
    }

    if drained >= REJECTED_BODY_DRAIN_MAX_BYTES {
        let linger = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(REJECTED_BODY_PAUSE_LINGER);
        if !linger.is_zero() {
            tokio::select! {
                biased;
                _ = shutdown_rx.changed() => {}
                _ = tokio::time::sleep(linger) => {}
            }
        }
    }
}

fn reject_oversized_body(
    service: &Arc<SpeechService>,
    drain_sem: &Arc<Semaphore>,
    version: Version,
    headers: &HeaderMap,
    stream: BodyDataStream,
    message: String,
) -> Response {
    let mut resp = json_error(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", message);
    if version != Version::HTTP_2 {
        resp.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    if version != Version::HTTP_2
        && !has_expect_100_continue(headers)
        && let Ok(permit) = drain_sem.clone().try_acquire_owned()
    {
        tokio::spawn(drain_rejected_body(
            stream,
            service.subscribe_shutdown(),
            permit,
        ));
    }
    resp
}

async fn read_bounded_body(
    body: Body,
    declared_len: Option<u64>,
    max_bytes: usize,
) -> Result<axum::body::Bytes, ReadBodyError> {
    let mut stream = body.into_data_stream();
    let reserve = declared_len
        .map_or(0, |n| usize::try_from(n).unwrap_or(BODY_RESERVE_CAP_BYTES))
        .min(BODY_RESERVE_CAP_BYTES);
    let mut buf = Vec::with_capacity(reserve);
    while let Some(item) = stream.next().await {
        match item {
            Ok(chunk) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    drop(buf);
                    return Err(ReadBodyError::TooLarge(stream));
                }
                buf.extend_from_slice(&chunk);
            }
            Err(_) => return Err(ReadBodyError::StreamIo),
        }
    }
    Ok(axum::body::Bytes::from(buf))
}

async fn transcribe_http(
    State(state): State<SpeechRouteState>,
    version: Version,
    query: Result<Query<TranscribeQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = match query {
        Ok(Query(query)) => {
            transcribe_http_inner(
                &state.service,
                &state.rejected_body_drain_semaphore,
                version,
                query,
                &headers,
                body,
            )
            .await
        }
        Err(_) => {
            if !is_bearer_authorized(&state.service, &headers) {
                json_error(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "valid bearer token is required",
                )
            } else {
                json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "invalid transcription query parameters",
                )
            }
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

async fn transcribe_http_inner(
    service: &Arc<SpeechService>,
    drain_sem: &Arc<Semaphore>,
    version: Version,
    query: TranscribeQuery,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    if !is_bearer_authorized(service, headers) {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        );
    }

    if service.is_shutting_down() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is shutting down.",
        );
    }

    let Some(backend) = service.current_backend() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "No local speech transcription engine is attached yet.",
        );
    };

    if backend.requires_installed_model()
        && !service
            .model(&service.settings().model_id)
            .is_some_and(|m| service.model_installed(&m))
    {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "No voice model is downloaded yet.",
        );
    }

    let Some(_transcribe_permit) = service.try_acquire_http_transcribe_permit() else {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "speech_busy",
            "too many concurrent transcription requests",
        );
    };

    let declared_len = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(len) = declared_len
        && len > SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES as u64
    {
        return reject_oversized_body(
            service,
            drain_sem,
            version,
            headers,
            body.into_data_stream(),
            format!(
                "request body exceeds maximum {} bytes",
                SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES
            ),
        );
    }

    let raw_body =
        match read_bounded_body(body, declared_len, SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(ReadBodyError::TooLarge(stream)) => {
                return reject_oversized_body(
                    service,
                    drain_sem,
                    version,
                    headers,
                    stream,
                    format!(
                        "request body exceeds maximum {} bytes",
                        SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES
                    ),
                );
            }
            Err(ReadBodyError::StreamIo) => {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "failed to read transcription request body",
                );
            }
        };

    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .split(';')
        .next()
        .unwrap_or("application/json")
        .trim()
        .to_ascii_lowercase();

    let (raw_audio, sample_rate_opt, locale_raw) = match content_type.as_str() {
        "audio/wav" | "audio/x-wav" | "audio/pcm" | "application/octet-stream" => {
            (raw_body, query.sample_rate_hz, query.locale)
        }
        "application/json" | "" => {
            let parsed = match serde_json::from_slice::<HttpTranscribeJsonRequest>(&raw_body) {
                Ok(req) => req,
                Err(_) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "expected JSON body with audioBase64",
                    );
                }
            };
            let decoded = match base64::engine::general_purpose::STANDARD
                .decode(parsed.audio_base64.trim())
            {
                Ok(bytes) => bytes,
                Err(_) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_audio",
                        "audioBase64 is not valid base64",
                    );
                }
            };
            (
                axum::body::Bytes::from(decoded),
                parsed.sample_rate_hz,
                parsed.locale,
            )
        }
        other => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "unsupported_content_type",
                format!("unsupported content-type: {other}"),
            );
        }
    };

    if raw_audio.len() > SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES {
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "decoded audio exceeds maximum {} bytes",
                SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES
            ),
        );
    }

    let locale = match validate_locale(locale_raw) {
        Ok(val) => val,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_request", msg),
    };

    let (pcm16, sample_rate_hz) = match extract_pcm16_audio(&raw_audio, sample_rate_opt) {
        Ok(val) => val,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_audio", msg),
    };

    let session_id = format!("http-{}", uuid::Uuid::new_v4());
    let Some(_session_guard) = service.try_register_session(session_id.clone()) else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is shutting down.",
        );
    };

    let cfg = SpeechSessionConfig {
        sample_rate_hz,
        locale,
    };
    let mut shutdown_rx = service.subscribe_shutdown();
    let total_bytes = pcm16.len() as u64;

    if backend.supports_direct_oneshot() {
        let result = tokio::select! {
            () = wait_true(&mut shutdown_rx) => return json_error(StatusCode::SERVICE_UNAVAILABLE, "speech_unavailable", "Speech service is shutting down."),
            result = tokio::time::timeout(Duration::from_secs(120), backend.transcribe_oneshot(&cfg, pcm16)) => result,
        };
        return match result {
            Ok(Ok(text)) => Json(HttpTranscribeSuccessBody {
                ok: true,
                text,
                accelerator: service.fallback().active_backend().label().to_owned(),
                fallback_active: service.fallback().snapshot().fallback_active,
                total_bytes,
            })
            .into_response(),
            Ok(Err(error)) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transcription_failed",
                error.to_string(),
            ),
            Err(_) => json_error(
                StatusCode::GATEWAY_TIMEOUT,
                "transcription_failed",
                "Speech transcription timed out.",
            ),
        };
    }

    for chunk in pcm16.chunks(SPEECH_PCM_BACKPRESSURE_MAX_BYTES) {
        match http_transcribe_chunk_with_fallback(
            service,
            backend.as_ref(),
            &session_id,
            &cfg,
            chunk,
            &mut shutdown_rx,
        )
        .await
        {
            Ok(()) => {}
            Err(ConsumerStop::Cancelled) => {
                backend.cancel_session(&session_id).await;
                return json_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "speech_unavailable",
                    "Speech service is shutting down.",
                );
            }
            Err(ConsumerStop::Error(msg)) => {
                backend.cancel_session(&session_id).await;
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "transcription_failed",
                    msg,
                );
            }
        }
    }

    match http_finish_with_fallback(
        service,
        backend.as_ref(),
        &session_id,
        &cfg,
        total_bytes,
        &mut shutdown_rx,
    )
    .await
    {
        Ok((text, accelerator)) => {
            let fallback_active = service.fallback().snapshot().fallback_active;
            Json(HttpTranscribeSuccessBody {
                ok: true,
                text,
                accelerator,
                fallback_active,
                total_bytes,
            })
            .into_response()
        }
        Err(ConsumerStop::Cancelled) => {
            backend.cancel_session(&session_id).await;
            json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "speech_unavailable",
                "Speech service is shutting down.",
            )
        }
        Err(ConsumerStop::Error(msg)) => {
            backend.cancel_session(&session_id).await;
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transcription_failed",
                msg,
            )
        }
    }
}

async fn http_transcribe_chunk_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    pcm16: &[u8],
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(), ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.transcribe_chunk(session_id, cfg, pcm16, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(_) => return Ok(()),
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
                    accel = decision.active_backend;
                    continue;
                }
                return Err(ConsumerStop::Error(
                    decision.reason.unwrap_or(fallback_label),
                ));
            }
            Err(err) => return Err(ConsumerStop::Error(err.to_string())),
        }
    }
    Err(ConsumerStop::Error(
        "speech transcription failed".to_owned(),
    ))
}

async fn http_finish_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    total_bytes: u64,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, String), ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.finish_session(session_id, cfg, total_bytes, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(text) => return Ok((text, accel.label().to_owned())),
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
                    accel = decision.active_backend;
                    continue;
                }
                return Err(ConsumerStop::Error(
                    decision.reason.unwrap_or(fallback_label),
                ));
            }
            Err(err) => return Err(ConsumerStop::Error(err.to_string())),
        }
    }
    Err(ConsumerStop::Error("speech finish failed".to_owned()))
}

async fn upgrade(
    State(state): State<SpeechRouteState>,
    Path(session_id): Path<String>,
    Query(auth): Query<AuthQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let service = state.service;
    if let Some(raw_ticket) = auth.ticket.as_deref() {
        let Some(store) = &state.ws_tickets else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        let Ok(principal) = store.consume_for_origin(raw_ticket, origin) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if principal.scope != "ws" {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    } else {
        let bearer = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        let expected = service.ui_token();
        let authorized = bearer.is_some_and(|t| constant_time_token_eq(t, expected))
            || auth
                .token
                .as_deref()
                .is_some_and(|t| constant_time_token_eq(t, expected));
        if !authorized {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }

    if !is_valid_session_id(&session_id) {
        return (StatusCode::BAD_REQUEST, "invalid speech session_id").into_response();
    }

    let Some(backend) = service.current_backend() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "speech transcription backend is not available",
        );
    };
    if backend.requires_installed_model()
        && !service
            .model(&service.settings().model_id)
            .is_some_and(|m| service.model_installed(&m))
    {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "No voice model is downloaded yet.",
        );
    }

    if service.is_shutting_down() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "speech service is shutting down",
        );
    }

    let session_guard = match service.try_register_ws_session(session_id.clone()) {
        Ok(guard) => guard,
        Err(SessionRegisterError::ShuttingDown) => {
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "speech_unavailable",
                "speech service is shutting down",
            );
        }
        Err(SessionRegisterError::Duplicate) => {
            return (StatusCode::CONFLICT, "speech session_id is already active").into_response();
        }
        Err(SessionRegisterError::Busy) => {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "speech_busy",
                "too many concurrent speech sessions",
            );
        }
    };

    ws.max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| run_session(socket, service, backend, session_id, session_guard))
}

/// Client JSON control frames sent over `/ws/speech/{session_id}`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientControlFrame {
    Start {
        #[serde(rename = "sampleRateHz")]
        sample_rate_hz: Option<u32>,
        locale: Option<String>,
    },
    Finish,
    Cancel,
}

/// Server JSON event frames emitted over `/ws/speech/{session_id}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SpeechServerEvent {
    Ready {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "sampleRateHz")]
        sample_rate_hz: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        locale: Option<String>,
        #[serde(rename = "maxBufferedBytes")]
        max_buffered_bytes: usize,
        accelerator: String,
    },
    Partial {
        #[serde(rename = "sessionId")]
        session_id: String,
        text: String,
        accelerator: String,
    },
    Final {
        #[serde(rename = "sessionId")]
        session_id: String,
        text: String,
        #[serde(rename = "totalBytes")]
        total_bytes: u64,
        accelerator: String,
    },
    Backpressure {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "bufferedBytes")]
        buffered_bytes: usize,
        #[serde(rename = "limitBytes")]
        limit_bytes: usize,
        #[serde(rename = "droppedBytes")]
        dropped_bytes: usize,
    },
    Fallback {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "previousBackend")]
        previous_backend: String,
        #[serde(rename = "activeBackend")]
        active_backend: String,
        reason: String,
    },
    Error {
        code: String,
        message: String,
    },
    Closed {
        #[serde(rename = "sessionId")]
        session_id: String,
        reason: String,
    },
}

/// Result of attempting to push a PCM16 audio chunk into [PcmBackpressureQueue].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Accepted {
        buffered_bytes: usize,
    },
    Backpressure {
        buffered_bytes: usize,
        limit_bytes: usize,
        dropped_bytes: usize,
    },
    SessionEnding,
}

/// Next work item popped by the transcription consumer.
enum QueueWork {
    Chunk {
        data: Vec<u8>,
        guard: InFlightChunkGuard,
    },
    Finish,
    Cancel,
}

struct QueueInner {
    chunks: VecDeque<Vec<u8>>,
    /// Exact total PCM16 bytes currently buffered (queued + currently processing in-flight).
    /// Invariant: `buffered_bytes <= limit_bytes` at all times.
    buffered_bytes: usize,
    high_water_bytes: usize,
    dropped_bytes_total: u64,
    finish_requested: bool,
    cancelled: bool,
}

/// Strictly bounded byte-accounting queue enforcing the 128 KiB PCM16 backpressure invariant.
pub struct PcmBackpressureQueue {
    limit_bytes: usize,
    inner: Mutex<QueueInner>,
    notify: Notify,
}

struct InFlightChunkGuard {
    queue: Arc<PcmBackpressureQueue>,
    len: usize,
}

impl Drop for InFlightChunkGuard {
    fn drop(&mut self) {
        let mut inner = self.queue.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(self.len);
    }
}

impl PcmBackpressureQueue {
    pub fn new(limit_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            limit_bytes,
            inner: Mutex::new(QueueInner {
                chunks: VecDeque::new(),
                buffered_bytes: 0,
                high_water_bytes: 0,
                dropped_bytes_total: 0,
                finish_requested: false,
                cancelled: false,
            }),
            notify: Notify::new(),
        })
    }

    pub fn limit_bytes(&self) -> usize {
        self.limit_bytes
    }

    pub fn buffered_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .buffered_bytes
    }

    pub fn high_water_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .high_water_bytes
    }

    pub fn dropped_bytes_total(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dropped_bytes_total
    }

    /// Attempts to enqueue a PCM16 chunk without ever exceeding `limit_bytes`.
    pub fn try_push(&self, chunk: Vec<u8>) -> EnqueueOutcome {
        let len = chunk.len();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if inner.cancelled || inner.finish_requested {
            return EnqueueOutcome::SessionEnding;
        }
        let next = inner.buffered_bytes.checked_add(len);
        if next.is_none_or(|total| total > self.limit_bytes) {
            inner.dropped_bytes_total = inner.dropped_bytes_total.saturating_add(len as u64);
            return EnqueueOutcome::Backpressure {
                buffered_bytes: inner.buffered_bytes,
                limit_bytes: self.limit_bytes,
                dropped_bytes: len,
            };
        }
        let updated = next.expect("checked above");
        inner.buffered_bytes = updated;
        if updated > inner.high_water_bytes {
            inner.high_water_bytes = updated;
        }
        inner.chunks.push_back(chunk);
        drop(inner);
        self.notify.notify_one();
        EnqueueOutcome::Accepted {
            buffered_bytes: updated,
        }
    }

    /// Signals that no more PCM16 chunks will arrive and queued chunks should be drained to finish.
    pub fn request_finish(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.finish_requested = true;
        drop(inner);
        self.notify.notify_waiters();
    }

    /// Cancels the session immediately, discarding all unread queued chunks.
    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.cancelled = true;
        let queued_bytes: usize = inner.chunks.iter().map(Vec::len).sum();
        inner.chunks.clear();
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(queued_bytes);
        drop(inner);
        self.notify.notify_waiters();
    }

    async fn next_work(self: &Arc<Self>) -> QueueWork {
        loop {
            let notified = self.notify.notified();
            {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                if inner.cancelled {
                    return QueueWork::Cancel;
                }
                if let Some(chunk) = inner.chunks.pop_front() {
                    let len = chunk.len();
                    // Keep `len` accounted in `buffered_bytes` until `InFlightChunkGuard` drops
                    // after transcription finishes so queued + in-flight never exceeds limit_bytes.
                    return QueueWork::Chunk {
                        data: chunk,
                        guard: InFlightChunkGuard {
                            queue: self.clone(),
                            len,
                        },
                    };
                }
                if inner.finish_requested {
                    return QueueWork::Finish;
                }
            }
            notified.await;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutEventOutcome {
    Sent,
    Coalesced,
    Overflow,
    Closed,
}

/// Non-blocking enqueue used from the WebSocket receiver loop (same task as `out_rx`, so awaiting
/// `.send()` would self-deadlock). Coalesceable events (`Backpressure`/`Partial`) drop gracefully
/// up to `MAX_CONSECUTIVE_OVERFLOW_DROPS`; non-coalesceable events or sustained overflow fail
/// closed with `OutEventOutcome::Overflow`.
pub(crate) fn try_enqueue_server_event(
    tx: &mpsc::Sender<SpeechServerEvent>,
    event: SpeechServerEvent,
    consecutive_overflow_drops: &mut usize,
) -> OutEventOutcome {
    let coalesceable = matches!(
        event,
        SpeechServerEvent::Backpressure { .. } | SpeechServerEvent::Partial { .. }
    );
    match tx.try_send(event) {
        Ok(()) => {
            *consecutive_overflow_drops = 0;
            OutEventOutcome::Sent
        }
        Err(mpsc::error::TrySendError::Full(_)) => {
            if coalesceable {
                *consecutive_overflow_drops = consecutive_overflow_drops.saturating_add(1);
                if *consecutive_overflow_drops > MAX_CONSECUTIVE_OVERFLOW_DROPS {
                    OutEventOutcome::Overflow
                } else {
                    OutEventOutcome::Coalesced
                }
            } else {
                OutEventOutcome::Overflow
            }
        }
        Err(mpsc::error::TrySendError::Closed(_)) => OutEventOutcome::Closed,
    }
}

/// Sends a coalesceable `Partial` event from the consumer task without stalling on a slow reader.
fn try_send_partial_event(tx: &mpsc::Sender<SpeechServerEvent>, event: SpeechServerEvent) -> bool {
    !matches!(
        tx.try_send(event),
        Err(mpsc::error::TrySendError::Closed(_))
    )
}

/// Sends a critical (`Fallback`, `Final`, `Error`, `Closed`) event from the consumer task while
/// honoring `cancel_rx` so cancellation/shutdown never hangs on a full bounded channel.
async fn send_critical_event(
    tx: &mpsc::Sender<SpeechServerEvent>,
    event: SpeechServerEvent,
    cancel_rx: &mut watch::Receiver<bool>,
) -> bool {
    tokio::select! {
        biased;
        () = wait_true(cancel_rx) => false,
        res = tx.send(event) => res.is_ok(),
    }
}

/// Awaits until a watch boolean becomes `true`, dropping the non-`Send` `watch::Ref` guard
/// immediately so callers inside `tokio::select!` stay `Send`.
async fn wait_true(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|v| *v).await;
}

async fn wait_opt_true(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(rx) => {
            let _ = rx.wait_for(|v| *v).await;
        }
        None => std::future::pending().await,
    }
}

async fn run_session(
    socket: WebSocket,
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    session_guard: crate::speech::ActiveSessionGuard,
) {
    run_session_with_cancel(socket, service, backend, session_id, session_guard, None).await;
}

pub async fn run_session_with_cancel(
    socket: WebSocket,
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    _session_guard: crate::speech::ActiveSessionGuard,
    mut extra_cancel: Option<watch::Receiver<bool>>,
) {
    let (mut ws_sink, mut ws_stream) = socket.split();
    let (out_tx, mut out_rx) =
        mpsc::channel::<SpeechServerEvent>(SPEECH_SERVER_EVENT_CHANNEL_CAPACITY);
    let queue = PcmBackpressureQueue::new(SPEECH_PCM_BACKPRESSURE_MAX_BYTES);
    let config_slot = Arc::new(Mutex::new(SpeechSessionConfig::default()));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let mut shutdown_rx = service.subscribe_shutdown();

    let consumer_task = tokio::spawn(run_consumer(
        service.clone(),
        backend,
        session_id.clone(),
        queue.clone(),
        config_slot.clone(),
        out_tx.clone(),
        cancel_rx,
    ));

    let mut started = false;
    let mut finish_sent = false;
    let mut close_reason: Option<&'static str> = None;
    let mut consecutive_overflow_drops: usize = 0;

    loop {
        tokio::select! {
            biased;
            () = wait_true(&mut shutdown_rx) => {
                close_reason = Some("shutdown");
                let _ = cancel_tx.send(true);
                queue.cancel();
                break;
            }
            () = wait_opt_true(&mut extra_cancel) => {
                close_reason = Some("revoked");
                let _ = cancel_tx.send(true);
                queue.cancel();
                break;
            }
            maybe_event = out_rx.recv() => {
                match maybe_event {
                    Some(event) => {
                        consecutive_overflow_drops = 0;
                        let is_closed = matches!(event, SpeechServerEvent::Closed { .. });
                        if let Ok(text) = serde_json::to_string(&event) {
                            let send_res = tokio::select! {
                                biased;
                                () = wait_true(&mut shutdown_rx) => {
                                    close_reason = Some("shutdown");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                                () = wait_opt_true(&mut extra_cancel) => {
                                    close_reason = Some("revoked");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                                res = tokio::time::timeout(
                                    WS_SEND_TIMEOUT,
                                    ws_sink.send(Message::Text(text.into())),
                                ) => res,
                            };
                            if !matches!(send_res, Ok(Ok(()))) {
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                        }
                        if is_closed {
                            let _ = tokio::time::timeout(
                                WS_CLOSE_SEND_TIMEOUT,
                                ws_sink.send(Message::Close(Some(CloseFrame {
                                    code: 1000,
                                    reason: "session closed".into(),
                                }))),
                            )
                            .await;
                            break;
                        }
                    }
                    None => break,
                }
            }
            incoming = ws_stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<ClientControlFrame>(&text) {
                            Ok(ClientControlFrame::Start { sample_rate_hz, locale }) => {
                                if started {
                                    if matches!(
                                        try_enqueue_server_event(
                                            &out_tx,
                                            SpeechServerEvent::Error {
                                                code: "already_started".to_owned(),
                                                message: "speech session has already started".to_owned(),
                                            },
                                            &mut consecutive_overflow_drops,
                                        ),
                                        OutEventOutcome::Overflow | OutEventOutcome::Closed
                                    ) {
                                        close_reason = Some("slow_consumer");
                                        let _ = cancel_tx.send(true);
                                        queue.cancel();
                                        break;
                                    }
                                    continue;
                                }
                                let rate = sample_rate_hz.unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ);
                                if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
                                    if matches!(
                                        try_enqueue_server_event(
                                            &out_tx,
                                            SpeechServerEvent::Error {
                                                code: "invalid_config".to_owned(),
                                                message: format!(
                                                    "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
                                                ),
                                            },
                                            &mut consecutive_overflow_drops,
                                        ),
                                        OutEventOutcome::Overflow | OutEventOutcome::Closed
                                    ) {
                                        close_reason = Some("slow_consumer");
                                        let _ = cancel_tx.send(true);
                                        queue.cancel();
                                        break;
                                    }
                                    continue;
                                }
                                let locale = match validate_locale(locale) {
                                    Ok(val) => val,
                                    Err(msg) => {
                                        if matches!(
                                            try_enqueue_server_event(
                                                &out_tx,
                                                SpeechServerEvent::Error {
                                                    code: "invalid_config".to_owned(),
                                                    message: msg.to_owned(),
                                                },
                                                &mut consecutive_overflow_drops,
                                            ),
                                            OutEventOutcome::Overflow | OutEventOutcome::Closed
                                        ) {
                                            close_reason = Some("slow_consumer");
                                            let _ = cancel_tx.send(true);
                                            queue.cancel();
                                            break;
                                        }
                                        continue;
                                    }
                                };
                                {
                                    let mut cfg = config_slot.lock().unwrap_or_else(|p| p.into_inner());
                                    cfg.sample_rate_hz = rate;
                                    cfg.locale = locale.clone();
                                }
                                started = true;
                                let accel = service.fallback().active_backend().label().to_owned();
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Ready {
                                            session_id: session_id.clone(),
                                            sample_rate_hz: rate,
                                            locale,
                                            max_buffered_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
                                            accelerator: accel,
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                            Ok(ClientControlFrame::Finish) => {
                                if !finish_sent {
                                    finish_sent = true;
                                    queue.request_finish();
                                }
                            }
                            Ok(ClientControlFrame::Cancel) => {
                                close_reason = Some("cancelled");
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                            Err(_) => {
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Error {
                                            code: "bad_frame".to_owned(),
                                            message: "invalid speech control message".to_owned(),
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Binary(payload))) => {
                        if payload.len() > SPEECH_PCM_BACKPRESSURE_MAX_BYTES {
                            if matches!(
                                try_enqueue_server_event(
                                    &out_tx,
                                    SpeechServerEvent::Error {
                                        code: "frame_too_large".to_owned(),
                                        message: format!(
                                            "PCM16 audio frame size {} exceeds maximum {} bytes",
                                            payload.len(),
                                            SPEECH_PCM_BACKPRESSURE_MAX_BYTES
                                        ),
                                    },
                                    &mut consecutive_overflow_drops,
                                ),
                                OutEventOutcome::Overflow | OutEventOutcome::Closed
                            ) {
                                close_reason = Some("slow_consumer");
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                            continue;
                        }
                        if payload.is_empty() || payload.len() % 2 != 0 {
                            if matches!(
                                try_enqueue_server_event(
                                    &out_tx,
                                    SpeechServerEvent::Error {
                                        code: "invalid_pcm16".to_owned(),
                                        message: "PCM16 audio frames must be non-empty with an even byte length".to_owned(),
                                    },
                                    &mut consecutive_overflow_drops,
                                ),
                                OutEventOutcome::Overflow | OutEventOutcome::Closed
                            ) {
                                close_reason = Some("slow_consumer");
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                            continue;
                        }
                        if !started {
                            started = true;
                        }
                        match queue.try_push(payload.to_vec()) {
                            EnqueueOutcome::Accepted { buffered_bytes } => {
                                service.record_high_water(buffered_bytes);
                            }
                            EnqueueOutcome::Backpressure {
                                buffered_bytes,
                                limit_bytes,
                                dropped_bytes,
                            } => {
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Backpressure {
                                            session_id: session_id.clone(),
                                            buffered_bytes,
                                            limit_bytes,
                                            dropped_bytes,
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                            EnqueueOutcome::SessionEnding => {
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Error {
                                            code: "session_ending".to_owned(),
                                            message: "cannot accept PCM16 audio after finish or cancel".to_owned(),
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        let _ = tokio::time::timeout(
                            WS_CLOSE_SEND_TIMEOUT,
                            ws_sink.send(Message::Pong(data)),
                        )
                        .await;
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        let _ = cancel_tx.send(true);
                        queue.cancel();
                        break;
                    }
                }
            }
        }
    }

    // Drop `out_rx` before awaiting `consumer_task` so any bounded `out_tx.send().await` in the
    // consumer immediately unblocks instead of deadlocking teardown.
    drop(out_rx);

    if let Some(reason) = close_reason {
        let closed = SpeechServerEvent::Closed {
            session_id: session_id.clone(),
            reason: reason.to_owned(),
        };
        if let Ok(text) = serde_json::to_string(&closed) {
            let _ = tokio::time::timeout(
                WS_CLOSE_SEND_TIMEOUT,
                ws_sink.send(Message::Text(text.into())),
            )
            .await;
        }
        let _ = tokio::time::timeout(
            WS_CLOSE_SEND_TIMEOUT,
            ws_sink.send(Message::Close(Some(CloseFrame {
                code: if reason == "shutdown" { 1001 } else { 1000 },
                reason: reason.into(),
            }))),
        )
        .await;
    }

    // Ensure consumer task has completely stopped before returning (and dropping session guard).
    let _ = consumer_task.await;
    let _ = tokio::time::timeout(WS_CLOSE_SEND_TIMEOUT, ws_sink.close()).await;
}

async fn run_consumer(
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    queue: Arc<PcmBackpressureQueue>,
    config_slot: Arc<Mutex<SpeechSessionConfig>>,
    out_tx: mpsc::Sender<SpeechServerEvent>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut total_bytes: u64 = 0;

    loop {
        let work = tokio::select! {
            biased;
            () = wait_true(&mut cancel_rx) => QueueWork::Cancel,
            w = queue.next_work() => w,
        };

        match work {
            QueueWork::Chunk { data, guard } => {
                let cfg = config_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let chunk_len = data.len() as u64;
                let res = transcribe_with_fallback(
                    &service,
                    backend.as_ref(),
                    &session_id,
                    &cfg,
                    &data,
                    Some(&out_tx),
                    &mut cancel_rx,
                )
                .await;
                drop(guard);

                match res {
                    Ok(Some((partial, accel))) => {
                        total_bytes = total_bytes.saturating_add(chunk_len);
                        if !try_send_partial_event(
                            &out_tx,
                            SpeechServerEvent::Partial {
                                session_id: session_id.clone(),
                                text: partial,
                                accelerator: accel,
                            },
                        ) {
                            backend.cancel_session(&session_id).await;
                            return;
                        }
                    }
                    Ok(None) => {
                        total_bytes = total_bytes.saturating_add(chunk_len);
                    }
                    Err(ConsumerStop::Cancelled) => {
                        backend.cancel_session(&session_id).await;
                        return;
                    }
                    Err(ConsumerStop::Error(msg)) => {
                        queue.cancel();
                        backend.cancel_session(&session_id).await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Error {
                                code: "transcription_failed".to_owned(),
                                message: msg,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "error".to_owned(),
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        return;
                    }
                }
            }
            QueueWork::Finish => {
                let cfg = config_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                match finish_with_fallback(
                    &service,
                    backend.as_ref(),
                    &session_id,
                    &cfg,
                    total_bytes,
                    Some(&out_tx),
                    &mut cancel_rx,
                )
                .await
                {
                    Ok((text, accel)) => {
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Final {
                                session_id: session_id.clone(),
                                text,
                                total_bytes,
                                accelerator: accel,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "finished".to_owned(),
                            },
                            &mut cancel_rx,
                        )
                        .await;
                    }
                    Err(ConsumerStop::Cancelled) => {
                        backend.cancel_session(&session_id).await;
                    }
                    Err(ConsumerStop::Error(msg)) => {
                        backend.cancel_session(&session_id).await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Error {
                                code: "transcription_failed".to_owned(),
                                message: msg,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "error".to_owned(),
                            },
                            &mut cancel_rx,
                        )
                        .await;
                    }
                }
                return;
            }
            QueueWork::Cancel => {
                backend.cancel_session(&session_id).await;
                return;
            }
        }
    }
}

enum ConsumerStop {
    Cancelled,
    Error(String),
}

async fn transcribe_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    pcm16: &[u8],
    out_tx: Option<&mpsc::Sender<SpeechServerEvent>>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Option<(String, String)>, ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.transcribe_chunk(session_id, cfg, pcm16, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(opt_text) => {
                return Ok(opt_text.map(|t| (t, accel.label().to_owned())));
            }
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
                    if let Some(tx) = out_tx {
                        let _ = send_critical_event(
                            tx,
                            SpeechServerEvent::Fallback {
                                session_id: session_id.to_owned(),
                                previous_backend: accel.label().to_owned(),
                                active_backend: decision.active_backend.label().to_owned(),
                                reason: decision.reason.unwrap_or(fallback_label),
                            },
                            cancel_rx,
                        )
                        .await;
                    }
                    accel = decision.active_backend;
                    continue;
                }
                return Err(ConsumerStop::Error(
                    decision.reason.unwrap_or(fallback_label),
                ));
            }
            Err(err) => return Err(ConsumerStop::Error(err.to_string())),
        }
    }
    Err(ConsumerStop::Error(
        "speech transcription failed".to_owned(),
    ))
}

async fn finish_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    total_bytes: u64,
    out_tx: Option<&mpsc::Sender<SpeechServerEvent>>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, String), ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.finish_session(session_id, cfg, total_bytes, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(text) => return Ok((text, accel.label().to_owned())),
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
                    if let Some(tx) = out_tx {
                        let _ = send_critical_event(
                            tx,
                            SpeechServerEvent::Fallback {
                                session_id: session_id.to_owned(),
                                previous_backend: accel.label().to_owned(),
                                active_backend: decision.active_backend.label().to_owned(),
                                reason: decision.reason.unwrap_or(fallback_label),
                            },
                            cancel_rx,
                        )
                        .await;
                    }
                    accel = decision.active_backend;
                    continue;
                }
                return Err(ConsumerStop::Error(
                    decision.reason.unwrap_or(fallback_label),
                ));
            }
            Err(err) => return Err(ConsumerStop::Error(err.to_string())),
        }
    }
    Err(ConsumerStop::Error("speech finish failed".to_owned()))
}

/// Errors returned by [`transcribe_pcm16_oneshot`].
#[derive(Debug)]
pub enum OneshotTranscribeError {
    Cancelled,
    Failed(String),
}

/// Validates a mono 16-bit PCM RIFF/WAVE payload and returns `(sample_rate_hz, pcm16_data)`.
pub fn parse_pcm16_wav(bytes: &[u8]) -> Result<(u32, &[u8]), &'static str> {
    if bytes.len() <= 44 {
        return Err("WAV payload is shorter than the 44-byte RIFF header.");
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("WAV payload is missing the RIFF/WAVE header.");
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let limit = riff_size
        .checked_add(8)
        .ok_or("RIFF chunk size overflow.")?;
    if riff_size < 36 || limit > bytes.len() {
        return Err("RIFF chunk size exceeds WAV buffer bounds.");
    }

    let mut sample_rate_hz: Option<u32> = None;
    let mut pcm_data: Option<&[u8]> = None;
    let mut offset = 12usize;

    while offset + 8 <= limit {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
        let data_end = data_start
            .checked_add(chunk_size)
            .ok_or("WAV chunk size overflow.")?;
        let next_offset = data_end
            .checked_add(chunk_size % 2)
            .ok_or("WAV chunk offset overflow.")?;
        if data_end > limit {
            return Err("WAV chunk exceeds RIFF bounds.");
        }

        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                return Err("WAV fmt chunk is smaller than 16 bytes.");
            }
            let fmt = &bytes[data_start..data_end];
            let audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            let num_channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            let byte_rate = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
            let block_align = u16::from_le_bytes([fmt[12], fmt[13]]);
            let bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
            if audio_format != 1 {
                return Err("WAV audioFormat must be linear PCM (1).");
            }
            if num_channels != 1 {
                return Err("WAV audio must be mono (1 channel).");
            }
            if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&sample_rate) {
                return Err("WAV sampleRateHz must be between 8000 and 48000 Hz.");
            }
            if bits_per_sample != 16 || block_align != 2 || byte_rate != sample_rate * 2 {
                return Err("WAV format must be 16-bit mono PCM.");
            }
            sample_rate_hz = Some(sample_rate);
        } else if chunk_id == b"data" {
            pcm_data = Some(&bytes[data_start..data_end]);
            break;
        }

        if next_offset > limit {
            break;
        }
        offset = next_offset;
    }

    let rate = sample_rate_hz.ok_or("WAV payload is missing a valid fmt chunk.")?;
    let data = pcm_data.ok_or("WAV payload is missing a data chunk.")?;
    if data.is_empty() || data.len() % 2 != 0 {
        return Err("WAV data chunk must contain a positive, even number of PCM16 bytes.");
    }
    Ok((rate, data))
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct CancelSessionOnDrop {
    service: Arc<SpeechService>,
    session_id: String,
    armed: bool,
}

impl CancelSessionOnDrop {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CancelSessionOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let service = self.service.clone();
        let session_id = std::mem::take(&mut self.session_id);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if let Some(backend) = service.current_backend() {
                    backend.cancel_session(&session_id).await;
                }
            });
        }
    }
}

/// Runs a one-shot HTTP transcription over a registered [`SpeechService`] session, chunking
/// PCM16 payloads and applying the same GPU-to-CPU fallback and cancellation semantics as
/// `/ws/speech/{session_id}`.
pub async fn transcribe_pcm16_oneshot(
    service: &Arc<SpeechService>,
    session_id: &str,
    config: &SpeechSessionConfig,
    pcm16: &[u8],
    extra_cancel: Option<watch::Receiver<bool>>,
) -> Result<String, OneshotTranscribeError> {
    let Some(backend) = service.current_backend() else {
        return Err(OneshotTranscribeError::Failed(
            "speech transcription backend is not available".to_owned(),
        ));
    };
    if backend.supports_direct_oneshot() {
        let mut shutdown = service.subscribe_shutdown();
        let mut extra = extra_cancel;
        return tokio::select! {
            () = wait_true(&mut shutdown) => Err(OneshotTranscribeError::Cancelled),
            () = wait_opt_true(&mut extra) => Err(OneshotTranscribeError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(120), backend.transcribe_oneshot(config, pcm16)) => match result {
                Ok(Ok(text)) => Ok(text),
                Ok(Err(error)) => Err(OneshotTranscribeError::Failed(error.to_string())),
                Err(_) => Err(OneshotTranscribeError::Failed("Speech transcription timed out.".into())),
            }
        };
    }
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    let mut shutdown_rx = service.subscribe_shutdown();
    let mut extra_rx = extra_cancel;
    let _cancel_bridge_guard = AbortOnDrop(tokio::spawn(async move {
        tokio::select! {
            biased;
            () = wait_true(&mut shutdown_rx) => {
                let _ = cancel_tx.send(true);
            }
            () = wait_opt_true(&mut extra_rx) => {
                let _ = cancel_tx.send(true);
            }
        }
    }));
    let mut cancel_session_guard = CancelSessionOnDrop {
        service: service.clone(),
        session_id: session_id.to_owned(),
        armed: true,
    };

    let mut total_bytes: u64 = 0;

    for chunk in pcm16.chunks(SPEECH_PCM_BACKPRESSURE_MAX_BYTES) {
        match transcribe_with_fallback(
            service,
            backend.as_ref(),
            session_id,
            config,
            chunk,
            None,
            &mut cancel_rx,
        )
        .await
        {
            Ok(_) => {
                total_bytes = total_bytes.saturating_add(chunk.len() as u64);
            }
            Err(ConsumerStop::Cancelled) => {
                cancel_session_guard.disarm();
                backend.cancel_session(session_id).await;
                return Err(OneshotTranscribeError::Cancelled);
            }
            Err(ConsumerStop::Error(msg)) => {
                cancel_session_guard.disarm();
                backend.cancel_session(session_id).await;
                return Err(OneshotTranscribeError::Failed(msg));
            }
        }
    }

    match finish_with_fallback(
        service,
        backend.as_ref(),
        session_id,
        config,
        total_bytes,
        None,
        &mut cancel_rx,
    )
    .await
    {
        Ok((text, _accel)) => {
            cancel_session_guard.disarm();
            Ok(text)
        }
        Err(ConsumerStop::Cancelled) => {
            cancel_session_guard.disarm();
            backend.cancel_session(session_id).await;
            Err(OneshotTranscribeError::Cancelled)
        }
        Err(ConsumerStop::Error(msg)) => {
            cancel_session_guard.disarm();
            backend.cancel_session(session_id).await;
            Err(OneshotTranscribeError::Failed(msg))
        }
    }
}
