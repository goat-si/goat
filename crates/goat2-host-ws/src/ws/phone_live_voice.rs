//! Authenticated paired-phone Live Voice HTTP and WebSocket routes.
//!
//! Mounted under `speech_routes` in `phone.rs`, so every request passes both
//! `require_paired_phone` (Pen 2 Noise proof + `Phones::lists`) and
//! `require_phone_speech_scope` (`orchestration:operate`).
//!
//! Live v2 additionally requires orchestration:read for the action stream.
//! A mobile call uses remote audio. V1 watches the socket, while v2 starts watching
//! the grant at POST so revocation also covers negotiation and the wait for attachment.

use crate::speech::live_action::{
    LiveActionPort, LiveDecision, LivePermission, LivePrincipal, LiveRead, LiveResult, LiveScope,
    LiveSubscription,
};
use axum::extract::Query;
use goat2_contracts::{LiveV2Code, LiveV2Features, LiveV2Id, LiveV2Input, LiveV2Work};
use goat2_contracts::{LiveVoiceBargeInRequest, LiveVoiceSessionStartRequest};
use goat2_host_mesh::caller_authority::{self, CallerAuthority, CallerOrigin};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::speech::realtime::{
    MAX_LIVE_CONTROL_BODY_BYTES, map_live_error, run_live_ws_with_cancel, v2,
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

fn speech_unavailable() -> Response {
    live_json_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "speech_unavailable",
        "Speech service is not available on this host.",
    )
}

pub(super) async fn phone_live_v2_capabilities(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
) -> Response {
    if !live_allowed(&app.phones, &delivery) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    axum::Json(v2::capabilities(service)).into_response()
}

// Task locals do not cross the actor's Tokio spawns. Bind authority to this
// call's port so even a later decision or scope switch re-enters the grant.
struct PhoneLivePort {
    port: Arc<dyn LiveActionPort>,
    authority: CallerAuthority,
    active: Arc<AtomicBool>,
}

fn live_allowed(phones: &Phones, delivery: &PhoneDeliveryClient) -> bool {
    matches!(delivery, PhoneDeliveryClient::Client(_))
        && delivery_session_grant(phones, delivery).is_some_and(|(_, scopes)| {
            scopes.iter().any(|scope| scope == PHONE_SPEECH_SCOPE)
                && scopes.iter().any(|scope| scope == "orchestration:read")
        })
}

impl PhoneLivePort {
    fn new(
        port: Arc<dyn LiveActionPort>,
        app: &PhoneApp,
        delivery: Arc<PhoneDeliveryClient>,
    ) -> Self {
        let gate = app.gate.clone();
        let phones = app.phones.clone();
        let active = Arc::new(AtomicBool::new(true));
        let live = active.clone();
        let authority = CallerAuthority::new(move || {
            // Only a listed Noise identity can supply the phone pairing
            // used by the action bridge. Account grants are not pairings.
            matches!(delivery.as_ref(), PhoneDeliveryClient::Client(c) if !c.account_verified)
                && live.load(Ordering::Acquire)
                && !gate.is_closed()
                && live_allowed(&phones, &delivery)
        });
        Self {
            port,
            authority,
            active,
        }
    }

    async fn run<T>(&self, operation: impl Future<Output = LiveResult<T>>) -> LiveResult<T> {
        let checked = async {
            if !caller_authority::still_allowed() {
                return Err(LiveV2Code::Revoked);
            }
            let result = operation.await;
            if !caller_authority::still_allowed() {
                return Err(LiveV2Code::Revoked);
            }
            result
        };
        caller_authority::with_origin(CallerOrigin::Remote, self.authority.clone().scope(checked))
            .await
    }
}

