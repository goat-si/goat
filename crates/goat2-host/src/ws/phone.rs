//! The phone router (R-D phones slice 4; Wave B-1): what a paired phone reaches over a Pen 2
//! `ServiceFrom::Client` delivery on service `goat2`.
//!
//! A dedicated axum Router served exclusively by [serve_phones] over an internal
//! `axum::serve::Listener` — never mounted on a TCP listener and never reading UI bearer tokens.
//! The Pen Noise session proof plus [Phones::lists] is the sole authority.
//!
//! On every WebSocket open, this module sends `HostFrame::PhoneHello` as the very first frame
//! before reading or sending any other frame, tracks `connected` and `last_seen_at` via a RAII
//! guard, terminates the connection immediately on phone revocation or Pen session end, and
//! enforces an exhaustive allow/deny policy over every [ClientFrame] variant.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use futures_util::SinkExt;
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, HostFrame, MeshHello, limits,
};
use goat2_mesh::pen::{LiveStream, ServiceClient};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::assets::AssetService;
use crate::assets::uploads::AttachmentUploads;
use crate::phones::{PhoneConnectionGuard, Phones};
use crate::speech::{SPEECH_WS_PATH, SpeechService, SpeechSessionConfig};
use crate::ws::peer::{PeerIo, peer_io};
use crate::ws::{InboxWires, Tx, WsOptions, connection, error, phone_app, send};

/// The WebSocket path paired mobile clients open on the Pen `goat2` service
/// (`apps/mobile/src/connection/penSocket.ts:79`).
pub const PHONE_WS_PATH: &str = "/ws";

/// HTTP voice prewarm path mounted on the paired-phone Pen router.
pub const PHONE_VOICE_PREWARM_PATH: &str = "/api/voice/prewarm";

/// HTTP voice transcription path mounted on the paired-phone Pen router.
pub const PHONE_VOICE_TRANSCRIBE_PATH: &str = "/api/voice/transcribe";

/// Hard request body size cap for `POST /api/voice/transcribe` (22 MiB, matching GOAT 1
/// `VOICE_TRANSCRIPTION_MAX_REQUEST_BYTES` in `packages/v1/contracts/src/voice.ts:14`).
pub const VOICE_TRANSCRIBE_MAX_BODY_BYTES: usize = 22 * 1024 * 1024;

/// The phone wire protocol range this host speaks (`phone_hello.hello.protocolVersion`,
/// `minProtocolVersion`), matching `ws/peer.rs` (`MESH_PROTOCOL` / `MESH_MIN_PROTOCOL`).
pub const PHONE_PROTOCOL: u32 = crate::ws::peer::MESH_PROTOCOL;
pub const PHONE_MIN_PROTOCOL: u32 = crate::ws::peer::MESH_MIN_PROTOCOL;

/// Optional host HTTP/WS services mounted alongside `/ws` on the paired-phone router.
#[derive(Clone, Default)]
pub struct PhoneServices {
    pub assets: Option<Arc<AssetService>>,
    pub uploads: Option<Arc<AttachmentUploads>>,
    pub speech: Option<Arc<SpeechService>>,
}

/// This host's [MeshHello] carried inside [HostFrame::PhoneHello].
pub fn phone_mesh_hello() -> MeshHello {
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities: Vec::new(),
        host_version: crate::server::version(),
    }
}

/// Builds [MeshHello] advertising the tunnel/media/command capabilities mounted on this phone router.
pub fn phone_mesh_hello_for(services: &PhoneServices) -> MeshHello {
    let mut capabilities = vec![
        "secret_requests".to_owned(),
        "computer_use_stop".to_owned(),
        "host_memory".to_owned(),
        "usage_ledger".to_owned(),
        crate::ws::peer::MESH_CAP_EFFECTIVE_CWD.to_owned(),
    ];
    if services.assets.is_some() || services.uploads.is_some() || services.speech.is_some() {
        capabilities.push("http_tunnel".to_owned());
    }
    if services.assets.is_some() && services.uploads.is_some() {
        capabilities.push("attachments".to_owned());
    }
    if services
        .speech
        .as_ref()
        .is_some_and(|speech| speech.is_backend_attached())
    {
        capabilities.push("speech".to_owned());
    }
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities,
        host_version: crate::server::version(),
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Controls the lifetime of all phone WebSocket streams admitted by one Pen service session.
/// Calling [PhoneGate::close_all] immediately closes every active phone stream (matching
/// `PeerAccess::close_all` for peer streams when a session ends).
#[derive(Clone)]
pub struct PhoneGate {
    closed: watch::Sender<bool>,
}

impl PhoneGate {
    pub fn new() -> Self {
        Self {
            closed: watch::channel(false).0,
        }
    }

    pub fn close_all(&self) {
        self.closed.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.closed.subscribe()
    }
}

impl Default for PhoneGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Verifies a Pen `ServiceFrom::Client` delivery against this host's current phone list.
/// Returns `None` (dropping and closing the stream) if the phone is not listed (for example,
/// revoked locally while the Pen node has not yet accepted the updated client list).
pub fn accept_phone_delivery(
    phones: &Phones,
    client: ServiceClient,
    rest: Vec<u8>,
    stream: LiveStream,
) -> Option<(PeerIo, ServiceClient)> {
    if !phones.lists(&client.id, &client.noise_pub) {
        tracing::info!(
            phone = %client.id,
            "phone stream refused: not a listed phone"
        );
        return None;
    }
    tracing::info!(phone = %client.id, "phone stream accepted");
    Some((peer_io(rest, stream), client))
}

#[derive(Debug, Clone)]
struct PhoneAddr(Arc<ServiceClient>);

struct PhoneListener {
    rx: mpsc::Receiver<(PeerIo, ServiceClient)>,
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PhoneListener>>
    for PhoneAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PhoneListener>) -> Self {
        stream.remote_addr().clone()
    }
}

impl axum::serve::Listener for PhoneListener {
    type Io = PeerIo;
    type Addr = PhoneAddr;

    async fn accept(&mut self) -> (PeerIo, PhoneAddr) {
        match self.rx.recv().await {
            Some((io, client)) => (io, PhoneAddr(Arc::new(client))),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PhoneAddr> {
        Ok(PhoneAddr(Arc::new(ServiceClient {
            id: String::new(),
            noise_pub: String::new(),
        })))
    }
}

#[derive(Clone)]
struct PhoneAuth {
    phones: Arc<Phones>,
    gate: PhoneGate,
}

#[derive(Clone)]
struct PhoneApp {
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
    inbox_wires: Arc<InboxWires>,
    services: PhoneServices,
}

/// The phone router (only ever served by [serve_phones]), using the host's own assets and uploads
/// services.
pub fn phone_router(
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
) -> Router {
    let services = PhoneServices {
        assets: host.assets(),
        uploads: host.uploads(),
        speech: None,
    };
    phone_router_with_services(host, phones, gate, options, services)
}

/// The phone router (only ever served by [serve_phones]), mounting `/ws`, `/api/assets/{token}/{name}`,
/// `/api/attachments/upload/{token}`, `/ws/speech/{session_id}`, `/api/voice/prewarm`, and
/// `/api/voice/transcribe` — all gated strictly by paired-phone Pen Noise identity + [Phones::lists]
/// + [PhoneGate] (never UI bearer tokens).
pub fn phone_router_with_services(
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
    services: PhoneServices,
) -> Router {
    let auth = PhoneAuth {
        phones: phones.clone(),
        gate: gate.clone(),
    };
    let assets_router = services.assets.clone().map(crate::assets::router);
    let uploads_router = services.uploads.clone().map(crate::assets::upload_router);
    let app = PhoneApp {
        host,
        phones,
        gate,
        options,
        inbox_wires: Arc::default(),
        services,
    };
    let transcribe_route = Router::new()
        .route(
            PHONE_VOICE_TRANSCRIBE_PATH,
            axum::routing::post(phone_voice_transcribe),
        )
        .layer(DefaultBodyLimit::max(VOICE_TRANSCRIBE_MAX_BODY_BYTES))
        .with_state(app.clone());
    let mut router = Router::new()
        .route(PHONE_WS_PATH, axum::routing::get(upgrade))
        .route(SPEECH_WS_PATH, axum::routing::get(phone_speech_upgrade))
        .route(
            PHONE_VOICE_PREWARM_PATH,
            axum::routing::post(phone_voice_prewarm),
        )
        .with_state(app)
        .merge(transcribe_route);
    if let Some(assets) = assets_router {
        router = router.merge(assets);
    }
    if let Some(uploads) = uploads_router {
        router = router.merge(uploads);
    }
    router.layer(axum::middleware::from_fn_with_state(
        auth,
        require_paired_phone,
    ))
}

async fn require_paired_phone(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if auth.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Some(ConnectInfo(PhoneAddr(client))) = req.extensions().get::<ConnectInfo<PhoneAddr>>()
    else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !auth.phones.lists(&client.id, &client.noise_pub) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// Serves paired phone streams (Pen `ServiceFrom::Client` deliveries) with [phone_router] until
/// dropped.
pub async fn serve_phones(streams: mpsc::Receiver<(PeerIo, ServiceClient)>, router: Router) {
    let listener = PhoneListener { rx: streams };
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PhoneAddr>(),
    )
    .await;
}

/// Live state held by [super::connection] for an authenticated phone stream.
pub(super) struct PhoneSession {
    client: Arc<ServiceClient>,
    phones: Arc<Phones>,
    membership: watch::Receiver<u64>,
    gate: watch::Receiver<bool>,
    _guard: PhoneConnectionGuard,
}

impl PhoneSession {
    /// Live membership, gate, and host-authoritative scope check.
    pub(super) fn frame_allowed(&self, frame: &ClientFrame) -> bool {
        if *self.gate.borrow() {
            return false;
        }
        let Some((_trust_level, scopes)) = self
            .phones
            .session_grant(&self.client.id, &self.client.noise_pub)
        else {
            return false;
        };
        phone_frame_allowed_for_scopes(frame, &scopes)
    }

    /// Synchronous membership and gate check so a frame racing with revocation or Pen session end
    /// can never execute (even if the socket arm wins a `tokio::select!` poll).
    pub(super) fn is_still_active(&self) -> bool {
        !*self.gate.borrow() && self.phones.lists(&self.client.id, &self.client.noise_pub)
    }

    /// Resolves immediately when the Pen service session ends or this phone is removed/replaced
    /// in [Phones]. Cancel-safe for use inside `tokio::select!`.
    pub(super) async fn wait_closed(&mut self) {
        loop {
            if *self.gate.borrow() {
                tracing::info!(phone = %self.client.id, "pen service session ended: closing phone stream");
                return;
            }
            tokio::select! {
                res = self.gate.changed() => {
                    if res.is_err() || *self.gate.borrow() {
                        tracing::info!(phone = %self.client.id, "pen service session ended: closing phone stream");
                        return;
                    }
                }
                res = self.membership.changed() => {
                    if res.is_err() || !self.phones.lists(&self.client.id, &self.client.noise_pub) {
                        tracing::info!(phone = %self.client.id, "phone revoked: closing phone stream");
                        return;
                    }
                }
            }
        }
    }
}

async fn upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(client)): ConnectInfo<PhoneAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(rejection) = crate::phone_pairing::validate_origin(&headers) {
        tracing::warn!(
            phone = %client.id,
            reason = rejection.reason(),
            "phone WebSocket upgrade rejected due to untrusted origin"
        );
        return rejection.into_response();
    }
    if app.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if headers.contains_key(axum::http::header::ORIGIN) {
        tracing::warn!(
            phone = %client.id,
            "phone stream refused: browser Origin header is not allowed"
        );
        return StatusCode::FORBIDDEN.into_response();
    }
    if !app.phones.lists(&client.id, &client.noise_pub) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((environment_id, label)) = crate::phone_pairing::phone_machine(app.host.as_ref())
    else {
        tracing::warn!(
            phone = %client.id,
            "phone stream refused: this host's machine identity is not known yet"
        );
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| phone_connection(socket, app, client, environment_id, label))
}

