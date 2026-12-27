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
    AgentSurfaceErrorCode, ClientFrame, CommandError, HostFrame, MeshHello, PhoneTrustLevel,
    TEMPORARY_WEB_SESSION_SCOPES, limits,
};
use goat2_host_mesh::temp_web_sessions::{
    TempWebAdmission, TemporaryWebSessionGuard, TemporaryWebSessions,
};
use goat2_mesh::pen::{LiveStream, ServiceClient, ServiceTempWeb};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::assets::AssetService;
use crate::assets::uploads::AttachmentUploads;
use crate::phones::{PhoneConnectionGuard, Phones};
use crate::speech::{SPEECH_WS_PATH, SpeechService, SpeechSessionConfig};
use crate::ws::peer::{PeerIo, peer_io};
use crate::ws::{FleetCache, InboxWires, Tx, WsOptions, connection, error, phone_app, send};

#[path = "phone_android_bridge.rs"]
mod android_bridge;
#[path = "phone_denial.rs"]
mod denial;
pub(super) use denial::{deny_frame, deny_raw_frame};
#[path = "phone_device_preview.rs"]
mod device_preview;
#[path = "phone_host_port.rs"]
mod host_port;
pub use host_port::live_host_bound_port;
#[path = "phone_live_view.rs"]
mod live_view;
#[path = "phone_live_voice.rs"]
mod live_voice;
#[path = "phone_policy.rs"]
pub(in crate::ws) mod policy;
#[path = "phone_roster.rs"]
pub(crate) mod roster;
pub use roster::{ModelChange as HubBotModelChange, relay_hub_bot_model};
#[path = "phone_sockets.rs"]
mod sockets;
#[path = "phone_voice.rs"]
mod voice;
use live_view::phone_hello_for_live_view;
pub use live_view::*;
use live_voice::*;
pub use policy::*;
pub(super) use sockets::{challenged, send_ping};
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

/// The scope read-only phone HTTP routes need (bot avatars, Media Studio capabilities/library/file).
pub const PHONE_READ_SCOPE: &str = "orchestration:read";

/// The scope mutating phone HTTP routes need (bot avatar uploads, Media Studio generation/writes).
pub const PHONE_OPERATE_SCOPE: &str = "orchestration:operate";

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

/// Mutually exclusive client identity admitted on the dedicated phone router:
/// either a listed owner phone / same-account OAuth browser (`v: 1`) OR an ephemeral QR-approved
/// temporary web session (`v: 2` `"tempWeb"`). Mutually exclusive by type so temporary web can
/// never downgrade or fall back to `Owner`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneDeliveryClient {
    Client(ServiceClient),
    TemporaryWeb(ServiceTempWeb),
}

impl From<ServiceClient> for PhoneDeliveryClient {
    fn from(c: ServiceClient) -> Self {
        Self::Client(c)
    }
}

impl From<ServiceTempWeb> for PhoneDeliveryClient {
    fn from(t: ServiceTempWeb) -> Self {
        Self::TemporaryWeb(t)
    }
}

impl PhoneDeliveryClient {
    fn log_id(&self) -> &str {
        match self {
            Self::Client(c) => &c.id,
            Self::TemporaryWeb(t) => &t.session_id,
        }
    }

    fn is_temporary_web(&self) -> bool {
        matches!(self, Self::TemporaryWeb(_))
    }
}