#[async_trait::async_trait]
impl LiveActionPort for PhoneLivePort {
    fn may_send_to_vendor(&self, target: &str, receiver: &str) -> bool {
        self.port.may_send_to_vendor(target, receiver)
    }
    fn may_send_page_text(&self, receiver: &str, linked: bool) -> bool {
        self.port.may_send_page_text(receiver, linked)
    }
    fn may_quote_linked_chats(&self, receiver: &str) -> bool {
        self.port.may_quote_linked_chats(receiver)
    }
    fn transfer_changes(&self) -> (u64, usize) {
        self.port.transfer_changes()
    }
    async fn resolve(
        &self,
        principal: &LivePrincipal,
        revision: u32,
        target: &LiveV2Id,
    ) -> LiveResult<LiveScope> {
        self.run(self.port.resolve(principal, revision, target))
            .await
    }
    async fn authorize(&self, scope: &LiveScope, permission: LivePermission) -> LiveResult<()> {
        self.run(self.port.authorize(scope, permission)).await
    }
    async fn capabilities(&self, scope: &LiveScope) -> LiveResult<LiveV2Features> {
        self.run(self.port.capabilities(scope)).await
    }
    async fn subscribe(&self, scope: &LiveScope) -> LiveResult<LiveSubscription> {
        self.run(self.port.subscribe(scope)).await
    }
    async fn read(&self, scope: &LiveScope, request: LiveRead) -> LiveResult<LiveV2Work> {
        self.run(self.port.read(scope, request)).await
    }
    async fn propose(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        goal: &LiveV2Input,
    ) -> LiveResult<LiveV2Work> {
        self.run(self.port.propose(scope, event, goal)).await
    }
    async fn decide(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        request: &LiveV2Id,
        decision: LiveDecision,
    ) -> LiveResult<LiveV2Work> {
        self.run(self.port.decide(scope, event, request, decision))
            .await
    }
    async fn cancel(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        job: &LiveV2Id,
    ) -> LiveResult<LiveV2Work> {
        self.run(self.port.cancel(scope, event, job)).await
    }
    async fn save_summary(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        summary: &LiveV2Input,
    ) -> LiveResult<()> {
        self.run(self.port.save_summary(scope, event, summary))
            .await
    }
    async fn disconnect(&self, principal: &LivePrincipal) {
        // Revocation must invalidate outstanding checks, and must never
        // suppress cleanup of pending observations or approvals.
        self.active.store(false, Ordering::Release);
        caller_authority::with_origin(
            CallerOrigin::Remote,
            self.authority
                .clone()
                .scope(self.port.disconnect(principal)),
        )
        .await;
    }
}

/// Subscribe before rechecking the live grant. For a listed phone, session_grant
/// checks membership and the exact Noise key under the same lock as the scopes.
fn phone_live_v2_access(
    app: &PhoneApp,
    delivery: Arc<PhoneDeliveryClient>,
    socket: bool,
) -> Result<(v2::Owner, watch::Receiver<bool>), StatusCode> {
    let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
        return Err(StatusCode::FORBIDDEN);
    };
    let phones = app.phones.clone();
    let mut gate = app.gate.subscribe();
    let mut membership = phones.watch_membership();
    if *gate.borrow() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    if !live_allowed(&phones, &delivery) {
        return Err(StatusCode::FORBIDDEN);
    }
    let guard = if socket && !client.account_verified {
        Some(
            phones
                .connect(&client.id, &client.noise_pub)
                .ok_or(StatusCode::FORBIDDEN)?,
        )
    } else {
        None
    };
    let owner = v2::Owner::phone(&client.id, &client.noise_pub);
    let (tx, rx) = watch::channel(false);
    // The actor retains the receiver after POST. A rejected start or upgrade
    // drops it immediately, and a successful upgrade keeps the guard until teardown.
    tokio::spawn(async move {
        let _guard = guard;
        loop {
            tokio::select! {
                _ = tx.closed() => return,
                _ = gate.changed() => break,
                result = membership.changed() => {
                    if result.is_err() || !live_allowed(&phones, &delivery) {
                        break;
                    }
                }
            }
        }
        tx.send_replace(true);
        tx.closed().await;
    });
    Ok((owner, rx))
}