async fn phone_connection(
    mut socket: WebSocket,
    app: PhoneApp,
    client: Arc<ServiceClient>,
    environment_id: String,
    label: String,
) {
    // Subscribe BEFORE checking membership or session state so a revocation or session close
    // racing with the WebSocket upgrade cannot be missed.
    let gate = app.gate.subscribe();
    let membership = app.phones.watch_membership();
    if *gate.borrow() {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    }
    let Some(guard) = app.phones.connect(&client.id, &client.noise_pub) else {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let Some((trust_level, scopes)) = app.phones.session_grant(&client.id, &client.noise_pub)
    else {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let mut session = PhoneSession {
        client: client.clone(),
        phones: app.phones.clone(),
        membership,
        gate,
        _guard: guard,
    };
    let hello = HostFrame::PhoneHello {
        hello: phone_mesh_hello_for(&app.services),
        environment_id,
        label,
        phone_id: client.id.clone(),
        trust_level: Some(trust_level),
        scopes: Some(scopes),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        tracing::error!(phone = %client.id, "phone_hello failed to serialize; closing stream");
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(limits::MESH_HELLO_WAIT_SECS);
    let sent = tokio::select! {
        res = tokio::time::timeout_at(deadline, socket.send(Message::Text(hello_text.into()))) => {
            matches!(res, Ok(Ok(())))
        }
        () = session.wait_closed() => false,
    };
    if !sent {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    }
    connection(
        socket,
        phone_app(app.host, app.options, app.inbox_wires),
        Some(session),
    )
    .await;
}

fn voice_json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, axum::Json(json!({ "message": message.into() }))).into_response()
}

/// Spawns a watcher that flips the returned `watch::Receiver<bool>` to `true` as soon as
/// `PhoneGate` closes or `client` is removed/replaced in `Phones`.
fn spawn_phone_cancel_watcher(
    phones: Arc<Phones>,
    gate: &PhoneGate,
    client: Arc<ServiceClient>,
) -> (watch::Receiver<bool>, tokio::task::JoinHandle<()>) {
    let mut gate_rx = gate.subscribe();
    let mut membership_rx = phones.watch_membership();
    let initially_cancelled = *gate_rx.borrow() || !phones.lists(&client.id, &client.noise_pub);
    let (cancel_tx, cancel_rx) = watch::channel(initially_cancelled);
    let task = tokio::spawn(async move {
        if initially_cancelled {
            return;
        }
        loop {
            tokio::select! {
                res = gate_rx.changed() => {
                    if res.is_err() || *gate_rx.borrow() {
                        let _ = cancel_tx.send(true);
                        return;
                    }
                }
                res = membership_rx.changed() => {
                    if res.is_err() || !phones.lists(&client.id, &client.noise_pub) {
                        let _ = cancel_tx.send(true);
                        return;
                    }
                }
            }
        }
    });
    (cancel_rx, task)
}

async fn phone_speech_upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(client)): ConnectInfo<PhoneAddr>,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if app.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !app.phones.lists(&client.id, &client.noise_pub) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !crate::speech::is_valid_session_id(&session_id) {
        return (StatusCode::BAD_REQUEST, "invalid speech session_id").into_response();
    }
    let Some(service) = app.services.speech.clone() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech transcription backend is not available",
        )
            .into_response();
    };
    if !service.is_backend_attached() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech transcription backend is not available",
        )
            .into_response();
    }
    if service.is_shutting_down() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech service is shutting down",
        )
            .into_response();
    }
    let Some(session_guard) = service.try_register_session(session_id.clone()) else {
        return (StatusCode::CONFLICT, "speech session_id is already active").into_response();
    };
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
            let Some(_phone_guard) = phones.connect(&client.id, &client.noise_pub) else {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            };
            let Some(backend) = service.current_backend() else {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            };
            crate::speech::relay::run_session_with_cancel(
                socket,
                service,
                backend,
                session_id,
                session_guard,
                Some(cancel_rx),
            )
            .await;
        })
}

async fn phone_voice_prewarm(State(app): State<PhoneApp>) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    };
    if !service.is_backend_attached() || service.is_shutting_down() {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    }
    (
        StatusCode::OK,
        axum::Json(json!({ "ok": true, "ready": true })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceTranscribeRequest {
    audio_base64: String,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    sample_rate_hz: Option<u32>,
    #[serde(default)]
    duration_ms: Option<f64>,
    #[serde(default)]
    locale: Option<String>,
}

async fn phone_voice_transcribe(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(client)): ConnectInfo<PhoneAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Some(content_length) = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<usize>().ok())
        && content_length > VOICE_TRANSCRIBE_MAX_BODY_BYTES
    {
        return voice_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Voice transcription payload exceeds the 16 MiB limit.",
        );
    }
    let bytes = match axum::body::to_bytes(body, VOICE_TRANSCRIBE_MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return voice_json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Voice transcription payload exceeds the 16 MiB limit.",
            );
        }
    };
    let Some(service) = app.services.speech.clone() else {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    };
    if !service.is_backend_attached() || service.is_shutting_down() {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    }
    let payload: VoiceTranscribeRequest = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "Invalid voice transcription JSON request.",
            );
        }
    };
    if let Some(mime) = payload.mime_type.as_deref() {
        let base = mime.split(';').next().unwrap_or("").trim();
        if !base.eq_ignore_ascii_case("audio/wav")
            && !base.eq_ignore_ascii_case("audio/x-wav")
            && !base.eq_ignore_ascii_case("audio/wave")
        {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "Voice transcription only accepts audio/wav payloads.",
            );
        }
    }
    if let Some(duration_ms) = payload.duration_ms
        && (!duration_ms.is_finite() || duration_ms <= 0.0)
    {
        return voice_json_error(
            StatusCode::BAD_REQUEST,
            "durationMs must be a positive finite number.",
        );
    }
    let locale = match payload.locale {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > 64 {
                return voice_json_error(
                    StatusCode::BAD_REQUEST,
                    "locale must be between 1 and 64 characters.",
                );
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let normalized_b64: String = payload
        .audio_base64
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if normalized_b64.is_empty() {
        return voice_json_error(StatusCode::BAD_REQUEST, "audioBase64 must not be empty.");
    }
    let wav_bytes = match base64::engine::general_purpose::STANDARD
        .decode(normalized_b64.as_bytes())
    {
        Ok(decoded) => decoded,
        Err(_) => {
            return voice_json_error(StatusCode::BAD_REQUEST, "audioBase64 is not valid base64.");
        }
    };
    let (wav_sample_rate, pcm16) = match crate::speech::relay::parse_pcm16_wav(&wav_bytes) {
        Ok(parsed) => parsed,
        Err(reason) => return voice_json_error(StatusCode::BAD_REQUEST, reason),
    };
    if let Some(declared_rate) = payload.sample_rate_hz {
        if !(crate::speech::relay::MIN_SAMPLE_RATE_HZ..=crate::speech::relay::MAX_SAMPLE_RATE_HZ)
            .contains(&declared_rate)
        {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "sampleRateHz must be between 8000 and 48000 Hz.",
            );
        }
        if declared_rate != wav_sample_rate {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "Declared sampleRateHz does not match WAV header sample rate.",
            );
        }
    }

    let (cancel_rx, watcher) =
        spawn_phone_cancel_watcher(app.phones.clone(), &app.gate, client.clone());
    let _watcher_guard = AbortOnDrop(watcher);
    if *cancel_rx.borrow() {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Phone session is no longer active.",
        );
    }
    let session_id = format!("phone-http-{}", uuid::Uuid::new_v4().simple());
    let Some(_session_guard) = service.try_register_session(session_id.clone()) else {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    };
    let config = SpeechSessionConfig {
        sample_rate_hz: wav_sample_rate,
        locale,
    };
    let outcome = crate::speech::relay::transcribe_pcm16_oneshot(
        &service,
        &session_id,
        &config,
        pcm16,
        Some(cancel_rx),
    )
    .await;

    match outcome {
        Ok(text) => (StatusCode::OK, axum::Json(json!({ "text": text }))).into_response(),
        Err(crate::speech::relay::OneshotTranscribeError::Cancelled) => voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription was cancelled.",
        ),
        Err(crate::speech::relay::OneshotTranscribeError::Failed(msg)) => {
            voice_json_error(StatusCode::BAD_GATEWAY, msg)
        }
    }
}

