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
pub const MAX_LIVE_CONTROL_BODY_BYTES: usize = 256 * 1024;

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

pub fn map_live_error(err: LiveVoiceError) -> Response {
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
        LiveVoiceError::AuthForbidden(msg) => {
            json_error(StatusCode::FORBIDDEN, "consumer_oauth_forbidden", msg)
        }
        blocked @ LiveVoiceError::TransferBlocked => json_error(
            StatusCode::FORBIDDEN,
            goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            blocked.to_string(),
        ),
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

use super::{
    SpeechService, gemini,
    v2::{self, Cancel, lock},
};
use axum::extract::ws::WebSocket;
use axum::extract::{Query, WebSocketUpgrade};
use goat2_contracts::{
    LIVE_V2_CLIENT_MAX_BYTES, LiveV2Capabilities, LiveV2Code as Code, LiveV2Features, LiveV2Id,
    LiveV2Provider, LiveV2Scope, LiveV2Start, LiveV2Status, LiveV2Transport as Transport,
    LiveVoiceByokProvider,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, watch},
    time::timeout,
};

pub(crate) async fn capabilities_v2(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    let mut response = if is_bearer_authorized(&state.service, &headers) {
        Json(v2::capabilities(&state.service)).into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn start_v2(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = if is_bearer_authorized(&state.service, &headers) {
        v2::start_http(
            state.service,
            Owner::local(),
            body,
            None,
            std::convert::identity,
        )
        .await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn upgrade_v2(
    State(state): State<SpeechRouteState>,
    Path(id): Path<String>,
    Query(query): Query<super::ws::LiveWsAuthQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.contains_key(axum::http::header::ORIGIN)
        && state.http_guard.allowed_origin_header(&headers).is_none()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !super::ws::v2_authorized(&state, &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let caps = v2::SocketCaps::parse(query.caps.as_deref());
    claim(state.service, Owner::local(), id, ws, None, caps)
}

/// Ends one session by id, whether or not its socket is attached. A page that abandons a start needs
/// no socket to let go of the microphone.
pub(crate) async fn stop_v2(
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
        let manager = state.service.live_voice().clone();
        match manager.v2.stop(&Owner::local(), &session_id).await {
            None => map_live_error(LiveVoiceError::NotFound),
            Some(true) => Json(serde_json::json!({ "ok": true })).into_response(),
            // The call is over, and its provider is still being shut down.
            Some(false) => (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "ok": true, "releasing": true })),
            )
                .into_response(),
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

#[derive(Clone, PartialEq, Eq)]
pub struct Owner {
    pub(super) subject: String,
    // The action port gets a stable authenticated subject. The socket
    // additionally has to prove the same Noise identity used at POST.
    phone_key: Option<[u8; 32]>,
}
impl Owner {
    pub(super) fn local() -> Self {
        Self {
            subject: "local:owner".to_owned(),
            phone_key: None,
        }
    }
    pub(super) fn remote(&self) -> bool {
        self.phone_key.is_some()
    }

    pub fn phone(device: &str, key: &str) -> Self {
        Self {
            subject: format!("phone:{device}"),
            phone_key: Some(Sha256::digest(key.as_bytes()).into()),
        }
    }
}

pub(super) struct Attachment {
    pub(super) socket: WebSocket,
    pub(super) cancel: Cancel,
    pub(super) caps: v2::SocketCaps,
}
pub(super) struct Entry {
    pub(super) owner: Owner,
    /// The chat the call is on now, as `thread:<id>` or `bot:<id>`.
    pub(super) target: std::sync::Arc<Mutex<String>>,
    pub(super) attach: mpsc::Sender<Attachment>,
    /// The media does not run through the socket, so the call can outlive one.
    pub(super) outlives_socket: bool,
    pub(super) claimed: bool,
    /// The page that holds the call said it comes back after a loss.
    pub(super) resumable: bool,
    /// Set by the call while no socket is attached to it and it waits for one to return.
    pub(super) detached: Arc<AtomicBool>,
    pub(super) end: Arc<Notify>,
    pub(super) stop: watch::Sender<bool>,
}
impl Entry {
    /// The first socket always may. A later one only replaces a socket of a page that comes back:
    /// after sleep or a network change the host can still believe in the old one.
    fn claimable(&self, caps: v2::SocketCaps) -> bool {
        !self.claimed || (self.resumable && caps.reattach)
    }
}
#[derive(Default)]
pub(super) struct Registry {
    pub(super) entries: Mutex<HashMap<String, Entry>>,
    last_epoch: AtomicU64,
}
impl Registry {
    pub(super) fn targets(&self) -> Vec<String> {
        let entries = lock(&self.entries);
        entries.values().map(|e| lock(&e.target).clone()).collect()
    }

    pub(super) fn next_epoch(&self) -> Result<LiveV2Id, Code> {
        let previous = self
            .last_epoch
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Code::Limit)?;
        LiveV2Id::new((previous + 1).to_string()).ok_or(Code::Limit)
    }

    pub(super) async fn shutdown(&self) {
        let entries = std::mem::take(&mut *lock(&self.entries));
        for entry in entries.values() {
            entry.stop.send_replace(true);
        }
        let _ = timeout(super::BRIDGE_STOP_TIMEOUT, async {
            for entry in entries.values() {
                entry.stop.closed().await;
            }
        })
        .await;
    }

    /// Ends the matching sessions and waits, within a bound, until they let go of everything. None
    /// when there is no such session, otherwise whether all of them were released in time.
    async fn end(&self, matches: impl Fn(&str, &Entry) -> bool) -> Option<bool> {
        let ending: Vec<_> = lock(&self.entries)
            .iter()
            .filter(|(id, entry)| matches(id, entry))
            .map(|(_, entry)| {
                entry.end.notify_one();
                entry.stop.clone()
            })
            .collect();
        if ending.is_empty() {
            return None;
        }
        let released = timeout(super::BRIDGE_STOP_TIMEOUT, async {
            for stop in &ending {
                stop.closed().await;
            }
        });
        Some(released.await.is_ok())
    }

    pub(super) async fn stop(&self, owner: &Owner, session_id: &str) -> Option<bool> {
        self.end(|id, entry| id == session_id && entry.owner == *owner)
            .await
    }

    /// A new call replaces this owner's calls that only wait for a socket to come back. They hold the
    /// microphone and a slot, and the person has moved on.
    pub(super) async fn end_detached(&self, owner: &Owner) {
        self.end(|_, entry| entry.owner == *owner && entry.detached.load(Ordering::Acquire))
            .await;
    }
}

pub(super) fn target_kind(target: &LiveV2Id) -> Result<LiveV2Scope, Code> {
    let valid = |s: &str| !s.is_empty() && s.trim() == s && !s.contains(':');
    match target.as_str().split_once(':') {
        Some(("thread", name)) if valid(name) => Ok(LiveV2Scope::Thread),
        Some(("bot", name)) if valid(name) => Ok(LiveV2Scope::Bot),
        Some(("bot", tab))
            if tab
                .split_once(":thread:")
                .is_some_and(|(b, t)| valid(b) && valid(t)) =>
        {
            Ok(LiveV2Scope::Bot)
        }
        _ => Err(Code::InvalidFrame),
    }
}

pub(super) fn inactive() -> LiveV2Features {
    LiveV2Features {
        can_type: false,
        can_save_summary: false,
        work_scopes: vec![],
        observations: vec![],
        playback_feedback: false,
    }
}

/// Global discovery is media-only. Scope permissions are negotiated at start.
pub fn capabilities(service: &SpeechService) -> LiveV2Capabilities {
    let manager = service.live_voice();
    let mut caps = LiveV2Capabilities {
        features: inactive(),
        transports: vec![],
        providers: vec![],
        unavailable_reason: None,
    };
    let disabled = std::env::var("GOAT2_LIVE_DISABLED_TRANSPORTS").unwrap_or_default();
    let mut offer = |name: &str, t, p, ready: bool| {
        if ready && !service.is_shutting_down() && !disabled.split(',').any(|v| v.trim() == name) {
            caps.transports.push(t);
            caps.providers.push(p);
        }
    };
    offer(
        "codex_webrtc",
        Transport::CodexWebrtc,
        LiveV2Provider::Codex,
        manager
            .codex_starter
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_available(),
    );
    offer(
        "openai_webrtc",
        Transport::OpenaiWebrtc,
        LiveV2Provider::Openai,
        manager
            .byok_broker
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .configured_providers()
            .contains(&LiveVoiceByokProvider::Openai),
    );
    let live_settings = service.settings().live_voice;
    let gemini_model_override = live_settings.models.get("gemini").map(String::as_str);
    offer(
        "gemini_pcm",
        Transport::GeminiPcm,
        LiveV2Provider::Gemini,
        gemini::available(service.data_dir(), gemini_model_override),
    );
    offer(
        "xai_pcm",
        Transport::XaiPcm,
        LiveV2Provider::Xai,
        super::grok_realtime::available(service.data_dir()),
    );
    offer(
        "local_stt",
        Transport::LocalStt,
        LiveV2Provider::Local,
        live_settings.hearing_provider == goat2_contracts::LiveVoiceHearingProvider::Local
            && service.local_stt_readiness().0,
    );
    if caps.transports.is_empty() {
        caps.unavailable_reason = Some(Code::TransportUnavailable);
    }
    caps
}

fn error_response(code: Code) -> Response {
    let status = match code {
        Code::InvalidFrame => StatusCode::BAD_REQUEST,
        Code::Limit => StatusCode::PAYLOAD_TOO_LARGE,
        Code::NotAllowed | Code::Revoked | Code::ScopeChanged => StatusCode::FORBIDDEN,
        Code::Overloaded => StatusCode::TOO_MANY_REQUESTS,
        Code::MicBusy => StatusCode::CONFLICT,
        Code::ProviderError => StatusCode::BAD_GATEWAY,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    (
        status,
        Json(LiveV2Status {
            code,
            recoverable: matches!(code, Code::Overloaded | Code::MicBusy | Code::Disconnected),
            retry_after_ms: None,
        }),
    )
        .into_response()
}

pub(super) async fn cancelled(rx: &mut Cancel) {
    if let Some(rx) = rx {
        let _ = rx.wait_for(|v| *v).await;
    } else {
        std::future::pending().await
    }
}

/// Bind the registered port once per authenticated call, before handing it
/// to the recorder and any independent action tasks it spawns.
pub async fn start_http(
    service: Arc<SpeechService>,
    owner: Owner,
    body: Body,
    mut cancel: Cancel,
    bind: impl FnOnce(
        Arc<dyn crate::live_action::LiveActionPort>,
    ) -> Arc<dyn crate::live_action::LiveActionPort>,
) -> Response {
    let Ok(bytes) = axum::body::to_bytes(body, super::MAX_LIVE_CONTROL_BODY_BYTES).await else {
        return error_response(Code::Limit);
    };
    let Ok(req) = serde_json::from_slice::<LiveV2Start>(&bytes) else {
        return error_response(Code::InvalidFrame);
    };
    let mut shutdown = Some(service.subscribe_shutdown());
    let port = service.live_action_port().map(bind);
    let retained = cancel.clone();
    let result = tokio::select! {
        biased;
        _ = cancelled(&mut cancel) => Err(Code::Revoked),
        _ = cancelled(&mut shutdown) => Err(Code::HostOffline),
        result = timeout(Duration::from_secs(35), v2::start(service, owner, req, retained, port)) => {
            result.unwrap_or(Err(Code::StartFailed))
        }
    };
    match result {
        Ok(started) => (StatusCode::CREATED, Json(started)).into_response(),
        Err(code) => error_response(code),
    }
}

/// The socket of a client that asks for nothing beyond the first version (paired phones).
pub fn upgrade(
    service: Arc<SpeechService>,
    owner: Owner,
    session_id: String,
    ws: WebSocketUpgrade,
    cancel: Cancel,
) -> Response {
    claim(
        service,
        owner,
        session_id,
        ws,
        cancel,
        v2::SocketCaps::default(),
    )
}

/// Do not consume the claim until the HTTP upgrade actually succeeded. Expiry
/// and competing sockets take the same lock and only one can win.
fn claim(
    service: Arc<SpeechService>,
    owner: Owner,
    session_id: String,
    ws: WebSocketUpgrade,
    cancel: Cancel,
    caps: v2::SocketCaps,
) -> Response {
    let manager = service.live_voice().clone();
    {
        let sessions = lock(&manager.v2.entries);
        let Some(entry) = sessions.get(&session_id).filter(|e| e.owner == owner) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if !entry.claimable(caps) {
            return StatusCode::CONFLICT.into_response();
        }
    }
    ws.max_message_size(LIVE_V2_CLIENT_MAX_BYTES)
        .max_frame_size(LIVE_V2_CLIENT_MAX_BYTES)
        .on_upgrade(move |socket| async move {
            let mut sessions = lock(&manager.v2.entries);
            if let Some(entry) = sessions
                .get_mut(&session_id)
                .filter(|e| e.owner == owner && e.claimable(caps))
            {
                let attachment = Attachment {
                    socket,
                    cancel,
                    caps,
                };
                if entry.attach.try_send(attachment).is_ok() {
                    entry.claimed = true;
                    entry.resumable = entry.outlives_socket && caps.reattach;
                }
            }
        })
}