pub(super) async fn phone_live_v2_start(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    body: Body,
) -> Response {
    let Some(service) = app.services.speech.clone() else {
        return speech_unavailable();
    };
    let (owner, mut cancel) = match phone_live_v2_access(&app, delivery.clone(), false) {
        Ok(access) => access,
        Err(status) => return status.into_response(),
    };
    // start_http handles cancellation during negotiation. Also interrupt a
    // stalled upload before it can finish reading the request body.
    tokio::select! {
        biased;
        response = v2::start_http(service, owner, body, Some(cancel.clone()), |port| {
            Arc::new(PhoneLivePort::new(port, &app, delivery))
        }) => response,
        _ = cancel.changed() => StatusCode::FORBIDDEN.into_response(),
    }
}

pub(super) async fn phone_live_v2_upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(service) = app.services.speech.clone() else {
        return speech_unavailable();
    };
    let (owner, cancel) = match phone_live_v2_access(&app, delivery, true) {
        Ok(access) => access,
        Err(status) => return status.into_response(),
    };
    v2::upgrade(service, owner, session_id, ws, Some(cancel))
}

pub(super) async fn phone_live_capabilities(State(app): State<PhoneApp>) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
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

fn phone_settings_write_allowed(phones: &Phones, delivery: &PhoneDeliveryClient) -> bool {
    matches!(delivery, PhoneDeliveryClient::Client(_))
        && delivery_session_grant(phones, delivery)
            .is_some_and(|(_, scopes)| scopes.iter().any(|scope| scope == "settings:write"))
}

pub(super) async fn phone_live_providers(State(app): State<PhoneApp>) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    axum::Json(crate::speech::realtime::byok_http::providers_snapshot(
        service,
    ))
    .into_response()
}

pub(super) async fn phone_live_put_settings(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    body: Body,
) -> Response {
    if !phone_settings_write_allowed(&app.phones, &delivery) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024).await else {
        return live_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "Settings payload exceeds size limit.",
        );
    };
    let Ok(next) = serde_json::from_slice::<goat2_contracts::LiveVoiceSettings>(&bytes) else {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid Live Voice settings payload.",
        );
    };
    match crate::speech::realtime::byok_http::update_live_settings(service, next) {
        Ok(snap) => axum::Json(snap).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_put_provider_key(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    Path(provider): Path<String>,
    body: Body,
) -> Response {
    if !phone_settings_write_allowed(&app.phones, &delivery) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024).await else {
        return live_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "API key payload exceeds size limit.",
        );
    };
    let Ok(req) = serde_json::from_slice::<goat2_contracts::LiveVoiceKeySetRequest>(&bytes) else {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid API key request payload.",
        );
    };
    match crate::speech::realtime::byok_http::set_provider_key(service, &provider, &req.api_key) {
        Ok(snap) => axum::Json(snap).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_delete_provider_key(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    Path(provider): Path<String>,
) -> Response {
    if !phone_settings_write_allowed(&app.phones, &delivery) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    match crate::speech::realtime::byok_http::delete_provider_key(service, &provider) {
        Ok(snap) => axum::Json(snap).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_provider_voices(
    State(app): State<PhoneApp>,
    Path(provider): Path<String>,
) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    match crate::speech::realtime::byok_http::fetch_provider_voices(service, &provider).await {
        Ok(voices) => axum::Json(voices).into_response(),
        Err(err) => map_live_error(err),
    }
}

pub(super) async fn phone_live_tts(State(app): State<PhoneApp>, body: Body) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return speech_unavailable();
    };
    let Ok(bytes) = axum::body::to_bytes(body, 32 * 1024).await else {
        return live_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "TTS payload exceeds 32 KiB limit.",
        );
    };
    let Ok(req) = serde_json::from_slice::<goat2_contracts::LiveVoiceTtsRequest>(&bytes) else {
        return live_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid TTS request payload.",
        );
    };
    crate::speech::realtime::byok_http::run_tts(service, req).await
}