/// Scope/policy requirement for one [ClientFrame] on a Pen phone/device WebSocket connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneFramePolicy {
    /// Connection-level protocol control (`pong`, `unsubscribe`) allowed for any live pairing.
    SessionControl,
    /// Requires this GOAT 1 scope (`AuthEnvironmentScope`) in the pairing record's scopes.
    Scope(&'static str),
    /// Strictly local-UI-only by explicit product or security decision (never allowed over Pen).
    LocalUiOnly,
}

/// Exhaustive frame -> required scope / policy mapping for every [ClientFrame] variant.
///
/// Intentionally has NO wildcard arm so any newly added [ClientFrame] requires an explicit
/// authorization decision before it can compile. Matches GOAT 1 `RpcAuthorization.ts` for all
/// scope-gated operations while preserving Verdict 49 and explicit local-UI-only boundaries.
pub fn phone_frame_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // Protocol housekeeping allowed for any authenticated Pen session.
        ClientFrame::Pong { .. } | ClientFrame::Unsubscribe { .. } => {
            PhoneFramePolicy::SessionControl
        }

        // orchestration:read (includes remote-thread reads routed to bound peers)
        ClientFrame::SubscribeThread { .. }
        | ClientFrame::ReadPage { .. }
        | ClientFrame::ResyncItem { .. }
        | ClientFrame::SubscribeCards { .. }
        | ClientFrame::SubscribeProjects { .. }
        | ClientFrame::SubscribeInbox { .. }
        | ClientFrame::SubscribeAttention { .. }
        | ClientFrame::SubscribeProviders { .. }
        | ClientFrame::RefreshProviders { .. }
        | ClientFrame::SubscribeHostStatus { .. }
        | ClientFrame::SubscribeFleet { .. }
        | ClientFrame::SubscribeFleetSummary { .. }
        | ClientFrame::OpenMachine { .. }
        | ClientFrame::GetMachineNewThreadOptions { .. }
        | ClientFrame::SetMachineInterest { .. }
        | ClientFrame::SubscribeSettings { .. }
        | ClientFrame::ComputerUsePermissions { .. }
        | ClientFrame::ListComputerUseApps { .. }
        | ClientFrame::ListDesktopApps { .. }
        | ClientFrame::GetTurnItem { .. }
        | ClientFrame::VcsDiff { .. }
        | ClientFrame::VcsPatch { .. }
        | ClientFrame::ListRefs { .. }
        | ClientFrame::GitStatus { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::ThreadPullRequest { .. }
        | ClientFrame::SubscribePullRequest { .. }
        | ClientFrame::SearchThreads { .. }
        | ClientFrame::ListWorktrees { .. }
        | ClientFrame::GetThreadWorkspaceStatus { .. }
        | ClientFrame::ListScheduledTasks { .. } => PhoneFramePolicy::Scope("orchestration:read"),

        // orchestration:operate (includes remote-thread writes routed to bound peers)
        ClientFrame::SendInput { .. }
        | ClientFrame::StartThread { .. }
        | ClientFrame::StopThread { .. }
        | ClientFrame::ResolveRequest { .. }
        | ClientFrame::StopAgents { .. }
        | ClientFrame::ResumeQueue { .. }
        | ClientFrame::RetryThread { .. }
        | ClientFrame::ForkThread { .. }
        | ClientFrame::MergeBack { .. }
        | ClientFrame::ArchiveThread { .. }
        | ClientFrame::RenameThread { .. }
        | ClientFrame::RegenerateThreadTitle { .. }
        | ClientFrame::ChangeThread { .. }
        | ClientFrame::ChangeThreadWorkspace { .. }
        | ClientFrame::HandoffWorktree { .. }
        | ClientFrame::HandoffTakeOver { .. }
        | ClientFrame::SettleThread { .. }
        | ClientFrame::UnsettleThread { .. }
        | ClientFrame::SnoozeThread { .. }
        | ClientFrame::UnsnoozeThread { .. }
        | ClientFrame::SetAutoSettle { .. }
        | ClientFrame::PinThread { .. }
        | ClientFrame::UnpinThread { .. }
        | ClientFrame::ReorderPinnedThread { .. }
        | ClientFrame::DeleteThread { .. }
        // Allowed on owner-paired devices per GOAT 1 RpcAuthorization.ts @ 916b5ccc1b2:
        // - ListDeleteReceipts: AuthOrchestrationReadScope (`orchestration:read`, RpcAuthorization.ts:95)
        // - RestoreDeletedThread, PurgeDeleteReceipt: AuthOrchestrationOperateScope (`orchestration:operate`, RpcAuthorization.ts:69)
        // Both are in AuthStandardClientScopes (packages/contracts/src/auth.ts:182-201); narrowing is by pairing trust level.
        | ClientFrame::ListDeleteReceipts { .. }
        | ClientFrame::RestoreDeletedThread { .. }
        | ClientFrame::PurgeDeleteReceipt { .. }
        | ClientFrame::EditQueued { .. }
        | ClientFrame::CancelQueued { .. }
        | ClientFrame::ReorderQueued { .. }
        | ClientFrame::PromoteToSteer { .. }
        | ClientFrame::MarkRead { .. }
        | ClientFrame::CreateBot { .. }
        | ClientFrame::UpdateBot { .. }
        | ClientFrame::ArchiveBot { .. }
        | ClientFrame::RestoreBot { .. }
        | ClientFrame::CreateAssetUrl { .. }
        | ClientFrame::CreateAttachmentUploadUrl { .. }
        | ClientFrame::AnswerSecretRequest { .. }
        | ClientFrame::CreateProject { .. }
        | ClientFrame::UpdateProject { .. }
        | ClientFrame::DeleteProject { .. }
        | ClientFrame::OpenProjectFolder { .. }
        | ClientFrame::RemoveWorktree { .. }
        | ClientFrame::RestoreThreadWorkspace { .. }
        | ClientFrame::McpAppRequest { .. }
        | ClientFrame::RunScheduledTask { .. }
        // Allowed: emergency computer-use stop from a paired phone (resume stays desktop-only)
        | ClientFrame::StopComputerUse { .. } => PhoneFramePolicy::Scope("orchestration:operate"),

        // Verdict 49: allowed on phone socket ONLY when toggling `enabled` and leaving every other
        // mutable field omitted. Destructure every field explicitly (no `..`) so any newly added
        // field requires an explicit security decision before compiling.
        ClientFrame::UpdateScheduledTask {
            req_id: _,
            client_request_id: _,
            scheduled_task_id: _,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
        } => {
            if enabled.is_some()
                && title.is_none()
                && prompt.is_none()
                && schedule.is_none()
                && notification_policy.is_none()
                && bound_thread_id.is_none()
                && fresh_session.is_none()
            {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }

        // diagnostics:read
        ClientFrame::SubscribeUsage { .. } | ClientFrame::QueryUsage { .. } => {
            PhoneFramePolicy::Scope("diagnostics:read")
        }

        // filesystem:read / filesystem:write
        ClientFrame::WorkspaceListEntries { .. }
        | ClientFrame::BrowseDirectory { .. }
        | ClientFrame::WorkspaceReadFile { .. }
        | ClientFrame::WorkspaceAssetUrl { .. }
        | ClientFrame::WorkspaceGitStatus { .. }
        | ClientFrame::WorkspaceSearchEntries { .. }
        | ClientFrame::WorkspaceSearchContents { .. }
        | ClientFrame::SubscribeWorkspace { .. } => PhoneFramePolicy::Scope("filesystem:read"),
        ClientFrame::WorkspaceWriteFile { .. } => PhoneFramePolicy::Scope("filesystem:write"),

        // terminal:read / terminal:operate
        ClientFrame::TerminalList { .. } | ClientFrame::SubscribeTerminal { .. } => {
            PhoneFramePolicy::Scope("terminal:read")
        }
        ClientFrame::TerminalOpen { .. }
        | ClientFrame::TerminalOpenTui { .. }
        | ClientFrame::TerminalClose { .. }
        | ClientFrame::TerminalClear { .. }
        | ClientFrame::TerminalRestart { .. }
        | ClientFrame::TerminalInput { .. }
        | ClientFrame::TerminalResize { .. } => PhoneFramePolicy::Scope("terminal:operate"),

        // source-control:write
        ClientFrame::GitRunAction { .. } => PhoneFramePolicy::Scope("source-control:write"),

        // memory:read / memory:write
        ClientFrame::SubscribeMemory { .. }
        | ClientFrame::MemoryListFiles { .. }
        | ClientFrame::MemoryReadFile { .. }
        | ClientFrame::MemorySearch { .. }
        | ClientFrame::MemoryListHistoryRuns { .. }
        | ClientFrame::MemoryEffectivePrompt { .. }
        | ClientFrame::ListBotNotes { .. } => PhoneFramePolicy::Scope("memory:read"),
        ClientFrame::MemoryWriteFile { .. }
        | ClientFrame::MemoryForget { .. }
        | ClientFrame::MemoryRemoveFile { .. }
        | ClientFrame::WriteBotNotes { .. } => PhoneFramePolicy::Scope("memory:write"),

        // settings:write (matches GOAT 1 GLOBAL_SKILLS_WS_METHODS.globalRescan -> settings:write
        // and owner-paired dev import / dismiss; apps/server/src/auth/RpcAuthorization.ts:157)
        ClientFrame::RescanGlobalSkills { .. }
        | ClientFrame::ImportFromDev { .. }
        | ClientFrame::DismissDevImportOffer { .. } => PhoneFramePolicy::Scope("settings:write"),

        // LocalUiOnly: explicit product & security boundaries preserved from existing policy.
        // - Desktop screen relay
        ClientFrame::DesktopScreenAttach { .. }
        | ClientFrame::ScreenTabReply { .. }
        | ClientFrame::PermissionGuideReply { .. }
        | ClientFrame::ScreenTabEvent { .. }
        // - Phone pairing & management (local UI only; invites hold QR secrets)
        | ClientFrame::SubscribePhones { .. }
        | ClientFrame::CreatePhoneInvite { .. }
        | ClientFrame::AnswerPhonePairing { .. }
        | ClientFrame::CancelPhoneInvite { .. }
        | ClientFrame::RemovePhones { .. }
        // - Host-local native app icon URL minting (desktop-only)
        | ClientFrame::NativeAppIconUrl { .. }
        // - Host-local settings, MCP, global skill deletion, and raw secret vault CRUD
        | ClientFrame::UpdateSettings { .. }
        | ClientFrame::UpsertMcpServer { .. }
        | ClientFrame::RemoveMcpServer { .. }
        | ClientFrame::RemoveGlobalSkill { .. }
        | ClientFrame::ListSecrets { .. }
        | ClientFrame::CreateSecret { .. }
        | ClientFrame::RotateSecret { .. }
        | ClientFrame::RevokeSecret { .. }
        // - Provider install, auth, and instance management
        | ClientFrame::ProviderInstallStart { .. }
        | ClientFrame::ProviderInstallCancel { .. }
        | ClientFrame::ProviderAuthStart { .. }
        | ClientFrame::ProviderAuthRespond { .. }
        | ClientFrame::ProviderAuthCancel { .. }
        | ClientFrame::ProviderAuthLogout { .. }
        | ClientFrame::AcceptAcpRegistryUrlAuth { .. }
        | ClientFrame::SearchAcpRegistry { .. }
        | ClientFrame::PrepareAcpRegistryAgent { .. }
        | ClientFrame::SetProviderInstance { .. }
        | ClientFrame::DeleteProviderInstance { .. }
        // - Storage cleanup, machine trust/admin, CUA app revocation & resume (StopComputerUse is allowed above)
        | ClientFrame::RunStorageCleanup { .. }
        | ClientFrame::RespondWorktreeCleanupPreview { .. }
        | ClientFrame::SubscribeStorageCleanup { .. }
        | ClientFrame::ForgetMachine { .. }
        | ClientFrame::TrustMachine { .. }
        | ClientFrame::RevokeComputerUseApp { .. }
        | ClientFrame::ResumeComputerUse { .. }
        // - Host-local memory subsystem maintenance
        | ClientFrame::MemorySyncNow { .. }
        | ClientFrame::MemoryCompact { .. }
        | ClientFrame::MemoryRebuildIndex { .. }
        | ClientFrame::MemoryDreamNow { .. }
        | ClientFrame::MemoryCancelDream { .. }
        | ClientFrame::MemoryDreamPending { .. }
        | ClientFrame::MemoryDreamResolve { .. }
        | ClientFrame::MemoryTurnReceipt { .. }
        | ClientFrame::MemoryApprovePendingL1 { .. }
        | ClientFrame::MemoryRejectPendingL1 { .. }
        | ClientFrame::MemoryRevertRun { .. }
        | ClientFrame::MemorySemanticAction { .. }
        // - Git branch create/checkout/delete & checkpoint file revert
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitDeleteBranch { .. }
        | ClientFrame::RevertCheckpoint { .. }
        // - Verdict 49: scheduled task creation and permanent deletion stay desktop-only
        | ClientFrame::CreateScheduledTask { .. }
        | ClientFrame::DeleteScheduledTask { .. }
        // - Permanent bot deletion stays local-UI-only (reversible archive_bot / restore_bot allowed)
        | ClientFrame::DeleteBot { .. }
        // - SSH host bootstrap, fleet updates, project clones, OpenCodex sync, manual PR links
        | ClientFrame::SshHostPrepare { .. }
        | ClientFrame::FleetUpdateCheck { .. }
        | ClientFrame::FleetUpdateApply { .. }
        | ClientFrame::SubscribeProjectClones { .. }
        | ClientFrame::CloneProject { .. }
        | ClientFrame::CancelProjectClone { .. }
        | ClientFrame::OpencodexSync { .. }
        | ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }
        // Desktop live preview frame streams stay local UI only.
        | ClientFrame::SubscribePreviewFrames { .. } => PhoneFramePolicy::LocalUiOnly,
    }
}