/// Whether a Pen `ServiceFrom::Client` delivery is admitted: either cryptographically verified by
/// local Pen against this mesh's bound account (`account_verified == true`) or listed in [Phones].
fn client_admitted(phones: &Phones, client: &ServiceClient) -> bool {
    client.account_verified || phones.lists(&client.id, &client.noise_pub)
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn delivery_admitted(
    phones: &Phones,
    temp_web: &TemporaryWebSessions,
    client: &PhoneDeliveryClient,
    allow_initial_temp_web: bool,
) -> bool {
    match client {
        PhoneDeliveryClient::Client(c) => client_admitted(phones, c),
        PhoneDeliveryClient::TemporaryWeb(t) => {
            if temp_web.is_revoked(&t.session_id) {
                return false;
            }
            let now_ms = now_unix_ms();
            if now_ms >= i64::try_from(t.expires_at_ms).unwrap_or(i64::MAX) {
                return false;
            }
            if allow_initial_temp_web {
                true
            } else {
                temp_web.is_active(&t.session_id, &t.noise_pub)
            }
        }
    }
}

/// Authoritative `HostFrame::PhoneHello.phone_id` (`^[a-z2-7]{26}$`): paired phones already hold a
/// 26-char lowercase base32 id; same-account verified browser clients (`web-acct:<16 hex>`) and
/// temporary web sessions derive a deterministic 26-char lowercase RFC 4648 base32 id from their
/// 32-byte Noise static key so `PhoneHello` always conforms to the strict `goat2-contracts` schema.
fn synthetic_base32_id(id: &str, noise_pub: &str) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut seed = [0u8; 16];
    if let Some(key) = goat2_mesh::pen::decode_key32(noise_pub) {
        seed.copy_from_slice(&key[..16]);
    } else {
        for (idx, b) in id.bytes().enumerate() {
            seed[idx % 16] ^= b;
        }
    }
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

fn phone_hello_id_for_delivery(client: &PhoneDeliveryClient) -> String {
    match client {
        PhoneDeliveryClient::Client(c) if !c.account_verified => c.id.clone(),
        PhoneDeliveryClient::Client(c) => synthetic_base32_id(&c.id, &c.noise_pub),
        PhoneDeliveryClient::TemporaryWeb(t) => synthetic_base32_id(&t.session_id, &t.noise_pub),
    }
}

/// Authoritative trust level and workspace scopes for an admitted client.
/// - Listed phones receive their `phones.json` grant.
/// - Same-account OAuth browsers receive owner workspace scopes (desktop-only control-plane ops
///   stay blocked).
/// - Temporary web sessions ALWAYS receive strictly read-only `PhoneTrustLevel::TemporaryWeb` +
///   `TEMPORARY_WEB_SESSION_SCOPES` (zero agent execution, zero writes).
fn delivery_session_grant(
    phones: &Phones,
    client: &PhoneDeliveryClient,
) -> Option<(PhoneTrustLevel, Vec<String>)> {
    match client {
        PhoneDeliveryClient::Client(c) => {
            if c.account_verified {
                return Some((
                    PhoneTrustLevel::Owner,
                    crate::phones::default_owner_scopes(),
                ));
            }
            phones.session_grant(&c.id, &c.noise_pub)
        }
        PhoneDeliveryClient::TemporaryWeb(_) => Some((
            PhoneTrustLevel::TemporaryWeb,
            TEMPORARY_WEB_SESSION_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        )),
    }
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

/// Verifies a Pen `ServiceFrom::TemporaryWeb` (`v: 2` `"tempWeb"`) delivery against durable
/// revocations and expiry before handing it to the phone router.
pub fn accept_temp_web_delivery(
    temp_web: &TemporaryWebSessions,
    client: ServiceTempWeb,
    rest: Vec<u8>,
    stream: LiveStream,
) -> Option<(PeerIo, PhoneDeliveryClient)> {
    let now_ms = now_unix_ms();
    if temp_web.is_revoked(&client.session_id)
        || now_ms >= i64::try_from(client.expires_at_ms).unwrap_or(i64::MAX)
    {
        tracing::info!(
            session = %client.session_id,
            "temporary web stream refused: revoked or expired"
        );
        return None;
    }
    tracing::info!(
        session = %client.session_id,
        origin = %client.origin,
        "temporary web stream accepted"
    );
    Some((
        peer_io(rest, stream),
        PhoneDeliveryClient::TemporaryWeb(client),
    ))
}

#[derive(Debug, Clone)]
pub(super) struct PhoneAddr(pub(super) Arc<PhoneDeliveryClient>);

struct PhoneListener {
    rx: mpsc::Receiver<(PeerIo, PhoneDeliveryClient)>,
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
        Ok(PhoneAddr(Arc::new(PhoneDeliveryClient::Client(
            ServiceClient {
                id: String::new(),
                noise_pub: String::new(),
                account_verified: false,
            },
        ))))
    }
}

#[derive(Clone)]
pub(super) struct PhoneAuth {
    pub(super) phones: Arc<Phones>,
    pub(super) temp_web: Arc<TemporaryWebSessions>,
    pub(super) gate: PhoneGate,
}

#[derive(Clone)]
struct PhoneApp {
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    temp_web: Arc<TemporaryWebSessions>,
    gate: PhoneGate,
    options: WsOptions,
    inbox_wires: Arc<InboxWires>,
    fleet_cache: Arc<FleetCache>,
    cold_unread_warmed: Arc<std::sync::atomic::AtomicBool>,
    sockets: Arc<sockets::PhoneSockets>,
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
    let temp_web = services.temp_web_sessions.clone().unwrap_or_else(|| {
        services
            .account_data_dir
            .as_deref()
            .map(crate::account_http::shared_temp_web_sessions_for_data_dir)
            .unwrap_or_else(TemporaryWebSessions::in_memory)
    });
    let auth = PhoneAuth {
        phones: phones.clone(),
        temp_web: temp_web.clone(),
        gate: gate.clone(),
    };
    let assets_router = services.assets.clone().map(crate::assets::router);
    // Uploads are write operations: strictly forbidden on read-only TemporaryWeb sessions.
    let uploads_router = services.uploads.clone().map(|u| {
        crate::assets::upload_router(u).route_layer(axum::middleware::from_fn(forbid_temporary_web))
    });
    // Artifacts are read-only (GET/HEAD only) for TemporaryWeb sessions.
    let artifacts_router = services.artifacts.clone().map(|r| {
        r.route_layer(axum::middleware::from_fn_with_state(
            auth.clone(),
            require_operate_for_artifact_ai,
        ))
        .route_layer(axum::middleware::from_fn(temporary_web_read_only_http))
    });
    let host_data_dir = services
        .account_data_dir
        .clone()
        .or_else(|| host.files_internal_dir());
    let host_bound_port = services.host_bound_port.or_else(|| {
        host_data_dir
            .as_deref()
            .and_then(|dir| live_host_bound_port(dir, &host.ui_token()))
    });
    let connectors_phone_routes = host_data_dir.clone().map(|dir| {
        crate::connectors_http::phone_router_with_bound_port(host.clone(), dir, host_bound_port)
            .merge(crate::google_disconnect_http::phone_router(host.clone()))
            .route_layer(axum::middleware::from_fn_with_state(
                auth.clone(),
                require_owner_phone_account_access,
            ))
    });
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
    let media_gen_read_routes = match (services.assets.clone(), services.account_data_dir.clone()) {
        (Some(assets), Some(data_dir)) => Some(
            crate::media_gen_http::phone_read_router(host.clone(), assets, data_dir.clone())
                .merge(crate::theme_studio_http::phone_read_router(host.clone()))
                .merge(crate::bot_avatar_http::phone_read_router(
                    host.clone(),
                    data_dir,
                ))
                .route_layer(axum::middleware::from_fn_with_state(
                    auth.clone(),
                    require_phone_read_scope,
                )),
        ),
        _ => None,
    };
    let media_gen_write_routes = match (services.assets.clone(), services.account_data_dir.clone())
    {
        (Some(assets), Some(data_dir)) => Some(
            crate::media_gen_http::phone_write_router(host.clone(), assets, data_dir.clone())
                .merge(crate::bot_avatar_http::phone_write_router(
                    host.clone(),
                    data_dir,
                ))
                .route_layer(axum::middleware::from_fn_with_state(
                    auth.clone(),
                    require_phone_operate_scope,
                )),
        ),
        _ => None,
    };
    let device_preview_routes =
        device_preview::router(host.clone(), auth.clone(), host_data_dir, host_bound_port);
    let android_bridge_routes = android_bridge::router(auth.clone(), services.devices.clone());
    let app = PhoneApp {
        host,
        phones,
        temp_web,
        gate,
        sockets: sockets::PhoneSockets::new(options.phone_answer_wait),
        options,
        inbox_wires: Arc::default(),
        fleet_cache: Arc::default(),
        cold_unread_warmed: Arc::default(),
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
        .route(
            crate::speech::realtime::LIVE_VOICE_CAPABILITIES_PATH,
            axum::routing::get(phone_live_capabilities),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_SESSIONS_PATH,
            axum::routing::post(phone_live_start_session),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_BARGE_IN_PATH,
            axum::routing::post(phone_live_barge_in),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_STOP_PATH,
            axum::routing::post(phone_live_stop_session),
        )
        .route(
            crate::speech::realtime::LIVE_VOICE_WS_PATH,
            axum::routing::get(phone_live_ws_upgrade),
        )
        .route(
            crate::speech::realtime::v2::CAPABILITIES_PATH,
            axum::routing::get(phone_live_v2_capabilities),
        )
        .route(
            crate::speech::realtime::v2::SESSIONS_PATH,
            axum::routing::post(phone_live_v2_start),
        )
        .route(
            crate::speech::realtime::v2::WS_PATH,
            axum::routing::get(phone_live_v2_upgrade),
        )
        .route(
            crate::speech::realtime::byok_http::LIVE_VOICE_SETTINGS_PATH,
            axum::routing::put(phone_live_put_settings),
        )
        .route(
            crate::speech::realtime::byok_http::LIVE_VOICE_PROVIDER_KEY_PATH,
            axum::routing::put(phone_live_put_provider_key).delete(phone_live_delete_provider_key),
        )
        .route(
            crate::speech::realtime::byok_http::LIVE_VOICE_TTS_PATH,
            axum::routing::post(phone_live_tts),
        )
        .merge(
            Router::new()
                .route(
                    crate::speech::realtime::byok_http::LIVE_VOICE_PROVIDERS_PATH,
                    axum::routing::get(phone_live_providers),
                )
                .route(
                    crate::speech::realtime::byok_http::LIVE_VOICE_PROVIDER_VOICES_PATH,
                    axum::routing::get(phone_live_provider_voices),
                )
                .layer(axum::middleware::map_response(
                    |mut response: Response| async move {
                        crate::account_http::attach_no_store_headers(&mut response);
                        response
                    },
                )),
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
        .merge(speech_routes)
        .merge(device_preview_routes)
        .merge(android_bridge_routes);
    if let Some(media_gen_read) = media_gen_read_routes {
        router = router.merge(media_gen_read);
    }
    if let Some(media_gen_write) = media_gen_write_routes {
        router = router.merge(media_gen_write);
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
    if let Some(connectors_phone) = connectors_phone_routes {
        router = router.merge(connectors_phone);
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
    let is_ws_upgrade = req.uri().path() == PHONE_WS_PATH;
    if !delivery_admitted(&auth.phones, &auth.temp_web, client, is_ws_upgrade) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// Denies any write/upload HTTP endpoint on `phone_router` for `PhoneDeliveryClient::TemporaryWeb`.
async fn forbid_temporary_web(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if req
        .extensions()
        .get::<ConnectInfo<PhoneAddr>>()
        .is_some_and(|ConnectInfo(PhoneAddr(client))| client.is_temporary_web())
    {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "temporary_web_forbidden",
                "message": "Temporary web sessions are read-only and cannot upload or mutate host data."
            }),
        );
    }
    next.run(req).await
}

/// Restricts HTTP methods on read-capable sub-routers (`/api/artifacts/*`) to GET/HEAD for
/// `PhoneDeliveryClient::TemporaryWeb`.
async fn temporary_web_read_only_http(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if req
        .extensions()
        .get::<ConnectInfo<PhoneAddr>>()
        .is_some_and(|ConnectInfo(PhoneAddr(client))| client.is_temporary_web())
        && !matches!(
            *req.method(),
            axum::http::Method::GET | axum::http::Method::HEAD
        )
    {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "temporary_web_read_only",
                "message": "Temporary web sessions are restricted to read-only GET/HEAD requests."
            }),
        );
    }
    next.run(req).await
}

