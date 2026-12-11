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

#[path = "phone_denial.rs"]
mod denial;
pub(super) use denial::{deny_frame, deny_raw_frame};
#[path = "phone_live_view.rs"]
mod live_view;
#[path = "phone_policy.rs"]
mod policy;
#[path = "phone_voice.rs"]
mod voice;
use live_view::phone_hello_for_live_view;
pub use live_view::*;
pub use policy::*;
use voice::*;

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

/// The scope every phone speech route needs (`/ws/speech/{session_id}`, `/api/voice/prewarm`,
/// `/api/voice/transcribe`): GOAT 1 voice input requires `orchestration:operate`
/// (`apps/server/src/voiceTranscription.ts:446`).
pub const PHONE_SPEECH_SCOPE: &str = "orchestration:operate";

/// The scopes a phone needs to set a project's scripts (create with scripts, or update them).
const PROJECT_SCRIPT_EDIT_SCOPES: &[&str] = &["orchestration:operate", "settings:write"];

/// The phone wire protocol range this host speaks (`phone_hello.hello.protocolVersion`,
/// `minProtocolVersion`), matching `ws/peer.rs` (`MESH_PROTOCOL` / `MESH_MIN_PROTOCOL`).
pub const PHONE_PROTOCOL: u32 = crate::ws::peer::MESH_PROTOCOL;
pub const PHONE_MIN_PROTOCOL: u32 = crate::ws::peer::MESH_MIN_PROTOCOL;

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

/// Whether a Pen `ServiceFrom::Client` delivery is admitted: either cryptographically verified by
/// local Pen against this mesh's bound account (`account_verified == true`) or listed in [Phones].
fn client_admitted(phones: &Phones, client: &ServiceClient) -> bool {
    client.account_verified || phones.lists(&client.id, &client.noise_pub)
}