/// Checks whether `frame` is authorized for a paired Pen session holding `scopes`.
pub fn phone_frame_allowed_for_scopes<S: AsRef<str>>(frame: &ClientFrame, scopes: &[S]) -> bool {
    match phone_frame_policy(frame) {
        PhoneFramePolicy::SessionControl => true,
        PhoneFramePolicy::Scope(required) => scopes.iter().any(|s| s.as_ref() == required),
        PhoneFramePolicy::LocalUiOnly => false,
    }
}

/// Checks whether `frame` is authorized for a standard owner-paired Pen session
/// (`AUTH_STANDARD_CLIENT_SCOPES`).
pub fn phone_frame_allowed(frame: &ClientFrame) -> bool {
    phone_frame_allowed_for_scopes(frame, goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES)
}

/// Denies a raw pre-decode frame (such as `desktop_screen_attach`) on a phone connection.
pub(super) fn deny_raw_frame(tx: &Tx, value: &serde_json::Value) {
    let req_id = value
        .get("reqId")
        .and_then(serde_json::Value::as_str)
        .filter(|r| !r.is_empty() && r.encode_utf16().count() <= 256)
        .map(str::to_owned);
    let sub_id = value
        .get("subId")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 256)
        .map(str::to_owned);
    error(
        tx,
        sub_id,
        req_id,
        "not_authorized",
        "this frame is not allowed on a phone connection",
    );
}