/// `window.goat.ai` spends the owner's model budget, and its consent and pause are the owner's too:
/// a device that may only read gets no more than the state.
async fn require_operate_for_artifact_ai(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use goat2_host_assets::artifact_render::ai::AI_READ_OPS;
    let acts = req
        .uri()
        .path()
        .strip_prefix(goat2_contracts::ARTIFACT_AI_ROUTE)
        .is_some_and(|op| !AI_READ_OPS.contains(&op.trim_start_matches('/')));
    let refused = acts
        && !req
            .extensions()
            .get::<ConnectInfo<PhoneAddr>>()
            .is_some_and(|ConnectInfo(PhoneAddr(client))| {
                has_phone_scope(&auth.phones, client, "orchestration:operate")
            });
    if refused {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({ "code": "forbidden" }),
        );
    }
    next.run(req).await
}

fn has_phone_scope(phones: &Phones, client: &PhoneDeliveryClient, scope: &str) -> bool {
    delivery_session_grant(phones, client)
        .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == scope))
}

fn has_phone_speech_scope(phones: &Phones, client: &PhoneDeliveryClient) -> bool {
    has_phone_scope(phones, client, PHONE_SPEECH_SCOPE)
}

/// Runs after [require_paired_phone] on read-only media-gen and bot-avatar HTTP routes:
/// the client's effective scopes must hold [PHONE_READ_SCOPE], and ephemeral `TemporaryWeb`
/// sessions may never pivot via `?machine=` peer proxying.
async fn require_phone_read_scope(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(ConnectInfo(PhoneAddr(client))) = req.extensions().get::<ConnectInfo<PhoneAddr>>()
    else {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": {
                    "code": "forbidden",
                    "message": format!("This endpoint requires {PHONE_READ_SCOPE}.")
                }
            }),
        );
    };
    if !has_phone_scope(&auth.phones, client, PHONE_READ_SCOPE) {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": {
                    "code": "forbidden",
                    "message": format!("This endpoint requires {PHONE_READ_SCOPE}.")
                }
            }),
        );
    }
    if client.is_temporary_web()
        && req
            .uri()
            .query()
            .is_some_and(|q| url::form_urlencoded::parse(q.as_bytes()).any(|(k, _)| k == "machine"))
    {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": {
                    "code": "temporary_web_forbidden",
                    "message": "Temporary web sessions cannot proxy requests to peer machines."
                }
            }),
        );
    }
    next.run(req).await
}