/// Authoritative `HostFrame::PhoneHello.phone_id` (`^[a-z2-7]{26}$`): paired phones already hold a
/// 26-char lowercase base32 id; same-account verified browser clients (`web-acct:<16 hex>`) derive
/// a deterministic 26-char lowercase RFC 4648 base32 id from their 32-byte Noise static key so
/// `PhoneHello` always conforms to the strict `goat2-contracts` wire schema.
fn phone_hello_id(client: &ServiceClient) -> String {
    if !client.account_verified {
        return client.id.clone();
    }
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut seed = [0u8; 16];
    if let Some(key) = goat2_mesh::pen::decode_key32(&client.noise_pub) {
        seed.copy_from_slice(&key[..16]);
    } else {
        for (idx, b) in client.id.bytes().enumerate() {
            seed[idx % 16] ^= b;
        }
    }
    // 16 bytes = 128 bits -> 26 base32 chars (26 * 5 = 130 bits, 2 zero pad bits).
    let mut out = String::with_capacity(26);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for byte in seed {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

/// Authoritative trust level and workspace scopes for an admitted client.
/// Same-account verified browser clients receive owner workspace scopes (still gated by
/// [phone_frame_allowed_for_scopes], keeping desktop-only control-plane ops blocked).
fn client_session_grant(
    phones: &Phones,
    client: &ServiceClient,
) -> Option<(goat2_contracts::PhoneTrustLevel, Vec<String>)> {
    if client.account_verified {
        return Some((
            goat2_contracts::PhoneTrustLevel::Owner,
            crate::phones::default_owner_scopes(),
        ));
    }
    phones.session_grant(&client.id, &client.noise_pub)
}

/// Verifies a Pen `ServiceFrom::Client` delivery against this host's current phone list (or
/// Pen's same-account cryptographic verification). Returns `None` (dropping and closing the stream)
/// if the client is neither account-verified nor listed.
pub fn accept_phone_delivery(
    phones: &Phones,
    client: ServiceClient,
    rest: Vec<u8>,
    stream: LiveStream,
) -> Option<(PeerIo, ServiceClient)> {
    if !client_admitted(phones, &client) {
        tracing::info!(
            phone = %client.id,
            "phone stream refused: not a listed phone"
        );
        return None;
    }
    tracing::info!(
        phone = %client.id,
        account_verified = client.account_verified,
        "phone stream accepted"
    );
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
            account_verified: false,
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
    /// Read once when the router is built; the hello and the per-frame gate use this same value.
    mobile_live_view: MobileLiveView,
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
        ..PhoneServices::default()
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
    phone_router_with_services_and_mode(
        host,
        phones,
        gate,
        options,
        services,
        mobile_live_view_mode(),
    )
}

/// Same as [phone_router_with_services] with an explicit full/off live-view override (tests;
/// `true` is [MobileLiveView::Full]).
pub fn phone_router_with_services_and_live_view(
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
    services: PhoneServices,
    mobile_live_view: bool,
) -> Router {
    phone_router_with_services_and_mode(
        host,
        phones,
        gate,
        options,
        services,
        MobileLiveView::from_full(mobile_live_view),
    )
}

/// Same as [phone_router_with_services] with an explicit [MobileLiveView] mode.
pub fn phone_router_with_services_and_mode(
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
    services: PhoneServices,
    mobile_live_view: MobileLiveView,
) -> Router {
    let auth = PhoneAuth {
        phones: phones.clone(),
        gate: gate.clone(),
    };
    let assets_router = services.assets.clone().map(crate::assets::router);
    let uploads_router = services.uploads.clone().map(crate::assets::upload_router);
    let artifacts_router = services.artifacts.clone();
    let account_routes = services
        .account_router
        .clone()
        .or_else(|| {
            services
                .account_data_dir
                .clone()
                .map(|dir| crate::account_http::phone_account_router(dir, Some(host.clone())))
        })
        .map(|routes| {
            routes.route_layer(axum::middleware::from_fn_with_state(
                auth.clone(),
                require_owner_phone_account_access,
            ))
        });
    let media_gen_routes = match (services.assets.clone(), services.account_data_dir.clone()) {
        (Some(assets), Some(data_dir)) => Some(
            crate::media_gen_http::phone_router(host.clone(), assets, data_dir.clone())
                .merge(crate::bot_avatar_http::phone_router(host.clone(), data_dir))
                .route_layer(axum::middleware::from_fn_with_state(
                    auth.clone(),
                    require_phone_speech_scope,
                )),
        ),
        _ => None,
    };
    let app = PhoneApp {
        host,
        phones,
        gate,
        options,
        inbox_wires: Arc::default(),
        services,
        mobile_live_view,
    };
    let transcribe_route = Router::new()
        .route(
            PHONE_VOICE_TRANSCRIBE_PATH,
            axum::routing::post(phone_voice_transcribe),
        )
        .layer(DefaultBodyLimit::max(VOICE_TRANSCRIBE_MAX_BODY_BYTES))
        .with_state(app.clone());
    // Speech runs on the pairing's live scopes, checked before any handler reads the body or
    // registers a session.
    let speech_routes = Router::new()
        .route(SPEECH_WS_PATH, axum::routing::get(phone_speech_upgrade))
        .route(
            PHONE_VOICE_PREWARM_PATH,
            axum::routing::post(phone_voice_prewarm),
        )
        .with_state(app.clone())
        .merge(transcribe_route)
        .route_layer(axum::middleware::from_fn_with_state(
            auth.clone(),
            require_phone_speech_scope,
        ));
    let mut router = Router::new()
        .route(PHONE_WS_PATH, axum::routing::get(upgrade))
        .with_state(app)
        .merge(speech_routes);
    if let Some(media_gen) = media_gen_routes {
        router = router.merge(media_gen);
    }
    if let Some(assets) = assets_router {
        router = router.merge(assets);
    }
    if let Some(uploads) = uploads_router {
        router = router.merge(uploads);
    }
    if let Some(artifacts) = artifacts_router {
        router = router.merge(artifacts);
    }
    if let Some(account) = account_routes {
        router = router.merge(account);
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
    if !client_admitted(&auth.phones, client) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// Runs after [require_paired_phone] on the speech routes: the client's effective scopes (the
/// pairing's live grant, or owner scopes for a same-account client) must hold [PHONE_SPEECH_SCOPE].
async fn require_phone_speech_scope(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let allowed = req
        .extensions()
        .get::<ConnectInfo<PhoneAddr>>()
        .and_then(|ConnectInfo(PhoneAddr(client))| client_session_grant(&auth.phones, client))
        .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == PHONE_SPEECH_SCOPE));
    if !allowed {
        return voice_json_error(
            StatusCode::FORBIDDEN,
            format!("Voice input requires {PHONE_SPEECH_SCOPE}."),
        );
    }
    next.run(req).await
}

/// The listed owner phone [require_owner_phone_account_access] admitted: its Noise key and when it
/// was paired here (the account room key route asks Pen with both).
#[derive(Debug, Clone)]
pub(crate) struct VerifiedOwnerPhone {
    pub(crate) noise_pub: String,
    pub(crate) paired_at: String,
}

/// Runs after [require_paired_phone] on the owner-paired mobile account management routes
/// (`/api/account/{status,logout,unbind,delete,room-key}`).
///
/// Uses [Phones::session_grant] directly (NEVER [client_session_grant]): an unlisted
/// `account_verified` browser session is rejected with 403, and a listed pairing must have
/// `PhoneTrustLevel::Owner` plus both `settings:write` and `orchestration:operate`.
async fn require_owner_phone_account_access(
    State(auth): State<PhoneAuth>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let verified = req.extensions().get::<ConnectInfo<PhoneAddr>>().and_then(
        |ConnectInfo(PhoneAddr(client))| {
            let (trust_level, scopes) = auth.phones.session_grant(&client.id, &client.noise_pub)?;
            let owner = trust_level == goat2_contracts::PhoneTrustLevel::Owner
                && scopes.iter().any(|s| s == "settings:write")
                && scopes.iter().any(|s| s == "orchestration:operate");
            owner.then(|| VerifiedOwnerPhone {
                noise_pub: client.noise_pub.clone(),
                paired_at: auth
                    .phones
                    .paired_at(&client.id, &client.noise_pub)
                    .unwrap_or_default(),
            })
        },
    );
    let Some(verified) = verified else {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "owner_phone_pairing_required",
                "message": "Account management requires a listed owner phone pairing with settings:write and orchestration:operate scopes."
            }),
        );
    };
    req.extensions_mut().insert(verified);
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