/// Denies a decoded [ClientFrame] that is not authorized on a phone connection.
pub(super) fn deny_frame(
    tx: &Tx,
    frame: &ClientFrame,
    req_id: Option<String>,
    sub_id: Option<String>,
) {
    if crate::api::is_command(frame)
        && let Some(req_id) = req_id
    {
        send(
            tx,
            HostFrame::command_err(
                req_id,
                CommandError {
                    code: AgentSurfaceErrorCode::PermissionDenied,
                    reason: "not_authorized".into(),
                    message: "this command is not allowed on a phone connection".into(),
                    retryable: false,
                    details: None,
                },
            ),
        );
        return;
    }
    error(
        tx,
        sub_id,
        req_id,
        "not_authorized",
        "this frame is not allowed on a phone connection",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use futures_util::StreamExt as _;
    use goat2_contracts::attachment_upload::{AttachmentImageMimeType, AttachmentUploadRequest};
    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, RuntimeMode, ThreadCreated, ThreadId,
        ThreadKind,
    };
    use serde_json::json;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use crate::assets::AssetSource;
    use crate::assets::uploads::AttachmentUploads;
    use crate::speech::{
        AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
        SpeechBackendError, SpeechServerEvent, SpeechSessionConfig,
    };
    use crate::store::{LaneAStore, ThreadStore as _};

    #[test]
    fn phone_hello_serializes_with_exact_wire_rules() {
        let frame = HostFrame::PhoneHello {
            hello: phone_mesh_hello(),
            environment_id: "mac-studio-1".into(),
            label: "Mac Studio".into(),
            phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            trust_level: Some(goat2_contracts::PhoneTrustLevel::Owner),
            scopes: Some(crate::phones::default_owner_scopes()),
        };
        let value = serde_json::to_value(&frame).expect("PhoneHello must serialize");
        assert_eq!(value["type"], "phone_hello");
        assert_eq!(value["environmentId"], "mac-studio-1");
        assert_eq!(value["label"], "Mac Studio");
        assert_eq!(value["phoneId"], "aaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert_eq!(value["trustLevel"], "owner");
        assert!(
            value["scopes"]
                .as_array()
                .is_some_and(|a| a.len() == goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.len())
        );
        assert_eq!(value["hello"]["protocolVersion"], PHONE_PROTOCOL);
        assert_eq!(value["hello"]["minProtocolVersion"], PHONE_MIN_PROTOCOL);
        assert_eq!(value["hello"]["capabilities"], json!([]));
        assert_eq!(value["hello"]["hostVersion"], crate::server::version());

        let decoded: HostFrame =
            serde_json::from_value(value).expect("PhoneHello must round-trip cleanly");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn phone_frame_policy_enforces_required_scopes_for_narrowed_pairings() {
        let browse: ClientFrame = serde_json::from_value(json!({
            "type": "browse_directory",
            "reqId": "r1",
            "clientRequestId": "c1",
            "partialPath": "/tmp/"
        }))
        .unwrap();
        let cards: ClientFrame =
            serde_json::from_value(json!({"type": "subscribe_cards", "subId": "s1"})).unwrap();
        let rescan: ClientFrame = serde_json::from_value(json!({
            "type": "rescan_global_skills",
            "reqId": "r2",
            "clientRequestId": "c2"
        }))
        .unwrap();
        let pong: ClientFrame =
            serde_json::from_value(json!({"type": "pong", "at": "2026-12-03T00:00:00Z"})).unwrap();

        let read_only = ["orchestration:read"];
        assert!(phone_frame_allowed_for_scopes(&cards, &read_only));
        assert!(phone_frame_allowed_for_scopes(&pong, &read_only));
        assert!(!phone_frame_allowed_for_scopes(&browse, &read_only));
        assert!(!phone_frame_allowed_for_scopes(&rescan, &read_only));

        let with_fs = ["orchestration:read", "filesystem:read"];
        assert!(phone_frame_allowed_for_scopes(&browse, &with_fs));
        assert!(!phone_frame_allowed_for_scopes(&rescan, &with_fs));

        let empty: [&str; 0] = [];
        assert!(phone_frame_allowed_for_scopes(&pong, &empty));
        assert!(!phone_frame_allowed_for_scopes(&cards, &empty));
        assert!(!phone_frame_allowed_for_scopes(&browse, &empty));
    }

    #[test]
    fn phone_remote_thread_frames_match_local_policy() {
        let machine = json!({"nodeId": "peer-1", "name": "Peer"});
        let samples = [
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
            json!({"type":"read_page","reqId":"r","threadId":"t","before":5,"limit":10}),
            json!({"type":"send_input","reqId":"r","clientRequestId":"c","threadId":"t","text":"hello","mode":"followup"}),
            json!({"type":"start_thread","reqId":"r","clientRequestId":"c","threadId":"t","kind":"user"}),
            json!({"type":"stop_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
            json!({"type":"resolve_request","reqId":"r","clientRequestId":"c","threadId":"t","requestId":"q","outcome":"cancel"}),
        ];
        for local in samples {
            let local_frame: ClientFrame = serde_json::from_value(local.clone())
                .unwrap_or_else(|e| panic!("local {local}: {e}"));
            let mut remote = local;
            remote["machine"] = machine.clone();
            let remote_frame: ClientFrame = serde_json::from_value(remote).expect("remote frame");
            assert!(phone_frame_allowed(&local_frame));
            assert_eq!(
                phone_frame_allowed(&remote_frame),
                phone_frame_allowed(&local_frame)
            );
        }
        let resync: ClientFrame =
            serde_json::from_value(json!({"type":"resync_item","subId":"s","itemId":"i"})).unwrap();
        assert!(phone_frame_allowed(&resync));
        // This distinct machine field labels a desktop screen relay and must remain denied.
        let screen: ClientFrame = serde_json::from_value(json!({
            "type":"desktop_screen_attach", "reqId":"r", "version":2,
            "epoch":"0123456789abcdef0123456789abcdef", "relayCredential":"A".repeat(43),
            "machine":"peer-1"
        }))
        .unwrap();
        assert!(!phone_frame_allowed(&screen));
    }

    #[test]
    fn phone_frame_policy_allows_mobile_and_denies_local_admin_frames() {
        let allowed_samples = [
            json!({"type": "subscribe_cards", "subId": "c1"}),
            json!({"type": "subscribe_thread", "subId": "t1", "threadId": "th-1"}),
            json!({"type": "unsubscribe", "subId": "c1"}),
            json!({"type": "pong", "at": "2026-12-01T00:00:00Z"}),
            json!({"type": "subscribe_projects", "subId": "p1"}),
            json!({"type": "subscribe_inbox", "subId": "i1"}),
            json!({"type": "subscribe_host_status", "subId": "h1"}),
            json!({"type": "subscribe_fleet", "subId": "f1"}),
            json!({"type": "subscribe_fleet_summary", "subId": "fs1"}),
            json!({
                "type": "open_machine",
                "reqId": "r-om",
                "clientRequestId": "c-om",
                "machine": {"nodeId": "node-1", "name": "Mac Studio"}
            }),
            json!({
                "type": "set_machine_interest",
                "reqId": "r-smi",
                "clientRequestId": "c-smi",
                "machine": {"nodeId": "node-1", "name": "Mac Studio"},
                "level": "visible"
            }),
            json!({"type": "subscribe_settings", "subId": "s1"}),
            json!({"type": "subscribe_memory", "subId": "m1"}),
            json!({"type": "memory_list_files", "reqId": "r-ml", "clientRequestId": "c-ml"}),
            json!({
                "type": "memory_read_file",
                "reqId": "r-mr",
                "clientRequestId": "c-mr",
                "path": "USER.md"
            }),
            json!({
                "type": "memory_write_file",
                "reqId": "r-mw",
                "clientRequestId": "c-mw",
                "path": "USER.md",
                "content": "hello"
            }),
            json!({
                "type": "memory_search",
                "reqId": "r-ms",
                "clientRequestId": "c-ms",
                "query": "hello"
            }),
            json!({
                "type": "memory_forget",
                "reqId": "r-mf",
                "clientRequestId": "c-mf",
                "sentence": "hello"
            }),
            json!({
                "type": "memory_list_history_runs",
                "reqId": "r-mlhr",
                "clientRequestId": "c-mlhr",
                "limit": 10
            }),
            json!({
                "type": "memory_effective_prompt",
                "reqId": "r-mep",
                "clientRequestId": "c-mep"
            }),
            json!({"type": "subscribe_usage", "subId": "u1"}),
            json!({"type": "query_usage", "reqId": "r-qu", "refresh": true}),
            json!({"type": "archive_bot", "reqId": "r9", "clientRequestId": "c9", "botId": "bot-1"}),
            json!({"type": "restore_bot", "reqId": "r10", "clientRequestId": "c10", "botId": "bot-1"}),
            json!({"type": "stop_computer_use", "reqId": "cua-stop-1", "clientRequestId": "cid-stop-1", "reason": "phone_emergency_stop"}),
            // CORE-P9 newly unblocked phone commands:
            json!({
                "type": "workspace_write_file",
                "reqId": "r20",
                "clientRequestId": "c20",
                "cwd": "/tmp/repo",
                "threadId": "thread-1",
                "relativePath": "README.md",
                "contents": "hello"
            }),
            json!({
                "type": "workspace_asset_url",
                "reqId": "r21",
                "clientRequestId": "c21",
                "cwd": "/tmp/repo",
                "relativePath": "logo.png"
            }),
            json!({
                "type": "create_asset_url",
                "reqId": "r22",
                "clientRequestId": "c22",
                "threadId": "th-1",
                "attachmentId": "att-1"
            }),
            json!({
                "type": "create_attachment_upload_url",
                "reqId": "r23",
                "clientRequestId": "c23",
                "threadId": "th-1",
                "attachment": {
                    "type": "image",
                    "name": "photo.png",
                    "mimeType": "image/png",
                    "sizeBytes": 128
                }
            }),
            json!({
                "type": "answer_secret_request",
                "reqId": "r24",
                "clientRequestId": "c24",
                "threadId": "th-1",
                "requestId": "req-1",
                "answer": { "type": "decline" }
            }),
            json!({
                "type": "open_project_folder",
                "reqId": "r25",
                "clientRequestId": "c25",
                "workspaceRoot": "/tmp/repo"
            }),
            json!({"type": "rescan_global_skills", "reqId": "r26", "clientRequestId": "c26"}),
            json!({"type": "computer_use_permissions", "reqId": "r27", "clientRequestId": "c27"}),
            json!({"type": "list_desktop_apps", "reqId": "r28", "clientRequestId": "c28"}),
            json!({"type": "list_computer_use_apps", "reqId": "r29", "clientRequestId": "c29", "threadId": "th-1"}),
            json!({"type": "pull_request_list", "reqId": "r30", "clientRequestId": "c30", "cwd": "/repo", "state": "all", "involvement": "all", "limit": 20}),
        ];
        for sample in allowed_samples {
            let frame: ClientFrame = serde_json::from_value(sample.clone())
                .unwrap_or_else(|e| panic!("failed to decode allowed sample {sample}: {e}"));
            assert!(phone_frame_allowed(&frame), "expected allowed for {sample}");
        }

        let denied_samples = [
            json!({"type": "subscribe_phones", "subId": "ph1"}),
            json!({"type": "create_phone_invite", "reqId": "r1", "clientRequestId": "c1"}),
            json!({
                "type": "answer_phone_pairing",
                "reqId": "r2",
                "clientRequestId": "c2",
                "pairingId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "accept": true
            }),
            json!({
                "type": "cancel_phone_invite",
                "reqId": "r3",
                "clientRequestId": "c3",
                "inviteId": "0Fh_z1uKAGoODu_-"
            }),
            json!({
                "type": "remove_phones",
                "reqId": "r4",
                "clientRequestId": "c4",
                "phoneIds": ["aaaaaaaaaaaaaaaaaaaaaaaaaa"]
            }),
            json!({"type": "subscribe_storage_cleanup", "subId": "sc1"}),
            json!({"type": "memory_sync_now", "reqId": "r-msync", "clientRequestId": "c-msync"}),
            json!({"type": "memory_compact", "reqId": "r-mc", "clientRequestId": "c-mc"}),
            json!({"type": "memory_rebuild_index", "reqId": "r-mri", "clientRequestId": "c-mri"}),
            json!({"type": "memory_dream_now", "reqId": "r-mdn", "clientRequestId": "c-mdn", "dryRun": true}),
            json!({"type": "memory_cancel_dream", "reqId": "r-mcd", "clientRequestId": "c-mcd"}),
            json!({"type": "memory_dream_pending", "reqId": "r-mdp", "clientRequestId": "c-mdp"}),
            json!({"type": "memory_dream_resolve", "reqId": "r-mdr", "clientRequestId": "c-mdr", "approve": true}),
            json!({"type": "memory_turn_receipt", "reqId": "r-mtr", "clientRequestId": "c-mtr", "threadId": "thread-1", "turnId": "turn-1"}),
            json!({"type": "memory_approve_pending_l1", "reqId": "r-mapl", "clientRequestId": "c-mapl"}),
            json!({"type": "memory_reject_pending_l1", "reqId": "r-mrpl", "clientRequestId": "c-mrpl"}),
            json!({"type": "memory_revert_run", "reqId": "r-mrr", "clientRequestId": "c-mrr", "runId": "run-1"}),
            json!({"type": "memory_semantic_action", "reqId": "r-msa", "clientRequestId": "c-msa", "action": "rebuild"}),
            json!({
                "type": "forget_machine",
                "reqId": "r-fm",
                "clientRequestId": "c-fm",
                "nodeId": "node-1"
            }),
            json!({
                "type": "trust_machine",
                "reqId": "r-tm",
                "clientRequestId": "c-tm",
                "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "deviceId": "node-1"
            }),
            json!({"type": "update_settings", "reqId": "r12", "clientRequestId": "c12"}),
            json!({"type": "delete_provider_instance", "reqId": "r5", "clientRequestId": "c5", "instanceId": "codex"}),
            json!({"type": "resume_computer_use", "reqId": "r9", "clientRequestId": "c9"}),
            json!({"type": "git_create_branch", "reqId": "r10", "clientRequestId": "c10", "cwd": "/tmp", "branch": "feat/x"}),
            json!({"type": "git_checkout_branch", "reqId": "r11", "clientRequestId": "c11", "cwd": "/tmp", "branch": "main"}),
            json!({"type": "git_delete_branch", "reqId": "r12", "clientRequestId": "c12", "cwd": "/tmp", "branch": "feat/x"}),
            json!({"type": "revert_checkpoint", "reqId": "r13", "clientRequestId": "c13", "threadId": "th-1", "restoreFiles": true}),
            json!({"type": "delete_bot", "reqId": "r11", "clientRequestId": "c11", "botId": "bot-1"}),
            json!({"type": "list_secrets", "reqId": "sec-1", "clientRequestId": "cid-sec-1"}),
            json!({
                "type": "create_secret",
                "reqId": "sec-2",
                "clientRequestId": "cid-sec-2",
                "name": "API_KEY",
                "scope": "global",
                "value": "canary-super-secret-value-9f8e7d6c"
            }),
            json!({
                "type": "rotate_secret",
                "reqId": "sec-3",
                "clientRequestId": "cid-sec-3",
                "id": "sec_0123456789abcdef0123456789abcdef",
                "value": "canary-super-secret-value-9f8e7d6c"
            }),
            json!({
                "type": "revoke_secret",
                "reqId": "sec-4",
                "clientRequestId": "cid-sec-4",
                "id": "sec_0123456789abcdef0123456789abcdef"
            }),
            json!({
                "type": "link_thread_pull_request",
                "reqId": "r9",
                "clientRequestId": "c9",
                "threadId": "thr-1",
                "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42}
            }),
            json!({
                "type": "unlink_thread_pull_request",
                "reqId": "r10",
                "clientRequestId": "c10",
                "threadId": "thr-1",
                "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42}
            }),
        ];
        for sample in denied_samples {
            let frame: ClientFrame = serde_json::from_value(sample.clone())
                .unwrap_or_else(|e| panic!("failed to decode denied sample {sample}: {e}"));
            assert!(!phone_frame_allowed(&frame), "expected denied for {sample}");
        }
    }

    #[test]
    fn phone_frame_policy_allows_operational_scheduled_tasks_and_denies_mutations() {
        let allowed_samples = [
            json!({
                "type": "list_scheduled_tasks",
                "reqId": "r-list-1",
                "clientRequestId": "c-list-1"
            }),
            json!({
                "type": "list_scheduled_tasks",
                "reqId": "r-list-2",
                "clientRequestId": "c-list-2",
                "projectId": "proj-1"
            }),
            json!({
                "type": "run_scheduled_task",
                "reqId": "r-run-1",
                "clientRequestId": "c-run-1",
                "scheduledTaskId": "task-1"
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-1",
                "clientRequestId": "c-upd-1",
                "scheduledTaskId": "task-1",
                "enabled": true
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-2",
                "clientRequestId": "c-upd-2",
                "scheduledTaskId": "task-1",
                "enabled": false
            }),
        ];
        for sample in allowed_samples {
            let frame: ClientFrame = serde_json::from_value(sample.clone())
                .unwrap_or_else(|e| panic!("failed to decode allowed sample {sample}: {e}"));
            assert!(phone_frame_allowed(&frame), "expected allowed for {sample}");
        }

        let denied_samples = [
            // Create and delete remain strictly desktop-only
            json!({
                "type": "create_scheduled_task",
                "reqId": "r-create-1",
                "clientRequestId": "c-create-1",
                "title": "Morning check",
                "prompt": "Check build status",
                "schedule": { "type": "interval", "everyMs": 60_000 }
            }),
            json!({
                "type": "delete_scheduled_task",
                "reqId": "r-del-1",
                "clientRequestId": "c-del-1",
                "scheduledTaskId": "task-1"
            }),
            // Update without `enabled` is denied
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-noop",
                "clientRequestId": "c-upd-noop",
                "scheduledTaskId": "task-1"
            }),
            // Update with `enabled` plus ANY other mutable field is denied
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-title",
                "clientRequestId": "c-upd-title",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "title": "Renamed from phone"
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-prompt",
                "clientRequestId": "c-upd-prompt",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "prompt": "Altered prompt"
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-schedule",
                "clientRequestId": "c-upd-schedule",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "schedule": { "type": "interval", "everyMs": 120_000 }
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-notify",
                "clientRequestId": "c-upd-notify",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "notificationPolicy": "failed_runs_only"
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-bound",
                "clientRequestId": "c-upd-bound",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "boundThreadId": "th-1"
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-unbind",
                "clientRequestId": "c-upd-unbind",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "boundThreadId": null
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-fresh-false",
                "clientRequestId": "c-upd-fresh-false",
                "scheduledTaskId": "task-1",
                "enabled": false,
                "freshSession": false
            }),
            json!({
                "type": "update_scheduled_task",
                "reqId": "r-upd-fresh-true",
                "clientRequestId": "c-upd-fresh-true",
                "scheduledTaskId": "task-1",
                "enabled": true,
                "freshSession": true
            }),
        ];
        for sample in denied_samples {
            let frame: ClientFrame = serde_json::from_value(sample.clone())
                .unwrap_or_else(|e| panic!("failed to decode denied sample {sample}: {e}"));
            assert!(!phone_frame_allowed(&frame), "expected denied for {sample}");
        }
    }

    #[tokio::test]
    async fn phone_gate_close_all_wakes_subscribers() {
        let gate = PhoneGate::new();
        assert!(!gate.is_closed());
        let mut rx = gate.subscribe();
        gate.close_all();
        assert!(gate.is_closed());
        rx.changed().await.unwrap();
        assert!(*rx.borrow());
    }

    #[tokio::test]
    async fn phone_ws_streams_cua_state_allows_stop_denies_resume_and_rejects_untrusted_origin() {
        use futures_util::StreamExt as _;
        use tokio_tungstenite::tungstenite::{self, Message as WsMsg};

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

        std::fs::create_dir_all(data_dir.join("mesh")).unwrap();
        std::fs::write(
            data_dir.join("mesh/phones.json"),
            serde_json::to_vec(&json!({
                "phones": [{
                    "id": phone_id,
                    "noisePub": phone_key,
                    "name": "Test Phone",
                    "platform": "ios",
                    "pairedAt": "2026-12-01T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut opts =
            crate::core::HostOptions::new(data_dir.clone(), 1, "ui-token".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        let (store, _) = crate::store::LaneAStore::open_unsynced(&data_dir).unwrap();
        let fake = crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default());
        let stall = crate::stall::StallRecorder::open(&data_dir).unwrap();
        let host = Arc::new(
            crate::core::Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap(),
        );
        let machine: goat2_contracts::MachineRef = serde_json::from_value(json!({
            "nodeId": "host-env-1",
            "name": "Host Machine"
        }))
        .unwrap();
        host.set_machine(machine);

        let phones = Arc::new(Phones::load(&data_dir));
        let gate = PhoneGate::new();
        let (stream_tx, stream_rx) = mpsc::channel(8);
        let server = tokio::spawn(serve_phones(
            stream_rx,
            phone_router(host.clone(), phones, gate.clone(), WsOptions::default()),
        ));

        // 1. Untrusted Origin header on /ws upgrade is rejected with HTTP 403.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                },
            ))
            .await
            .unwrap();
        let bad_req = tungstenite::http::Request::builder()
            .uri(format!("ws://pen{PHONE_WS_PATH}"))
            .header("Host", "pen")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header("Origin", "https://evil.example")
            .body(())
            .unwrap();
        let err = tokio_tungstenite::client_async(bad_req, client_io)
            .await
            .expect_err("untrusted origin must be rejected on phone WS upgrade");
        match err {
            tungstenite::Error::Http(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
            other => panic!("expected HTTP 403 rejection, got {other:?}"),
        }

        // 2. Native mobile client (no Origin) upgrades, gets PhoneHello first, then ComputerUseState.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                },
            ))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .expect("native phone connects");

        async fn read_json(
            ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
        ) -> serde_json::Value {
            loop {
                let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                    .await
                    .expect("frame timeout")
                    .expect("stream open")
                    .expect("valid ws frame");
                if let WsMsg::Text(text) = msg {
                    return serde_json::from_str::<serde_json::Value>(&text).unwrap();
                }
            }
        }

        let first = read_json(&mut ws).await;
        assert_eq!(
            first["type"], "phone_hello",
            "first frame must be phone_hello"
        );

        let initial_cua = read_json(&mut ws).await;
        assert_eq!(
            initial_cua["type"], "computer_use_state",
            "phone socket must receive initial computer_use_state frame"
        );
        assert_eq!(initial_cua["emergencyStopped"], false);

        // 3. StopComputerUse is allowed from phone socket and streams updated state.
        ws.send(WsMsg::Text(
            json!({
                "type": "stop_computer_use",
                "reqId": "req-stop-1",
                "clientRequestId": "cid-stop-1",
                "reason": "mobile_emergency_stop"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        let mut saw_stop_ok = false;
        let mut saw_stopped_state = false;
        while !(saw_stop_ok && saw_stopped_state) {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-stop-1" {
                assert_eq!(frame["ok"], true, "{frame}");
                assert_eq!(frame["value"]["computerUseState"]["emergencyStopped"], true);
                saw_stop_ok = true;
            } else if frame["type"] == "computer_use_state" && frame["emergencyStopped"] == true {
                saw_stopped_state = true;
            }
        }

        // 4. ResumeComputerUse is strictly rejected on phone socket (desktop-only).
        ws.send(WsMsg::Text(
            json!({
                "type": "resume_computer_use",
                "reqId": "req-resume-1",
                "clientRequestId": "cid-resume-1"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resume_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-resume-1" {
                break frame;
            }
        };
        assert_eq!(resume_reply["ok"], false, "{resume_reply}");
        assert_eq!(resume_reply["error"]["code"], "permission_denied");
        assert_eq!(resume_reply["error"]["reason"], "not_authorized");
        assert!(
            host.inner.computer_use_state.borrow().emergency_stopped,
            "rejected phone resume must not un-stop computer use"
        );

        // 5. Secrets management commands are rejected on phone socket and never leak canary values.
        let canary = "canary-super-secret-value-9f8e7d6c";
        ws.send(WsMsg::Text(
            json!({
                "type": "create_secret",
                "reqId": "req-sec-1",
                "clientRequestId": "cid-sec-1",
                "name": "MOBILE_BLOCKED",
                "scope": "global",
                "value": canary
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let secret_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-sec-1" {
                break frame;
            }
        };
        assert_eq!(secret_reply["ok"], false, "{secret_reply}");
        assert_eq!(secret_reply["error"]["code"], "permission_denied");
        assert_eq!(secret_reply["error"]["reason"], "not_authorized");
        assert!(!secret_reply.to_string().contains(canary));

        gate.close_all();
        server.abort();
    }

    struct EchoSpeechBackend;

    #[async_trait]
    impl SpeechBackend for EchoSpeechBackend {
        async fn transcribe_chunk(
            &self,
            _session_id: &str,
            _config: &SpeechSessionConfig,
            _pcm16: &[u8],
            _accelerator: &ActiveAccelerator,
        ) -> Result<Option<String>, SpeechBackendError> {
            Ok(Some("partial".to_owned()))
        }

        async fn finish_session(
            &self,
            _session_id: &str,
            config: &SpeechSessionConfig,
            total_bytes: u64,
            _accelerator: &ActiveAccelerator,
        ) -> Result<String, SpeechBackendError> {
            Ok(format!("ok:{total_bytes}@{}", config.sample_rate_hz))
        }
    }

    fn make_test_wav(sample_rate_hz: u32, pcm_bytes: &[u8]) -> Vec<u8> {
        let data_len = pcm_bytes.len() as u32;
        let riff_size = 36 + data_len;
        let byte_rate = sample_rate_hz * 2;
        let mut out = Vec::with_capacity(44 + pcm_bytes.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate_hz.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(pcm_bytes);
        out
    }

    async fn send_raw_http(
        streams: &mpsc::Sender<(PeerIo, ServiceClient)>,
        client: &ServiceClient,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let (mut client_io, server_io) = tokio::io::duplex(1 << 16);
        streams
            .send((peer_io(Vec::new(), server_io), client.clone()))
            .await
            .unwrap();
        let mut req =
            format!("{method} {path} HTTP/1.1\r\nHost: pen.invalid\r\nConnection: close\r\n");
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !extra_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req.push_str("\r\n");
        let body_owned = body.to_vec();
        let write_task = tokio::spawn(async move {
            let _ = client_io.write_all(req.as_bytes()).await;
            let _ = client_io.write_all(&body_owned).await;
            let _ = client_io.flush().await;
            let mut resp = Vec::new();
            let _ = client_io.read_to_end(&mut resp).await;
            resp
        });
        let raw = tokio::time::timeout(Duration::from_secs(5), write_task)
            .await
            .expect("http response within 5s")
            .expect("http task joined");
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header separator");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u16 = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body_bytes = raw[split + 4..].to_vec();
        (status, head, body_bytes)
    }

    struct PhoneTestHarness {
        _dir: tempfile::TempDir,
        streams: mpsc::Sender<(PeerIo, ServiceClient)>,
        phones: Arc<Phones>,
        gate: PhoneGate,
        assets: Arc<AssetService>,
        uploads: Arc<AttachmentUploads>,
        thread_id: ThreadId,
        paired: ServiceClient,
        unlisted: ServiceClient,
        server_task: tokio::task::JoinHandle<()>,
    }

    impl Drop for PhoneTestHarness {
        fn drop(&mut self) {
            self.gate.close_all();
            self.server_task.abort();
        }
    }

    async fn start_phone_harness(speech_attached: bool) -> PhoneTestHarness {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let (store, _) = LaneAStore::open_unsynced(&data).unwrap();
        let store = Arc::new(store);
        let thread_id = ThreadId::from("th-phone-test");
        store
            .create(
                &thread_id,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "Phone test".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    side_chat_of: None,
                    forked_from: None,
                    launched_by: None,
                    engine_ref: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: EngineConfig {
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "gpt-5".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: data.display().to_string(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    workspace: None,
                },
            )
            .unwrap();
        let host = Arc::new(
            crate::core::Host::open(
                crate::core::HostOptions::new(
                    data.clone(),
                    1,
                    "secret-ui-token".into(),
                    data.display().to_string(),
                ),
                store.clone(),
                Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
                crate::stall::StallRecorder::open(&data).unwrap(),
            )
            .unwrap(),
        );
        let assets = host.inner.assets.clone();
        let uploads = host.inner.uploads.clone();
        let speech = if speech_attached {
            SpeechService::with_components(
                data.clone(),
                "secret-ui-token".into(),
                Arc::new(EchoSpeechBackend),
                AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
            )
        } else {
            SpeechService::new(data.clone(), "secret-ui-token".into())
        };
        let phones = Arc::new(Phones::in_memory());
        let paired = ServiceClient {
            id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".into(),
        };
        let unlisted = ServiceClient {
            id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            noise_pub: "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI".into(),
        };
        phones.add_phone_for_test(&paired.id, &paired.noise_pub);
        let gate = PhoneGate::new();
        let router = phone_router_with_services(
            host,
            phones.clone(),
            gate.clone(),
            WsOptions::default(),
            PhoneServices {
                assets: Some(assets.clone()),
                uploads: Some(uploads.clone()),
                speech: Some(speech),
            },
        );
        let (tx, rx) = mpsc::channel(32);
        let server_task = tokio::spawn(serve_phones(rx, router));
        PhoneTestHarness {
            _dir: dir,
            streams: tx,
            phones,
            gate,
            assets,
            uploads,
            thread_id,
            paired,
            unlisted,
            server_task,
        }
    }

    #[tokio::test]
    async fn phone_router_serves_assets_uploads_voice_and_speech_and_enforces_auth_and_gate() {
        let h = start_phone_harness(true).await;

        // 1. Assets: GET / HEAD valid token -> 200, traversal / unknown token -> 400 / 404.
        let png_bytes = b"\x89PNG\r\n\x1a\nphone-asset-body";
        h.assets
            .put_thread_blob(&h.thread_id, "img-1", "image/png", png_bytes)
            .unwrap();
        let minted = h
            .assets
            .mint(AssetSource::ThreadBlob {
                thread_id: h.thread_id.clone(),
                attachment_id: "img-1".into(),
            })
            .unwrap();
        let (status, _, body) =
            send_raw_http(&h.streams, &h.paired, "GET", &minted.relative_url, &[], &[]).await;
        assert_eq!(status, 200);
        assert_eq!(body, png_bytes);

        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "HEAD",
            &minted.relative_url,
            &[],
            &[],
        )
        .await;
        assert_eq!(status, 200);
        assert!(body.is_empty());

        let token = minted
            .relative_url
            .split('/')
            .nth(3)
            .expect("asset token in relative url");
        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "GET",
            &format!("/api/assets/{token}/%2e%2e%2fsecret.txt"),
            &[],
            &[],
        )
        .await;
        assert_eq!(
            status, 400,
            "encoded traversal in asset name must fail closed"
        );

        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "GET",
            "/api/assets/unknown-token/file.png",
            &[],
            &[],
        )
        .await;
        assert_eq!(status, 404);

        // 2. Attachment uploads: PUT and POST valid token -> 200 ChatAttachment JSON; invalid -> 404.
        let upload_payload = b"\x89PNG\r\n\x1a\nupload-put-bytes";
        let upload_req = AttachmentUploadRequest::Image {
            name: "shot.png".into(),
            mime_type: AttachmentImageMimeType::Png,
            size_bytes: upload_payload.len() as u64,
        };
        let upload_url_put = h
            .uploads
            .create(Some(&h.thread_id), "req-put-1", upload_req.clone())
            .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "PUT",
            &upload_url_put.relative_url,
            &[],
            upload_payload,
        )
        .await;
        assert_eq!(status, 200);
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["id"], upload_url_put.attachment_id);
        assert_eq!(parsed["mimeType"], "image/png");

        let upload_url_post = h
            .uploads
            .create(Some(&h.thread_id), "req-post-1", upload_req)
            .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            &upload_url_post.relative_url,
            &[],
            upload_payload,
        )
        .await;
        assert_eq!(status, 200);
        let parsed_post: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed_post["id"], upload_url_post.attachment_id);

        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "PUT",
            "/api/attachments/upload/invalid-token",
            &[],
            b"abc",
        )
        .await;
        assert_eq!(status, 404);

        // 3. Voice prewarm & transcribe (200 on valid WAV, 400 on bad base64/WAV/odd PCM16, 413 on oversize).
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_PREWARM_PATH,
            &[("Content-Type", "application/json")],
            b"{}",
        )
        .await;
        assert_eq!(status, 200);
        let prewarm_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(prewarm_json["ok"], true);

        let wav = make_test_wav(24_000, &[1, 0, 2, 0, 3, 0, 4, 0]);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&wav);
        let req_body = serde_json::to_vec(&json!({
            "audioBase64": b64,
            "mimeType": "audio/wav",
            "sampleRateHz": 24_000,
            "durationMs": 100,
            "locale": "en-US"
        }))
        .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &req_body,
        )
        .await;
        assert_eq!(status, 200);
        let transcribe_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(transcribe_json["text"], "ok:8@24000");

        // Bad base64 -> 400 JSON with message
        let bad_b64 = serde_json::to_vec(&json!({ "audioBase64": "%%%not-base64%%%" })).unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &bad_b64,
        )
        .await;
        assert_eq!(status, 400);
        let err_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(err_json["message"].as_str().is_some_and(|m| !m.is_empty()));

        // Odd-byte PCM16 WAV -> 400 JSON with message
        let odd_wav = make_test_wav(16_000, &[1, 2, 3]);
        let odd_req = serde_json::to_vec(&json!({
            "audioBase64": base64::engine::general_purpose::STANDARD.encode(&odd_wav),
        }))
        .unwrap();
        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &odd_req,
        )
        .await;
        assert_eq!(status, 400);

        // Oversized Content-Length -> 413 JSON with message
        let huge_len = (VOICE_TRANSCRIBE_MAX_BODY_BYTES + 1).to_string();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[
                ("Content-Type", "application/json"),
                ("Content-Length", &huge_len),
            ],
            b"{}",
        )
        .await;
        assert_eq!(status, 413);
        let too_large_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            too_large_json["message"]
                .as_str()
                .is_some_and(|m| !m.is_empty())
        );

        // 4. Speech WS relay: invalid session_id -> 400; valid -> WS upgrade without ui_token!
        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "GET",
            "/ws/speech/bad%20id!",
            &[
                ("Connection", "Upgrade"),
                ("Upgrade", "websocket"),
                ("Sec-WebSocket-Version", "13"),
                ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ],
            &[],
        )
        .await;
        assert_eq!(status, 400);

        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        h.streams
            .send((peer_io(Vec::new(), server_io), h.paired.clone()))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async("ws://pen.invalid/ws/speech/sess-phone-1", client_io)
                .await
                .expect("paired phone must upgrade /ws/speech without ui_token");
        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type": "start", "sampleRateHz": 16_000})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let ready_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ready within 5s")
            .expect("ws frame")
            .unwrap();
        let ready_evt: SpeechServerEvent =
            serde_json::from_str(ready_msg.to_text().unwrap()).unwrap();
        assert!(matches!(ready_evt, SpeechServerEvent::Ready { .. }));
        ws.send(tokio_tungstenite::tungstenite::Message::Binary(
            vec![1, 0, 2, 0].into(),
        ))
        .await
        .unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type": "finish"}).to_string().into(),
        ))
        .await
        .unwrap();
        let mut saw_final = false;
        while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(5), ws.next()).await
        {
            if let Ok(text) = msg.to_text()
                && let Ok(SpeechServerEvent::Final { text, .. }) = serde_json::from_str(text)
            {
                assert_eq!(text, "ok:4@16000");
                saw_final = true;
                break;
            }
        }
        assert!(saw_final, "expected Final event over phone /ws/speech");

        // 5. Unlisted phone -> 403 Forbidden on ALL routes (even with Authorization: Bearer secret-ui-token!)
        let auth_hdr = [("Authorization", "Bearer secret-ui-token")];
        for (method, path) in [
            ("GET", PHONE_WS_PATH),
            ("GET", minted.relative_url.as_str()),
            ("PUT", upload_url_put.relative_url.as_str()),
            ("POST", PHONE_VOICE_PREWARM_PATH),
            ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
            ("GET", "/ws/speech/sess-unlisted"),
        ] {
            let (status, _, _) =
                send_raw_http(&h.streams, &h.unlisted, method, path, &auth_hdr, &[]).await;
            assert_eq!(
                status, 403,
                "unlisted phone must get 403 on {method} {path}"
            );
        }

        // 6. Revoked phone -> 403 Forbidden on ALL routes.
        h.phones
            .remove(std::slice::from_ref(&h.paired.id))
            .await
            .unwrap();
        for (method, path) in [
            ("GET", PHONE_WS_PATH),
            ("GET", minted.relative_url.as_str()),
            ("PUT", upload_url_put.relative_url.as_str()),
            ("POST", PHONE_VOICE_PREWARM_PATH),
            ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
            ("GET", "/ws/speech/sess-revoked"),
        ] {
            let (status, _, _) = send_raw_http(&h.streams, &h.paired, method, path, &[], &[]).await;
            assert_eq!(status, 403, "revoked phone must get 403 on {method} {path}");
        }

        // 7. Closed PhoneGate -> 503 Service Unavailable on ALL routes.
        h.phones
            .add_phone_for_test(&h.paired.id, &h.paired.noise_pub);
        h.gate.close_all();
        for (method, path) in [
            ("GET", PHONE_WS_PATH),
            ("GET", minted.relative_url.as_str()),
            ("PUT", upload_url_put.relative_url.as_str()),
            ("POST", PHONE_VOICE_PREWARM_PATH),
            ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
            ("GET", "/ws/speech/sess-closed"),
        ] {
            let (status, _, _) = send_raw_http(&h.streams, &h.paired, method, path, &[], &[]).await;
            assert_eq!(
                status, 503,
                "closed gate must return 503 on {method} {path}"
            );
        }
    }

    #[tokio::test]
    async fn phone_voice_routes_return_503_json_when_backend_unattached() {
        let h = start_phone_harness(false).await;
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_PREWARM_PATH,
            &[("Content-Type", "application/json")],
            b"{}",
        )
        .await;
        assert_eq!(status, 503);
        let prewarm: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            prewarm["message"],
            "Speech transcription backend is not available."
        );

        let wav = make_test_wav(16_000, &[1, 0, 2, 0]);
        let req = serde_json::to_vec(&json!({
            "audioBase64": base64::engine::general_purpose::STANDARD.encode(&wav),
        }))
        .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &req,
        )
        .await;
        assert_eq!(status, 503);
        let transcribe: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            transcribe["message"],
            "Speech transcription backend is not available."
        );
    }

    #[tokio::test]
    async fn phone_mesh_hello_for_advertises_secret_requests_and_gates_speech_on_attached_backend()
    {
        let h_unattached = start_phone_harness(false).await;
        let unattached_speech =
            SpeechService::new(h_unattached._dir.path().to_path_buf(), "t".into());
        let hello_unattached = phone_mesh_hello_for(&PhoneServices {
            assets: Some(h_unattached.assets.clone()),
            uploads: Some(h_unattached.uploads.clone()),
            speech: Some(unattached_speech),
        });
        assert!(
            hello_unattached
                .capabilities
                .contains(&"secret_requests".to_owned()),
            "paired phones must advertise secret_requests"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"computer_use_stop".to_owned()),
            "paired phones must advertise computer_use_stop"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"host_memory".to_owned()),
            "paired phones must advertise host_memory"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"usage_ledger".to_owned()),
            "paired phones must advertise usage_ledger"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"http_tunnel".to_owned())
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"attachments".to_owned())
        );
        assert!(
            !hello_unattached.capabilities.contains(&"speech".to_owned()),
            "speech capability must not be advertised when backend is unattached"
        );

        let attached_speech = SpeechService::with_components(
            h_unattached._dir.path().to_path_buf(),
            "t".into(),
            Arc::new(crate::speech::LocalRelaySpeechBackend),
            AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
        );
        let hello_attached = phone_mesh_hello_for(&PhoneServices {
            assets: Some(h_unattached.assets.clone()),
            uploads: Some(h_unattached.uploads.clone()),
            speech: Some(attached_speech),
        });
        assert!(
            hello_attached
                .capabilities
                .contains(&"secret_requests".to_owned())
        );
        assert!(hello_attached.capabilities.contains(&"speech".to_owned()));
    }

    #[tokio::test]
    async fn dropping_oneshot_transcribe_future_cancels_backend_session() {
        struct SlowCancelBackend {
            started: Arc<tokio::sync::Notify>,
            cancelled: Arc<tokio::sync::Notify>,
        }

        #[async_trait::async_trait]
        impl SpeechBackend for SlowCancelBackend {
            async fn transcribe_chunk(
                &self,
                _session_id: &str,
                _config: &SpeechSessionConfig,
                _pcm16: &[u8],
                _accelerator: &ActiveAccelerator,
            ) -> Result<Option<String>, SpeechBackendError> {
                self.started.notify_one();
                std::future::pending::<()>().await;
                Ok(None)
            }

            async fn finish_session(
                &self,
                _session_id: &str,
                _config: &SpeechSessionConfig,
                _total_bytes: u64,
                _accelerator: &ActiveAccelerator,
            ) -> Result<String, SpeechBackendError> {
                Ok(String::new())
            }

            async fn cancel_session(&self, _session_id: &str) {
                self.cancelled.notify_one();
            }
        }

        let started = Arc::new(tokio::sync::Notify::new());
        let cancelled = Arc::new(tokio::sync::Notify::new());
        let backend = Arc::new(SlowCancelBackend {
            started: started.clone(),
            cancelled: cancelled.clone(),
        });
        let tmp = tempfile::tempdir().unwrap();
        let service = SpeechService::with_components(
            tmp.path().to_path_buf(),
            "tok".into(),
            backend,
            AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
        );
        let config = SpeechSessionConfig {
            sample_rate_hz: 16_000,
            locale: None,
        };
        let handle = tokio::spawn({
            let service = service.clone();
            async move {
                let _ = crate::speech::relay::transcribe_pcm16_oneshot(
                    &service,
                    "drop-sess-1",
                    &config,
                    &[1, 0, 2, 0],
                    None,
                )
                .await;
            }
        });
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("backend transcribe_chunk must start");
        handle.abort();
        let _ = handle.await;
        tokio::time::timeout(Duration::from_secs(5), cancelled.notified())
            .await
            .expect("dropping transcribe_pcm16_oneshot must invoke cancel_session");
    }
}