/// Runs after [require_paired_phone] on mutating media-gen and bot-avatar HTTP routes:
/// the client's effective scopes must hold [PHONE_OPERATE_SCOPE] (and never `TemporaryWeb`).
async fn require_phone_operate_scope(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let allowed = req
        .extensions()
        .get::<ConnectInfo<PhoneAddr>>()
        .is_some_and(|ConnectInfo(PhoneAddr(client))| {
            !client.is_temporary_web() && has_phone_scope(&auth.phones, client, PHONE_OPERATE_SCOPE)
        });
    if !allowed {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": {
                    "code": "forbidden",
                    "message": format!("This endpoint requires {PHONE_OPERATE_SCOPE}.")
                }
            }),
        );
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
        .is_some_and(|ConnectInfo(PhoneAddr(client))| has_phone_speech_scope(&auth.phones, client));
    if !allowed {
        return voice_json_error(
            StatusCode::FORBIDDEN,
            format!("Voice input requires {PHONE_SPEECH_SCOPE}."),
        );
    }
    next.run(req).await
}

/// The listed owner phone [require_owner_phone_account_access] admitted: its phone id, Noise key,
/// and when it was paired here.
#[derive(Debug, Clone)]
pub(crate) struct VerifiedOwnerPhone {
    pub(crate) phone_id: String,
    pub(crate) noise_pub: String,
    pub(crate) paired_at: String,
}