/// The scope a pairing needs for host-wide phone alerts (they name threads, bots and requests).
pub(super) const PHONE_ALERTS_SCOPE: &str = "orchestration:read";

/// Live state held by [super::connection] for an authenticated phone stream.
pub(super) struct PhoneSession {
    client: Arc<ServiceClient>,
    phones: Arc<Phones>,
    membership: watch::Receiver<u64>,
    gate: watch::Receiver<bool>,
    mobile_live_view: MobileLiveView,
    _guard: Option<PhoneConnectionGuard>,
}

/// The client is still admitted (account-verified or listed in [Phones]) and its Pen service session is still up.
fn still_active(gate: &watch::Receiver<bool>, phones: &Phones, client: &ServiceClient) -> bool {
    !*gate.borrow() && client_admitted(phones, client)
}

impl PhoneSession {
    /// Whether this pairing may get a host-wide phone alert (thread, bot and request ids) now, checked by the alert
    /// forwarder for every alert: the session is still admitted and its pairing's current grant holds
    /// [PHONE_ALERTS_SCOPE].
    pub(super) fn alert_reader(&self) -> super::notification_dismiss::AlertReader {
        let (gate, phones, client) = (self.gate.clone(), self.phones.clone(), self.client.clone());
        std::sync::Arc::new(move || {
            still_active(&gate, &phones, &client)
                && client_session_grant(&phones, &client)
                    .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == PHONE_ALERTS_SCOPE))
        })
    }

    /// Live membership, gate, and host-authoritative scope check.
    pub(super) fn frame_allowed(&self, frame: &ClientFrame) -> bool {
        if *self.gate.borrow() {
            return false;
        }
        let Some((_trust_level, scopes)) = client_session_grant(&self.phones, &self.client) else {
            return false;
        };
        if !self
            .mobile_live_view
            .admits_for_client(frame, self.client.account_verified)
        {
            return false;
        }
        phone_frame_allowed_for_scopes(frame, &scopes)
    }

    /// A live check that this session is still admitted and still holds `scope`, for a push task
    /// that outlives one frame (the appearance push checks it before every frame it sends).
    pub(super) fn scope_check(
        &self,
        scope: &'static str,
    ) -> impl Fn() -> bool + Send + Sync + 'static {
        let gate = self.gate.clone();
        let phones = self.phones.clone();
        let client = self.client.clone();
        move || {
            still_active(&gate, &phones, &client)
                && client_session_grant(&phones, &client)
                    .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == scope))
        }
    }

    /// Synchronous membership and gate check so a frame racing with revocation or Pen session end
    /// can never execute (even if the socket arm wins a `tokio::select!` poll).
    pub(super) fn is_still_active(&self) -> bool {
        still_active(&self.gate, &self.phones, &self.client)
    }

    /// The same check as [Self::is_still_active], readable by the command this phone sent while it runs (GOAT 1
    /// #3148): a message to another machine reads it again right before it leaves this host.
    pub(super) fn authority(&self) -> goat2_host_mesh::caller_authority::CallerAuthority {
        let gate = self.gate.clone();
        let phones = self.phones.clone();
        let client = self.client.clone();
        goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
            still_active(&gate, &phones, &client)
        })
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
                    if res.is_err() || !client_admitted(&self.phones, &self.client) {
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
    if !client_admitted(&app.phones, &client) {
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
        .on_upgrade(move |socket| {
            Box::pin(phone_connection(socket, app, client, environment_id, label))
        })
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
    let guard = if client.account_verified {
        None
    } else {
        let Some(guard) = app.phones.connect(&client.id, &client.noise_pub) else {
            let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
            return;
        };
        Some(guard)
    };
    let Some((trust_level, scopes)) = client_session_grant(&app.phones, &client) else {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let mut session = PhoneSession {
        client: client.clone(),
        phones: app.phones.clone(),
        membership,
        gate,
        mobile_live_view: app.mobile_live_view,
        _guard: guard,
    };
    let hello = HostFrame::PhoneHello {
        push: app
            .services
            .push_target
            .as_ref()
            .and_then(|target| target()),
        hello: {
            let mut hello = phone_hello_for_live_view(
                &app.services,
                app.options.push,
                app.host.serves_slack_channel(),
                app.mobile_live_view,
            );
            // This host enforces its remote live access on the phone's live views (live_access.rs).
            if app.host.live_access().is_some() {
                hello
                    .capabilities
                    .push(goat2_contracts::LIVE_ACCESS_CAPABILITY.to_owned());
            }
            // This host decides phone alerts and sends them on this socket (phone_alert frames).
            if app.options.phone_alerts.is_some() {
                hello
                    .capabilities
                    .push(goat2_contracts::PHONE_ALERTS_CAPABILITY.to_owned());
            }
            if client.account_verified
                && app.mobile_live_view == MobileLiveView::BrowserView
                && !hello.capabilities.iter().any(|c| c == "live_view_control")
            {
                hello.capabilities.push("live_view_control".to_owned());
            }
            hello
        },
        environment_id,
        label,
        phone_id: phone_hello_id(&client),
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
    Box::pin(connection(
        socket,
        phone_app(app.host, app.options, app.inbox_wires),
        Some(session),
    ))
    .await;
}

#[cfg(test)]
#[path = "phone_scope_tests.rs"]
mod scope_tests;

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "phone_alerts_tests.rs"]
mod phone_alerts_tests;

#[cfg(test)]
#[path = "phone_mobile_live_view_mode_tests.rs"]
mod mobile_live_view_mode_tests;
