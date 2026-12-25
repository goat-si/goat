//! Authenticated WebSocket PCM16 audio relay (`/ws/speech/{session_id}`) with strict 128 KiB
//! per-session backpressure accounting, plus authenticated HTTP speech status, models, and
//! bounded one-shot transcription endpoints.

mod compressed_audio;
mod http;
mod http_transcribe;
mod oneshot;
mod queue;
mod session;

pub use oneshot::{OneshotTranscribeError, parse_pcm16_wav, transcribe_pcm16_oneshot};
pub use queue::{EnqueueOutcome, PcmBackpressureQueue};
pub use session::run_session_with_cancel;

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, mpsc, watch};

use crate::http_guard::{HttpGuard, HttpGuardConfig, constant_time_token_eq};
use crate::speech::{
    SPEECH_MODELS_PATH, SPEECH_STATUS_PATH, SPEECH_TRANSCRIBE_PATH, SPEECH_WS_PATH, SpeechService,
};

use http::{
    catalog_http, model_action_http, models_http, preflight_get_http, preflight_post_http,
    status_http,
};
use http_transcribe::transcribe_http;
use session::upgrade;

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
    /// Marks a remote-mic stream (e.g. paired phone) that does not contend for this host's local
    /// microphone cooperative lock. Local sessions acquire the host lock by default.
    #[serde(default, rename = "remoteAudio")]
    remote_audio: bool,
}

impl axum::extract::FromRef<SpeechRouteState> for Arc<SpeechService> {
    fn from_ref(state: &SpeechRouteState) -> Self {
        state.service.clone()
    }
}

#[derive(Clone)]
pub(crate) struct SpeechRouteState {
    pub(crate) service: Arc<SpeechService>,
    pub(crate) ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    pub(crate) http_guard: HttpGuard,
    rejected_body_drain_semaphore: Arc<Semaphore>,
}

#[derive(Deserialize)]
struct TranscribeQuery {
    #[serde(rename = "sampleRateHz")]
    sample_rate_hz: Option<u32>,
    locale: Option<String>,
    #[serde(default, rename = "trimSilence")]
    trim_silence: Option<bool>,
}

#[derive(Deserialize)]
struct HttpTranscribeJsonRequest {
    #[serde(rename = "audioBase64")]
    audio_base64: String,
    #[serde(rename = "sampleRateHz")]
    sample_rate_hz: Option<u32>,
    locale: Option<String>,
    #[serde(default, rename = "trimSilence")]
    trim_silence: Option<bool>,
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

pub(crate) fn json_error(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
) -> Response {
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

pub(crate) fn is_bearer_authorized(service: &SpeechService, headers: &HeaderMap) -> bool {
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
    use crate::speech::realtime::{byok_http, http as live_http, v2};
    let transcribe_route = Router::new()
        .route(
            SPEECH_TRANSCRIBE_PATH,
            post(transcribe_http).options(preflight_post_http),
        )
        .layer(DefaultBodyLimit::disable());
    let byok_no_store_routes = Router::new()
        .route(
            byok_http::LIVE_VOICE_PROVIDERS_PATH,
            get(byok_http::get_providers_http).options(live_http::preflight_live_get),
        )
        .route(
            byok_http::LIVE_VOICE_PROVIDER_VOICES_PATH,
            get(byok_http::get_provider_voices_http).options(live_http::preflight_live_get),
        )
        .layer(axum::middleware::map_response(attach_no_store));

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
        .route(
            crate::speech::realtime::LIVE_VOICE_CAPABILITIES_PATH,
            get(crate::speech::realtime::http::capabilities_http)
                .options(crate::speech::realtime::http::preflight_live_get),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_SESSIONS_PATH,
            post(crate::speech::realtime::http::start_session_http)
                .options(crate::speech::realtime::http::preflight_live_post),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_BARGE_IN_PATH,
            post(crate::speech::realtime::http::barge_in_http)
                .options(crate::speech::realtime::http::preflight_live_post),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_STOP_PATH,
            post(crate::speech::realtime::http::stop_session_http)
                .options(crate::speech::realtime::http::preflight_live_post),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_WS_PATH,
            get(crate::speech::realtime::ws::upgrade_live_ws),
        )
        .route(
            v2::CAPABILITIES_PATH,
            get(live_http::capabilities_v2).options(live_http::preflight_live_get),
        )
        .route(
            v2::SESSIONS_PATH,
            post(live_http::start_v2).options(live_http::preflight_live_post),
        )
        .route(
            v2::STOP_PATH,
            post(live_http::stop_v2).options(live_http::preflight_live_post),
        )
        .route(v2::WS_PATH, get(live_http::upgrade_v2))
        .merge(byok_no_store_routes)
        .route(
            byok_http::LIVE_VOICE_SETTINGS_PATH,
            axum::routing::put(byok_http::put_settings_http).options(byok_http::preflight_live_put),
        )
        .route(
            byok_http::LIVE_VOICE_PROVIDER_KEY_PATH,
            axum::routing::put(byok_http::put_provider_key_http)
                .delete(byok_http::delete_provider_key_http)
                .options(byok_http::preflight_live_put),
        )
        .route(
            byok_http::LIVE_VOICE_TTS_PATH,
            post(byok_http::post_tts_http).options(live_http::preflight_live_post),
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

async fn attach_no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(crate) fn attach_origin_cors(guard: &HttpGuard, headers: &HeaderMap, response: &mut Response) {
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

pub(crate) fn preflight_response(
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

/// Client JSON control frames sent over `/ws/speech/{session_id}`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientControlFrame {
    Start {
        #[serde(rename = "sampleRateHz")]
        sample_rate_hz: Option<u32>,
        locale: Option<String>,
        #[serde(default)]
        vad: Option<crate::speech::VadSessionOptions>,
        /// Requests host cooperative audio capture locking on remote streams (`?remoteAudio=true`
        /// or paired-phone proxy sessions). Local host `/ws/speech/{id}` connections always enforce
        /// the host audio lock and cannot disable it via `acquireAudioLock: false`.
        #[serde(default, rename = "acquireAudioLock")]
        acquire_audio_lock: Option<bool>,
        #[serde(default, rename = "captureKind")]
        capture_kind: Option<crate::speech::AudioCaptureKind>,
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
    Vad {
        #[serde(rename = "sessionId")]
        session_id: String,
        event: crate::speech::VadEventKind,
        #[serde(rename = "rmsDbfs")]
        rms_dbfs: i32,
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