/// Runs after [require_paired_phone] on the owner-paired mobile account management routes
/// (`/api/account/{status,logout,unbind,delete,room-key,qr/*,devices/*,web-sessions*,phone/*}`).
///
/// Uses [Phones::session_grant] directly on `PhoneDeliveryClient::Client` ONLY: unlisted
/// `account_verified` browsers AND `TemporaryWeb` sessions are rejected with 403, and a listed
/// pairing must have `PhoneTrustLevel::Owner` plus both `settings:write` and `orchestration:operate`.
async fn require_owner_phone_account_access(
    State(auth): State<PhoneAuth>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let verified = req.extensions().get::<ConnectInfo<PhoneAddr>>().and_then(
        |ConnectInfo(PhoneAddr(delivery))| {
            let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
                return None;
            };
            let (trust_level, scopes) = auth.phones.session_grant(&client.id, &client.noise_pub)?;
            let owner = trust_level == PhoneTrustLevel::Owner
                && scopes.iter().any(|s| s == "settings:write")
                && scopes.iter().any(|s| s == "orchestration:operate");
            owner.then(|| VerifiedOwnerPhone {
                phone_id: client.id.clone(),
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
    let (tx, rx) = mpsc::channel(128);
    let forward = tokio::spawn(async move {
        let mut streams = streams;
        while let Some((io, client)) = streams.recv().await {
            if tx
                .send((io, PhoneDeliveryClient::Client(client)))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let _abort = AbortOnDrop(forward);
    serve_phones_and_temp_web(rx, router).await;
}

/// Serves both paired phone (`ServiceFrom::Client`) and ephemeral temporary web
/// (`ServiceFrom::TemporaryWeb`) streams with [phone_router] until dropped.
pub async fn serve_phones_and_temp_web(
    streams: mpsc::Receiver<(PeerIo, PhoneDeliveryClient)>,
    router: Router,
) {
    let listener = PhoneListener { rx: streams };
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PhoneAddr>(),
    )
    .await;
}

/// The scope a pairing needs for host-wide phone alerts (they name threads, bots and requests).
pub(super) const PHONE_ALERTS_SCOPE: &str = "orchestration:read";

/// Live state held by [super::connection] for an authenticated phone or temporary web stream.
pub(super) struct PhoneSession {
    client: Arc<PhoneDeliveryClient>,
    phones: Arc<Phones>,
    temp_web: Arc<TemporaryWebSessions>,
    membership: watch::Receiver<u64>,
    temp_web_rev: watch::Receiver<u64>,
    gate: watch::Receiver<bool>,
    mobile_live_view: MobileLiveView,
    seal_target: Option<SealTarget>,
    /// This socket's part in the check that a newer socket of the phone starts (phone_sockets.rs).
    challenge: Option<sockets::Challenge>,
    _guard: Option<PhoneConnectionGuard>,
    _temp_guard: Option<TemporaryWebSessionGuard>,
}

/// What a sealed push of this host is addressed with: the relay account and the environment id the phone was told.
#[derive(Clone)]
pub(super) struct SealTarget {
    pub(super) account_id: String,
    pub(super) environment_id: String,
}

/// The client is still admitted and its Pen service session is still up.
fn still_active(
    gate: &watch::Receiver<bool>,
    phones: &Phones,
    temp_web: &TemporaryWebSessions,
    client: &PhoneDeliveryClient,
) -> bool {
    !*gate.borrow() && delivery_admitted(phones, temp_web, client, false)
}

impl PhoneSession {
    /// For the connection, once.
    pub(super) fn take_challenge(&mut self) -> Option<sockets::Challenge> {
        self.challenge.take()
    }

    /// Whether this remote session may hold a keep-awake activity lease. Ephemeral read-only
    /// temporary web guest sessions are excluded so they never pin the host awake.
    pub(super) fn allows_keep_awake_lease(&self) -> bool {
        !self.client.is_temporary_web()
    }

    /// The listed phone behind this session and where its sealed pushes go; None for a verified browser, a temporary
    /// web session and a host without a push relay.
    pub(super) fn seal_phone(&self) -> Option<(ServiceClient, SealTarget)> {
        match self.client.as_ref() {
            PhoneDeliveryClient::Client(c) if !c.account_verified => {
                Some((c.clone(), self.seal_target.clone()?))
            }
            _ => None,
        }
    }

    /// Whether this pairing may get a host-wide phone alert (thread, bot and request ids) now, checked by the alert
    /// forwarder for every alert: the session is still admitted and its pairing's current grant holds
    /// [PHONE_ALERTS_SCOPE]. A temporary web session never gets them, whatever its read scopes.
    pub(super) fn alert_reader(&self) -> super::notification_dismiss::AlertReader {
        let (gate, phones, temp_web, client) = (
            self.gate.clone(),
            self.phones.clone(),
            self.temp_web.clone(),
            self.client.clone(),
        );
        std::sync::Arc::new(move || {
            !client.is_temporary_web()
                && still_active(&gate, &phones, &temp_web, &client)
                && delivery_session_grant(&phones, &client)
                    .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == PHONE_ALERTS_SCOPE))
        })
    }

    /// Live membership, gate, and host-authoritative scope check.
    pub(super) fn frame_allowed(&self, frame: &ClientFrame) -> bool {
        if !self.is_still_active() {
            return false;
        }
        match self.client.as_ref() {
            PhoneDeliveryClient::TemporaryWeb(t) => {
                // Touch idle timer ONLY — never extends hard absolute expires_at_ms.
                self.temp_web.touch_activity(&t.session_id);
                temporary_web_frame_allowed(frame)
            }
            PhoneDeliveryClient::Client(c) => {
                let Some((trust_level, scopes)) =
                    delivery_session_grant(&self.phones, &self.client)
                else {
                    return false;
                };
                // Only admission to the dedicated Hub read. The generic settings path is
                // still closed and cannot supply the live grant or generation checks.
                if let ClientFrame::ListBots {
                    machine: Some(_), ..
                } = frame
                {
                    return !c.account_verified && roster::reader(trust_level, &scopes);
                }
                // Only admission to the dedicated Hub model change (phone_roster.rs), which binds it
                // to the live Pool owner; every other update_bot naming a machine stays closed.
                if let ClientFrame::UpdateBot {
                    machine: Some(_), ..
                } = frame
                {
                    return !c.account_verified
                        && roster::model_writer(trust_level, &scopes)
                        && roster::phone_model_change(frame);
                }
                if roster::is_hub_relay_frame(frame) {
                    return !c.account_verified
                        && roster::hub_relay_admitted(frame, trust_level, &scopes);
                }
                if matches!(
                    frame,
                    ClientFrame::MachineCheck { .. } | ClientFrame::SecretProviders { .. }
                ) && c.account_verified
                {
                    return false;
                }
                if !self.mobile_live_view.admits(frame) {
                    return false;
                }
                // A web session of the same account has the owner's scopes, but it is no device that the person
                // paired with this host, so it cannot take the Vault fence away from agents.
                if c.account_verified
                    && matches!(
                        frame,
                        ClientFrame::UpdateSettings {
                            vault_fence_enabled: Some(_),
                            ..
                        }
                    )
                {
                    return false;
                }
                phone_frame_allowed_for_grant(frame, trust_level, &scopes)
            }
        }
    }

    /// Lane W2-B12: whether this session may answer an approval card from chat
    /// (`send_chat_approval`): a listed, still-admitted pairing (never a temporary web session or
    /// an unlisted account-verified browser) whose live grant has owner trust and
    /// `orchestration:operate`.
    pub(super) fn may_answer_chat_approval(&self) -> bool {
        if !self.is_still_active() {
            return false;
        }
        let PhoneDeliveryClient::Client(client) = self.client.as_ref() else {
            return false;
        };
        if client.account_verified {
            return false;
        }
        delivery_session_grant(&self.phones, &self.client).is_some_and(|(trust, scopes)| {
            trust == PhoneTrustLevel::Owner && scopes.iter().any(|s| s == "orchestration:operate")
        })
    }

    /// A live check that this session is still admitted and still holds `scope`, for a push task
    /// that outlives one frame (the appearance push checks it before every frame it sends).
    pub(super) fn scope_check(
        &self,
        scope: &'static str,
    ) -> impl Fn() -> bool + Send + Sync + 'static {
        let gate = self.gate.clone();
        let phones = self.phones.clone();
        let temp_web = self.temp_web.clone();
        let client = self.client.clone();
        move || {
            still_active(&gate, &phones, &temp_web, &client)
                && delivery_session_grant(&phones, &client)
                    .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == scope))
        }
    }

    /// Synchronous membership and gate check so a frame racing with revocation, expiry, or Pen
    /// session end can never execute.
    pub(super) fn is_still_active(&self) -> bool {
        still_active(&self.gate, &self.phones, &self.temp_web, &self.client)
    }

    /// This session as the sender of a sealed secret frame. A temporary web session has no device key.
    pub(super) fn sealed_sender(&self) -> crate::api::SealedSender {
        match self.client.as_ref() {
            PhoneDeliveryClient::Client(c) => crate::api::SealedSender::Phone {
                id: c.id.clone(),
                noise_pub: c.noise_pub.clone(),
            },
            PhoneDeliveryClient::TemporaryWeb(_) => crate::api::SealedSender::WebSession,
        }
    }

    /// This session as the sender of a plain secret answer. None for a browser: it is in no list, so nobody can remove it.
    pub(super) fn plain_sender(
        &self,
    ) -> Option<goat2_host_mesh::secret_intake::plain::PlainSender> {
        match self.client.as_ref() {
            PhoneDeliveryClient::Client(c) if !c.account_verified => Some(
                goat2_host_mesh::secret_intake::plain::PlainSender::Phone(c.id.clone()),
            ),
            _ => None,
        }
    }

    /// The same check as [Self::is_still_active], readable by the command while it runs.
    pub(super) fn authority(&self) -> goat2_host_mesh::caller_authority::CallerAuthority {
        let gate = self.gate.clone();
        let phones = self.phones.clone();
        let temp_web = self.temp_web.clone();
        let client = self.client.clone();
        goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
            still_active(&gate, &phones, &temp_web, &client)
        })
    }

    /// Returns the host's [`TemporaryWebSessions`] alert hub ONLY if this connection belongs to a
    /// listed `PhoneTrustLevel::Owner` phone (never `TemporaryWeb` or unlisted web sessions).
    pub(super) fn owner_temp_web_sessions(&self) -> Option<Arc<TemporaryWebSessions>> {
        let PhoneDeliveryClient::Client(c) = self.client.as_ref() else {
            return None;
        };
        if c.account_verified {
            return None;
        }
        let (trust, _) = self.phones.session_grant(&c.id, &c.noise_pub)?;
        (trust == PhoneTrustLevel::Owner).then(|| self.temp_web.clone())
    }

    /// Resolves immediately when the Pen service session ends, this phone/session is revoked,
    /// or a temporary web session reaches its hard absolute or idle TTL deadline.
    pub(super) async fn wait_closed(&mut self) {
        loop {
            if !self.is_still_active() {
                tracing::info!(
                    client = %self.client.log_id(),
                    "pen client session closed: gate, revocation, or TTL"
                );
                return;
            }
            let deadline_sleep = match self.client.as_ref() {
                PhoneDeliveryClient::TemporaryWeb(t) => {
                    let now_ms = now_unix_ms();
                    let target_ms = self
                        .temp_web
                        .effective_deadline_ms(&t.session_id)
                        .unwrap_or(now_ms);
                    let rem_ms = target_ms.saturating_sub(now_ms).max(0) as u64;
                    Some(tokio::time::Instant::now() + Duration::from_millis(rem_ms))
                }
                PhoneDeliveryClient::Client(_) => None,
            };
            tokio::select! {
                res = self.gate.changed() => {
                    if res.is_err() || *self.gate.borrow() {
                        tracing::info!(client = %self.client.log_id(), "pen service session ended: closing stream");
                        return;
                    }
                }
                res = self.membership.changed() => {
                    if res.is_err() || !still_active(&self.gate, &self.phones, &self.temp_web, &self.client) {
                        tracing::info!(client = %self.client.log_id(), "phone revoked: closing stream");
                        return;
                    }
                }
                res = self.temp_web_rev.changed() => {
                    if res.is_err() || !still_active(&self.gate, &self.phones, &self.temp_web, &self.client) {
                        tracing::info!(client = %self.client.log_id(), "temporary web session revoked: closing stream");
                        return;
                    }
                }
                () = async {
                    if let Some(at) = deadline_sleep {
                        tokio::time::sleep_until(at).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if !self.is_still_active() {
                        tracing::info!(client = %self.client.log_id(), "temporary web session TTL elapsed: closing stream");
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
            phone = %client.log_id(),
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
            phone = %client.log_id(),
            "phone stream refused: browser Origin header is not allowed"
        );
        return StatusCode::FORBIDDEN.into_response();
    }
    if !delivery_admitted(&app.phones, &app.temp_web, &client, true) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((environment_id, label)) = crate::phone_pairing::phone_machine(app.host.as_ref())
    else {
        tracing::warn!(
            phone = %client.log_id(),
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
    client: Arc<PhoneDeliveryClient>,
    environment_id: String,
    label: String,
) {
    // Subscribe BEFORE checking membership or session state so a revocation or session close
    // racing with the WebSocket upgrade cannot be missed.
    let gate = app.gate.subscribe();
    let membership = app.phones.watch_membership();
    let temp_web_rev = app.temp_web.watch_revocations();
    if *gate.borrow() {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    }
    let (guard, temp_guard) = match client.as_ref() {
        PhoneDeliveryClient::Client(c) if c.account_verified => (None, None),
        PhoneDeliveryClient::Client(c) => {
            let Some(guard) = app.phones.connect(&c.id, &c.noise_pub) else {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            };
            (Some(guard), None)
        }
        PhoneDeliveryClient::TemporaryWeb(t) => {
            let adm = TempWebAdmission {
                session_id: t.session_id.clone(),
                noise_pub: t.noise_pub.clone(),
                origin: t.origin.clone(),
                browser_label: None,
                ip_region: None,
                approver_phone_id: t.approver_phone_id.clone(),
                expires_at_ms: i64::try_from(t.expires_at_ms).unwrap_or(0),
                idle_timeout_ms: i64::try_from(t.idle_timeout_ms).unwrap_or(0),
            };
            let Ok(temp_guard) = app.temp_web.connect(adm) else {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            };
            (None, Some(temp_guard))
        }
    };
    let Some((trust_level, scopes)) = delivery_session_grant(&app.phones, &client) else {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let push = if client.is_temporary_web() {
        None
    } else {
        app.services
            .push_target
            .as_ref()
            .and_then(|target| target())
    };
    let mut session = PhoneSession {
        client: client.clone(),
        phones: app.phones.clone(),
        temp_web: app.temp_web.clone(),
        membership,
        temp_web_rev,
        gate,
        mobile_live_view: app.mobile_live_view,
        seal_target: push.as_ref().map(|target| SealTarget {
            account_id: target.account_id.clone(),
            environment_id: environment_id.clone(),
        }),
        challenge: None,
        _guard: guard,
        _temp_guard: temp_guard,
    };
    let hello = HostFrame::PhoneHello {
        push,
        hello: {
            let mut hello = if client.is_temporary_web() {
                phone_mesh_hello()
            } else {
                let mut h = phone_hello_for_live_view(
                    &app.services,
                    app.options.push,
                    app.host.serves_slack_channel(),
                    app.mobile_live_view,
                );
                if app.host.live_access().is_some() {
                    h.capabilities
                        .push(goat2_contracts::LIVE_ACCESS_CAPABILITY.to_owned());
                }
                // Thread boards (ws/board.rs): read and watch with orchestration:read, act with operate.
                if app.host.board().is_some() {
                    h.capabilities
                        .push(goat2_contracts::BOARD_WS_CAPABILITY.to_owned());
                    h.capabilities
                        .push(goat2_contracts::BOARD_WS_V2_CAPABILITY.to_owned());
                    h.capabilities
                        .push(goat2_contracts::BOARD_RESOLVE_CAPABILITY.to_owned());
                }
                // This host decides phone alerts and sends them on this socket (phone_alert frames).
                // Temporary web sessions never receive them.
                if app.options.phone_alerts.is_some() {
                    h.capabilities
                        .push(goat2_contracts::PHONE_ALERTS_CAPABILITY.to_owned());
                }
                // Only a listed phone can ask for a key (push_seal.rs).
                let seals = app.options.phone_alerts.as_ref();
                if session.seal_phone().is_some()
                    && seals.is_some_and(|hub| hub.seal_store().is_some())
                {
                    h.capabilities
                        .push(goat2_contracts::PUSH_SEAL_CAPABILITY.to_owned());
                }
                h
            };
            if client.is_temporary_web() {
                hello
                    .capabilities
                    .push("temporary_web_read_only".to_owned());
            }
            if app.options.client_ws_zstd {
                hello
                    .capabilities
                    .push(goat2_contracts::CLIENT_WS_ZSTD_CAP.to_owned());
                hello
                    .capabilities
                    .push(goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP.to_owned());
            }
            hello
        },
        environment_id,
        label,
        phone_id: phone_hello_id_for_delivery(&client),
        trust_level: Some(trust_level),
        scopes: Some(scopes),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        tracing::error!(phone = %client.log_id(), "phone_hello failed to serialize; closing stream");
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
    let sender = session.sealed_sender();
    // This socket works, so older ones of the same phone have to show that they still do.
    let noise_pub = match client.as_ref() {
        PhoneDeliveryClient::Client(c) => &c.noise_pub,
        PhoneDeliveryClient::TemporaryWeb(t) => &t.noise_pub,
    };
    let listed = app.sockets.opened(client.log_id(), noise_pub);
    session.challenge = Some(listed.challenge());
    let host = app.host.clone();
    let connection = Box::pin(connection(
        socket,
        None,
        phone_app(
            app.host,
            app.options,
            app.inbox_wires,
            app.fleet_cache,
            app.cold_unread_warmed,
        ),
        Some(session),
        sender,
    ));
    let stalled = move |since| Duration::from_millis(host.stalled_ms_since(since));
    tokio::select! {
        biased; // what has arrived is read before the time is up
        () = connection => {}
        () = listed.abandoned(stalled) => {
            tracing::info!(phone = %client.log_id(), "an older phone stream was silent after a newer one opened: closing it");
        }
    }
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
