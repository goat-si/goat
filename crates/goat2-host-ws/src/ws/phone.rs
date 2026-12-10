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

/// Environment switch for paired-phone live view (`GOAT2_MOBILE_LIVE_VIEW`), read once per phone
/// router; see [MobileLiveView] for its values.
pub const MOBILE_LIVE_VIEW_ENV: &str = "GOAT2_MOBILE_LIVE_VIEW";

/// What a paired phone may do with live view on this host (Part 6A-4).
///
/// Watching an agent's browser tab is on by default: frames are the redacted, fail-closed
/// browser live frames (`screen::live_frames`, private frames withheld), paced and size-capped by
/// `BrowserViewerAsk::clamped` (<= 10 fps, <= 960 px, <= 256 KiB per frame), bounded per
/// connection and host-wide (`ws::MAX_PREVIEW_SUBS_PER_CONNECTION`, `ws::MAX_PREVIEW_SUBS_PER_HOST`),
/// and need `orchestration:read`. Desktop (computer use) frames and paired-person takeover/input
/// stay opt-in: they show arbitrary desktop windows or send input, and the CUA takeover slice is
/// still landing (docs/lanes/goat2_mobile_live_view.md S3+S4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobileLiveView {
    /// `GOAT2_MOBILE_LIVE_VIEW=0` (or false/no/off, or any value not listed here): nothing.
    Off,
    /// Unset (the default) or `browser`: browser tab frames only, no control.
    BrowserView,
    /// `GOAT2_MOBILE_LIVE_VIEW=1` (or true/yes/on/full): browser and desktop frames plus takeover.
    Full,
}

impl MobileLiveView {
    /// Parses the switch value; unknown values fail closed to [MobileLiveView::Off].
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::BrowserView;
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "browser" => Self::BrowserView,
            "1" | "true" | "yes" | "on" | "full" => Self::Full,
            _ => Self::Off,
        }
    }

    /// The explicit test override: `true` is [MobileLiveView::Full], `false` is [MobileLiveView::Off].
    pub fn from_full(full: bool) -> Self {
        if full { Self::Full } else { Self::Off }
    }

    /// Hello capabilities this mode advertises.
    pub fn capabilities(self) -> &'static [&'static str] {
        match self {
            Self::Off => &[],
            Self::BrowserView => &["browser_preview_frames"],
            Self::Full => &[
                "preview_frames",
                "browser_preview_frames",
                "live_view_control",
                "desktop_live_view_control",
            ],
        }
    }

    /// Whether this mode admits a live-view frame (other frames are not live view: true).
    pub fn admits(self, frame: &ClientFrame) -> bool {
        match frame {
            ClientFrame::SubscribePreviewFrames { surface, .. } => match self {
                Self::Full => true,
                Self::BrowserView => {
                    *surface == Some(goat2_contracts::PreviewFrameSurface::Browser)
                }
                Self::Off => false,
            },
            ClientFrame::LiveViewTakeControl { .. }
            | ClientFrame::LiveViewReleaseControl { .. }
            | ClientFrame::LiveViewInput { .. } => self == Self::Full,
            // Rule 6: paired phones never navigate browser live view by URL.
            ClientFrame::LiveViewNavigate { .. } => false,
            _ => true,
        }
    }

    /// Client-aware live-view admission: preserves paired-phone Rule 6 and view-only defaults,
    /// while admitting owner `account_verified` hosted-web sessions for browser live control and
    /// URL navigation (still subject to `live_access` and `orchestration:operate`).
    pub fn admits_for_client(self, frame: &ClientFrame, account_verified: bool) -> bool {
        if !account_verified {
            return self.admits(frame);
        }
        match frame {
            ClientFrame::LiveViewNavigate { .. } => self != Self::Off,
            ClientFrame::LiveViewTakeControl { surface, .. }
            | ClientFrame::LiveViewReleaseControl { surface, .. }
            | ClientFrame::LiveViewInput { surface, .. } => {
                self == Self::Full
                    || (self == Self::BrowserView
                        && *surface == goat2_contracts::PreviewFrameSurface::Browser)
            }
            _ => self.admits(frame),
        }
    }
}

/// Reads [MOBILE_LIVE_VIEW_ENV] once (callers store the result; see [PhoneApp]).
pub fn mobile_live_view_mode() -> MobileLiveView {
    MobileLiveView::parse(std::env::var(MOBILE_LIVE_VIEW_ENV).ok().as_deref())
}

/// Optional host HTTP/WS services mounted alongside `/ws` on the paired-phone router.
#[derive(Clone, Default)]
pub struct PhoneServices {
    pub assets: Option<Arc<AssetService>>,
    pub uploads: Option<Arc<AttachmentUploads>>,
    pub speech: Option<Arc<SpeechService>>,
    pub push_target:
        Option<Arc<dyn Fn() -> Option<goat2_contracts::PhonePushTarget> + Send + Sync>>,
    /// ART-UX: the artifact render and storage routes (`/api/artifacts/render/...`,
    /// `/api/artifacts/storage/...`), so the owner's hosted web reads a render it opened through the
    /// same Pen session; a render token and a bridge handle still gate every request.
    pub artifacts: Option<axum::Router>,
    /// Data directory for owner-paired mobile `/api/account/{status,logout,unbind,delete}` routes.
    pub account_data_dir: Option<std::path::PathBuf>,
    /// Optional prebuilt account router (tests injecting a mock Pen client).
    pub account_router: Option<axum::Router>,
}

/// This host's [MeshHello] carried inside [HostFrame::PhoneHello].
pub fn phone_mesh_hello() -> MeshHello {
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities: Vec::new(),
        host_version: goat2_host_kit::build_info::version(),
    }
}

/// Builds [MeshHello] advertising the tunnel/media/command capabilities mounted on this phone router.
pub fn phone_mesh_hello_for(services: &PhoneServices) -> MeshHello {
    phone_mesh_hello_for_mode(services, mobile_live_view_mode())
}

/// Builds [MeshHello] with an explicit full/off live-view override (tests; `true` is
/// [MobileLiveView::Full]) without touching process-wide env vars.
pub fn phone_mesh_hello_for_live_view(
    services: &PhoneServices,
    mobile_live_view: bool,
) -> MeshHello {
    phone_mesh_hello_for_mode(services, MobileLiveView::from_full(mobile_live_view))
}

/// Builds [MeshHello] for an explicit [MobileLiveView] mode.
pub fn phone_mesh_hello_for_mode(services: &PhoneServices, live_view: MobileLiveView) -> MeshHello {
    let mut capabilities = vec![
        "secret_requests".to_owned(),
        "computer_use_stop".to_owned(),
        "host_memory".to_owned(),
        "usage_ledger".to_owned(),
        // Bot chat tabs (#4246): bot_chat_tab and BotProfile.chatTabs (host_status.botChatTabs).
        "bot_chat_tabs".to_owned(),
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
    capabilities.extend(live_view.capabilities().iter().map(|cap| (*cap).to_owned()));
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities,
        host_version: goat2_host_kit::build_info::version(),
    }
}

/// The phone capability of a host that serves the `slack_channel` command's phone-safe ops
/// ([slack_channel_policy]).
pub const PHONE_CAP_SLACK_CHANNEL: &str = "slack_channel";

/// [phone_mesh_hello_for] plus push/1 when this host serves it (lane goat2_perf_host_push: `set_push`
/// and `subscribe_cards.options`), and `slack_channel` when it serves Slack.
pub fn phone_hello_for(services: &PhoneServices, push: bool, slack_channel: bool) -> MeshHello {
    phone_hello_for_live_view(services, push, slack_channel, mobile_live_view_mode())
}

fn phone_hello_for_live_view(
    services: &PhoneServices,
    push: bool,
    slack_channel: bool,
    live_view: MobileLiveView,
) -> MeshHello {
    let mut hello = phone_mesh_hello_for_mode(services, live_view);
    if push {
        hello
            .capabilities
            .push(goat2_contracts::PUSH_CAPABILITY.to_owned());
    }
    if slack_channel {
        hello.capabilities.push(PHONE_CAP_SLACK_CHANNEL.to_owned());
    }
    hello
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
    let initially_cancelled = *gate_rx.borrow() || !client_admitted(&phones, &client);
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
                    if res.is_err() || !client_admitted(&phones, &client) {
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
    if !client_admitted(&app.phones, &client) {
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
    let session_guard = match service.try_register_ws_session(session_id.clone()) {
        Ok(guard) => guard,
        Err(crate::speech::SessionRegisterError::ShuttingDown) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "speech service is shutting down",
            )
                .into_response();
        }
        Err(crate::speech::SessionRegisterError::Duplicate) => {
            return (StatusCode::CONFLICT, "speech session_id is already active").into_response();
        }
        Err(crate::speech::SessionRegisterError::Busy) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                axum::Json(json!({
                    "ok": false,
                    "code": "speech_busy",
                    "message": "too many concurrent speech sessions",
                })),
            )
                .into_response();
        }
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
            let _phone_guard = if client.account_verified {
                None
            } else {
                let Some(guard) = phones.connect(&client.id, &client.noise_pub) else {
                    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                    return;
                };
                Some(guard)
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
    /// Requires every listed scope.
    Scopes(&'static [&'static str]),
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
        // Fleet checks on phones may never pivot through this host to a peer.
        ClientFrame::FleetUpdateCheck { hosts, .. } => {
            if matches!(hosts.as_deref(), Some([host]) if host == "local") {
                PhoneFramePolicy::Scope("orchestration:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        // Protocol housekeeping allowed for any authenticated Pen session.
        // The connection's own push policy (lane goat2_perf_host_push): no data, only pacing.
        ClientFrame::Pong { .. }
        | ClientFrame::Unsubscribe { .. }
        | ClientFrame::SetPush { .. }
        | ClientFrame::SetClientPresence { .. } => PhoneFramePolicy::SessionControl,
        // Another machine's own git and forge CLIs (Settings > Source Control, no thread) are
        // desktop-only: a phone reaches every machine itself (1-hop) and never pivots through a
        // host to another. A thread's forge check on another machine stays a panel read below.
        ClientFrame::ForgeProviders {
            machine: Some(_),
            thread_id: None,
            ..
        } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's computer-use permissions (Settings > Computer use) are desktop-only: a
        // phone reaches every machine itself (1-hop) and never pivots through a host to another.
        ClientFrame::ComputerUsePermissions {
            machine: Some(_), ..
        }
        | ClientFrame::ListComputerUseApps {
            machine: Some(_), ..
        }
        | ClientFrame::RevokeComputerUseApp {
            machine: Some(_), ..
        }
        // Settings > Devices is desktop-only, here and for another machine.
        | ClientFrame::DeviceSettings { .. }
        // Fleet > Routing's Remote MCP Connect for another machine is desktop-only.
        | ClientFrame::FleetRouting { .. } => PhoneFramePolicy::LocalUiOnly,
        // Durable artifacts (ART-UX, owner 2026-12-08): a phone or the owner's hosted web views this
        // host's artifacts (list, versions, text, a render and its storage bridge) through the same
        // Pen session it reads threads with; another machine's artifacts it reads from that machine
        // itself (1-hop), never through this host. Content writes stay with the local UI (the arm below).
        ClientFrame::SubscribeArtifacts { machine: None, .. }
        | ClientFrame::ArtifactList { machine: None, .. }
        | ClientFrame::ArtifactGet { machine: None, .. }
        | ClientFrame::ArtifactReadText { machine: None, .. }
        | ClientFrame::ArtifactRenderOpen { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
        // Pinning a version on this host (mobile Artifacts, 2026-12-10) holds it from retention: a
        // write, so it needs the operate scope a read-only pairing lacks. The text never changes.
        ClientFrame::ArtifactSetPinned { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:operate")
        }
        ClientFrame::SubscribeArtifacts {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactList {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactGet {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactSetPinned {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactReadText {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactRenderOpen {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's project list (ui_remote_panels.projects/1) and a remote thread's MCP app request
        // (ui_thread_control.mcp_apps/1) are desktop-only: a phone reaches every machine itself (1-hop) and never
        // pivots through a host to another.
        ClientFrame::SubscribeProjects {
            machine: Some(_), ..
        }
        | ClientFrame::McpAppRequest {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's memory (Settings > Memory) is desktop-only: a phone reaches every machine
        // itself (1-hop) and never pivots through a host to another.
        ClientFrame::SubscribeMemory { machine: Some(_), .. }
        | ClientFrame::MemoryListFiles { machine: Some(_), .. }
        | ClientFrame::MemoryReadFile { machine: Some(_), .. }
        | ClientFrame::MemoryWriteFile { machine: Some(_), .. }
        | ClientFrame::MemorySearch { machine: Some(_), .. }
        | ClientFrame::MemoryForget { machine: Some(_), .. }
        | ClientFrame::MemorySyncNow { machine: Some(_), .. }
        | ClientFrame::MemoryCompact { machine: Some(_), .. }
        | ClientFrame::MemoryRebuildIndex { machine: Some(_), .. }
        | ClientFrame::MemoryDreamNow { machine: Some(_), .. }
        | ClientFrame::MemoryCancelDream { machine: Some(_), .. }
        | ClientFrame::MemoryDreamPending { machine: Some(_), .. }
        | ClientFrame::MemoryDreamResolve { machine: Some(_), .. }
        | ClientFrame::MemoryListHistoryRuns { machine: Some(_), .. }
        | ClientFrame::MemoryRevertRun { machine: Some(_), .. }
        | ClientFrame::MemoryRemoveFile { machine: Some(_), .. }
        | ClientFrame::MemorySemanticAction { machine: Some(_), .. }
        | ClientFrame::MemoryEffectivePrompt { machine: Some(_), .. } => PhoneFramePolicy::LocalUiOnly,
        // Another machine's bots and channels (Settings > Bots & Channels) are desktop-only: a phone
        // reaches every machine itself (1-hop) and never pivots through a host to another.
        ClientFrame::ListBots { .. }
        | ClientFrame::CreateBot {
            machine: Some(_), ..
        }
        | ClientFrame::UpdateBot {
            machine: Some(_), ..
        }
        | ClientFrame::ArchiveBot {
            machine: Some(_), ..
        }
        | ClientFrame::RestoreBot {
            machine: Some(_), ..
        }
        | ClientFrame::DeleteBot {
            machine: Some(_), ..
        }
        | ClientFrame::SlackChannel {
            machine: Some(_), ..
        } => PhoneFramePolicy::LocalUiOnly,

        // orchestration:read (includes remote-thread reads routed to bound peers)
        ClientFrame::SubscribeThread { .. }
        | ClientFrame::ReadPage { .. }
        | ClientFrame::ResyncItem { .. }
        | ClientFrame::SubscribeCards { .. }
        | ClientFrame::SubscribeProjects { .. }
        | ClientFrame::SubscribeInbox { .. }
        | ClientFrame::SubscribeAttention { .. }
        | ClientFrame::SubscribeHostStatus { .. }
        | ClientFrame::SubscribeFleet { .. }
        | ClientFrame::SubscribeFleetSummary { .. }
        | ClientFrame::SubscribeFleetUsage { .. }
        | ClientFrame::OpenMachine { .. }
        | ClientFrame::GetMachineNewThreadOptions { .. }
        | ClientFrame::SetMachineInterest { .. }
        | ClientFrame::ComputerUsePermissions { .. }
        | ClientFrame::ListComputerUseApps { .. }
        | ClientFrame::ListDesktopApps { .. }
        | ClientFrame::SubscribePreviewFrames { .. }
        | ClientFrame::GetTurnItem { .. }
        | ClientFrame::VcsCommits { .. }
        | ClientFrame::VcsDiff { .. }
        | ClientFrame::VcsPatch { .. }
        | ClientFrame::VcsDiffFileContents { .. }
        | ClientFrame::ListRefs { .. }
        | ClientFrame::GitStatus { .. }
        | ClientFrame::VcsRefreshUpstream { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestList { .. }
        | ClientFrame::PullRequestSearch { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::PullRequestCapabilities { .. }
        | ClientFrame::PullRequestReviewerCandidates { .. }
        | ClientFrame::PullRequestLabelCandidates { .. }
        | ClientFrame::PullRequestBaseCandidates { .. }
        | ClientFrame::PullRequestMilestoneCandidates { .. }
        | ClientFrame::PullRequestAssigneeCandidates { .. }
        | ClientFrame::PullRequestCheckLog { .. }
        | ClientFrame::IssueGet { .. }
        | ClientFrame::IssueComments { .. }
        | ClientFrame::IssueSearch { .. }
        | ClientFrame::PullRequestWorkflowRuns { .. }
        | ClientFrame::PullRequestDeployments { .. }
        | ClientFrame::PullRequestTimeline { .. }
        | ClientFrame::PullRequestViewedFiles { .. }
        | ClientFrame::PullRequestDiff { .. }
        | ClientFrame::PullRequestDiffFileContents { .. }
        | ClientFrame::PullRequestLinkedThreads { .. }
        | ClientFrame::ThreadPullRequest { .. }
        | ClientFrame::SubscribePullRequest { .. }
        | ClientFrame::SubscribeVcsStatus { .. }
        | ClientFrame::SubscribeVcsBranch { .. }
        | ClientFrame::SubscribePullRequestRefreshes { .. }
        | ClientFrame::SearchThreads { .. }
        | ClientFrame::ListWorktrees { .. }
        | ClientFrame::GetThreadWorkspaceStatus { .. }
        | ClientFrame::ListScheduledTasks { .. }
        | ClientFrame::ListBotProposals { .. }
        | ClientFrame::ListBotWork { .. }
        | ClientFrame::SurfaceIconUrl { .. } => PhoneFramePolicy::Scope("orchestration:read"),

        // A project script edit sets commands this machine runs: `settings:write` beside operate, as
        // GOAT 1 gates script settings (`requiredScopesForServerSettingsPatch`, contracts auth.ts).
        // Edits that leave scripts alone stay in the operate group below.
        ClientFrame::UpdateProject {
            scripts: Some(_), ..
        } => PhoneFramePolicy::Scopes(PROJECT_SCRIPT_EDIT_SCOPES),

        // orchestration:operate (includes remote-thread writes routed to bound peers)
        ClientFrame::SendInput { .. }
        | ClientFrame::StartThread { .. }
        | ClientFrame::StopThread { .. }
        | ClientFrame::WorkStallWait { .. }
        | ClientFrame::WorkStallStop { .. }
        | ClientFrame::StopHeldTurn { .. }
        | ClientFrame::GoalControl { .. }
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
        | ClientFrame::ResolveBotProposal { .. }
        | ClientFrame::UpdateBot { .. }
        | ClientFrame::ArchiveBot { .. }
        | ClientFrame::RestoreBot { .. }
        | ClientFrame::BotChatTab { .. }
        | ClientFrame::CreateAssetUrl { .. }
        | ClientFrame::CreateAttachmentUploadUrl { .. }
        | ClientFrame::AnswerSecretRequest { .. }
        | ClientFrame::UpdateProject { .. }
        | ClientFrame::DeleteProject { .. }
        | ClientFrame::RemoveWorktree { .. }
        | ClientFrame::RestoreThreadWorkspace { .. }
        | ClientFrame::McpAppRequest { .. }
        | ClientFrame::WatchThreadPullRequest { .. }
        | ClientFrame::RunScheduledTask { .. }
        // Allowed: emergency computer-use stop from a paired phone (resume stays desktop-only)
        | ClientFrame::StopComputerUse { .. }
        // Allowed when GOAT2_MOBILE_LIVE_VIEW is enabled: paired-person live-view takeover & input
        | ClientFrame::LiveViewTakeControl { .. }
        | ClientFrame::LiveViewReleaseControl { .. }
        | ClientFrame::LiveViewInput { .. }
        | ClientFrame::LiveViewNavigate { .. } => PhoneFramePolicy::Scope("orchestration:operate"),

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
        ClientFrame::GitPreparePullRequestThread { mode: goat2_contracts::GitPreparePullRequestThreadMode::Worktree, thread_id: Some(_), .. } => PhoneFramePolicy::Scopes(&["source-control:write", "orchestration:operate"]),
        ClientFrame::GitPreparePullRequestThread { .. }
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::GitPull { .. }
        | ClientFrame::GitInit { .. }
        | ClientFrame::PublishRepository { .. }
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::ChangeThreadWorkspace { .. }
        | ClientFrame::IssueWrite { .. }
        | ClientFrame::PullRequestRunAction { .. }
        | ClientFrame::PullRequestUpdate { .. }
        | ClientFrame::PullRequestComment { .. }
        | ClientFrame::PullRequestUpdateComment { .. }
        | ClientFrame::PullRequestSubmitReview { .. }
        | ClientFrame::PullRequestReplyThread { .. }
        | ClientFrame::PullRequestSetThreadResolution { .. }
        | ClientFrame::PullRequestSetReaction { .. }
        | ClientFrame::PullRequestSetFileViewed { .. }
        | ClientFrame::PullRequestRequestReviewers { .. }
        | ClientFrame::PullRequestSetMilestone { .. }
        | ClientFrame::PullRequestSetAssignees { .. }
        | ClientFrame::PullRequestSetLabels { .. } => PhoneFramePolicy::Scope("source-control:write"),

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
        // Another machine's own skills inventory (no thread) is desktop-only: a phone reaches every
        // machine itself (1-hop) and never pivots through a host to another.
        ClientFrame::RescanGlobalSkills {
            machine: Some(_),
            thread_id: None,
            ..
        } => PhoneFramePolicy::LocalUiOnly,
        ClientFrame::RescanGlobalSkills { .. }
        | ClientFrame::ImportFromDev { .. }
        | ClientFrame::DismissDevImportOffer { .. }
        // The Pool's primary computer is an owner setting of the Pool (W2-Pool Step 3).
        | ClientFrame::PoolPrimarySet { .. } => PhoneFramePolicy::Scope("settings:write"),

        // Add project (lane RP): on the phone's own host as before; on another machine of the fleet
        // (`machine: Some(_)`) desktop-only, as a phone reaches every machine itself (1-hop) and never
        // pivots through a host to another.
        ClientFrame::BrowseDirectory { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("filesystem:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::CreateProject {
            machine, scripts, ..
        } => {
            if machine.is_some() {
                PhoneFramePolicy::LocalUiOnly
            } else if scripts.is_some() {
                // Any scripts value, `[]` included, is a script save (it can revoke setup-script
                // approvals for the root), as GOAT 1 `requiredScopesForProjectMutation` gates it.
                PhoneFramePolicy::Scopes(PROJECT_SCRIPT_EDIT_SCOPES)
            } else {
                PhoneFramePolicy::Scope("orchestration:operate")
            }
        }
        ClientFrame::OpenProjectFolder { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }

        // Conditionally allowed on paired phones: local reads stay allowed (`orchestration:read`),
        // while remote-machine reads (`machine: Some(_)`) stay desktop-only so a phone never pivots via a hub.
        ClientFrame::SubscribeProviders { machine, .. }
        | ClientFrame::RefreshProviders { machine, .. }
        | ClientFrame::SubscribeSettings { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("orchestration:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }

        // Host-local settings: paired phones may ONLY update notification preferences (`notifications`
        // and/or `goat_bot_alerts`) for this host (`machine: None`) under `settings:write`. Every field
        // is destructured exhaustively (no `..`) so any future setting fails to compile until classified.
        ClientFrame::UpdateSettings {
            req_id: _,
            client_request_id: _,
            goat_bot_alerts,
            notifications,
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            keep_awake_while_agents_work,
            lan_connections,
            direct_mode,
            automatic_runtime_updates,
            automatic_server_updates,
            computer_use_enabled,
            cua_strict_input_guards,
            enable_agent_browser_access,
            blocked_browser_hosts,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            memory_enabled,
            memory_sync_enabled,
            memory_episodic_retention,
            memory_dream_enabled,
            memory_dream_require_l1_approval,
            memory_semantic_enabled,
            automatic_git_fetch_interval,
            sidebar_auto_settle_on_merge,
            sidebar_auto_settle_keep_pull_requests,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
            source_control_writing_style,
            github_account_choices,
            github_account_choice_patch,
            source_control_custom_instructions,
            follow_change_request_templates,
            thread_title_instructions,
            disabled_global_skills,
            agent_tool_listing,
            enable_agent_theme_writes,
            mcp_lazy_start_servers,
            disabled_built_in_skills,
            provider_order,
            remote_live_access,
            pull_request_watch_policy,
            machine,
        } => {
            let has_notification_patch = goat_bot_alerts.is_some() || notifications.is_some();
            let only_notifications = machine.is_none()
                && storage_cleanup.is_none()
                && worktree_cleanup.is_none()
                && snooze_presets.is_none()
                && snooze_limited_threads.is_none()
                && auto_resume_limited_threads.is_none()
                && keep_awake_while_agents_work.is_none()
                && lan_connections.is_none()
                && direct_mode.is_none()
                && automatic_runtime_updates.is_none()
                && automatic_server_updates.is_none()
                && computer_use_enabled.is_none()
                && cua_strict_input_guards.is_none()
                && enable_agent_browser_access.is_none()
                && blocked_browser_hosts.is_none()
                && show_agent_cursor.is_none()
                && cursor_name_label.is_none()
                && cursor_window_border.is_none()
                && memory_enabled.is_none()
                && memory_sync_enabled.is_none()
                && memory_episodic_retention.is_none()
                && memory_dream_enabled.is_none()
                && memory_dream_require_l1_approval.is_none()
                && memory_semantic_enabled.is_none()
                && automatic_git_fetch_interval.is_none()
                && sidebar_auto_settle_on_merge.is_none()
                && sidebar_auto_settle_keep_pull_requests.is_none()
                && new_worktrees_start_from_origin.is_none()
                && text_generation_model_selection.is_none()
                && source_control_writing_style.is_none()
                && github_account_choices.is_none()
                && github_account_choice_patch.is_none()
                && source_control_custom_instructions.is_none()
                && follow_change_request_templates.is_none()
                && thread_title_instructions.is_none()
                && disabled_global_skills.is_none()
                && agent_tool_listing.is_none()
                && enable_agent_theme_writes.is_none()
                && mcp_lazy_start_servers.is_none()
                && disabled_built_in_skills.is_none()
                && provider_order.is_none()
                && remote_live_access.is_none()
                && pull_request_watch_policy.is_none();
            if has_notification_patch && only_notifications {
                PhoneFramePolicy::Scope("settings:write")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }

        // LocalUiOnly: explicit product & security boundaries preserved from existing policy.
        // - Desktop screen relay
        ClientFrame::DesktopScreenAttach { .. }
        | ClientFrame::SetMachineEnabled { .. }
        | ClientFrame::RetryMachine { .. }
        | ClientFrame::ScreenTabReply { .. }
        | ClientFrame::PermissionGuideReply { .. }
        | ClientFrame::ScreenTabEvent { .. }
        | ClientFrame::ScreenTabFavicon { .. }
        // - Phone pairing & management (local UI only; invites hold QR secrets)
        | ClientFrame::SubscribePhones { .. }
        | ClientFrame::CreatePhoneInvite { .. }
        | ClientFrame::AnswerPhonePairing { .. }
        | ClientFrame::CancelPhoneInvite { .. }
        | ClientFrame::RemovePhones { .. }
        // - Host-local native app icon URL minting (desktop-only)
        | ClientFrame::NativeAppIconUrl { .. }
        // - This machine's keyboard shortcuts (desktop Settings > Shortcuts; phones have none, PRD part9)
        | ClientFrame::ClientSettingsGet { .. }
        | ClientFrame::ClientSettingsUpdate { .. }
        | ClientFrame::KeybindingsGet { .. }
        | ClientFrame::MeasureStorage { .. }
        | ClientFrame::KeybindingsSave { .. }
        // - This machine's appearance settings (desktop Settings > Appearance)
        | ClientFrame::ReadAppearance { .. }
        | ClientFrame::UpdateAppearance { .. }
        | ClientFrame::UpsertMcpServer { .. }
        | ClientFrame::PatchMcpServer { .. }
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
        | ClientFrame::ProviderAuthComplete { .. }
        | ClientFrame::UpdateProvider { .. }
        | ClientFrame::ProviderInstallRemove { .. }
        | ClientFrame::UninstallAcpRegistryManagedBinary { .. }
        | ClientFrame::AcceptAcpRegistryUrlAuth { .. }
        | ClientFrame::SearchAcpRegistry { .. }
        | ClientFrame::PrepareAcpRegistryAgent { .. }
        | ClientFrame::ListAcpRegistrySessions { .. }
        | ClientFrame::SetProviderInstance { .. }
        | ClientFrame::DeleteProviderInstance { .. }
        // - Storage cleanup, machine trust/admin, CUA app revocation & resume (StopComputerUse is allowed above)
        | ClientFrame::RunStorageCleanup { .. }
        | ClientFrame::RespondWorktreeCleanupPreview { .. }
        | ClientFrame::CleanWorktreeBuildArtifacts { .. }
        | ClientFrame::SubscribeStorageCleanup { .. }
        // - Durable artifact writes stay with the local UI (ART-UX 2026-12-08: the hosted web and phones
        //   view artifacts and manage retention pins, see the read arm above)
        | ClientFrame::ArtifactCreate { .. }
        | ClientFrame::ArtifactPromote { .. }
        | ClientFrame::ArtifactRestore { .. }
        | ClientFrame::ForgetMachine { .. }
        | ClientFrame::TrustMachine { .. }
        | ClientFrame::RevokeComputerUseApp { .. }
        // Installing the computer use driver is a Settings step at a desktop, here or for another machine.
        | ClientFrame::ComputerUseInstallDriver { .. }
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
        // - Git branch delete & checkpoint file revert
        | ClientFrame::GitDeleteBranch { .. }
        | ClientFrame::RevertCheckpoint { .. }
        // - Verdict 49: scheduled task creation and permanent deletion stay desktop-only
        | ClientFrame::CreateScheduledTask { .. }
        | ClientFrame::DeleteScheduledTask { .. }
        // - Permanent bot deletion stays local-UI-only (reversible archive_bot / restore_bot allowed)
        | ClientFrame::DeleteBot { .. }
        // - SSH host bootstrap, fleet updates, project clones, OpenCodex sync, manual PR links
        | ClientFrame::SshHostPrepare { .. }
        // Add a machine over SSH reads ~/.ssh, pins host keys and mints a Pen invite: this computer only.
        | ClientFrame::SshHostsList { .. }
        | ClientFrame::SshConnect { .. }
        | ClientFrame::SshForget { .. }
        // The owner name and this machine's name are set at this computer (first run, Settings).
        | ClientFrame::IdentityRead { .. }
        | ClientFrame::IdentitySet { .. }
        // Which tailnet devices could join is asked at this computer (Add a machine, first run).
        | ClientFrame::TailnetPeersList { .. }
        // Joining a fleet with a code, and letting a machine in, happen at the two computers (J2-J4).
        | ClientFrame::CodeJoinStart { .. }
        | ClientFrame::CodeJoinFinish { .. }
        | ClientFrame::CodeJoinAnswer { .. }
        // Approving or denying a machine joining this account's locked mesh stays on a local desktop UI.
        | ClientFrame::AccountJoinAnswer { .. }
        // Minting or redeeming a desktop-to-desktop Pen 2 invite token happens at this computer only.
        | ClientFrame::MachineInviteCreate { .. }
        | ClientFrame::MachineJoinInvite { .. }
        // Connections on this network open for an Add a machine dialog at this computer (pen-lan-off rule 4 B).
        | ClientFrame::LanLease { .. }
        | ClientFrame::FleetUpdateApply { .. }
        | ClientFrame::SubscribeProjectClones { .. }
        | ClientFrame::CloneProject { .. }
        | ClientFrame::CancelProjectClone { .. }
        | ClientFrame::OpencodexSync { .. }
        | ClientFrame::LinkThreadPullRequest { .. }
        | ClientFrame::UnlinkThreadPullRequest { .. }
        // GitHub App sign-in writes this host's forge credentials (forge lane L2).
        | ClientFrame::ForgeGithubApp { .. }
        | ClientFrame::LocateThread { .. }
        // Approving a setup script or Git hook runs repository code on this computer: the person
        // reviews the file here, so a paired phone never approves (R1-L1b).
        | ClientFrame::ApproveWorktreeScript { .. } => PhoneFramePolicy::LocalUiOnly,

        ClientFrame::SlackChannel { request, .. } => slack_channel_policy(request),
    }
}

/// The `slack_channel` ops a paired phone may run: none that carries or changes a Slack token.
/// Reads take `orchestration:read` (v1 RpcAuthorization.ts:88 `slackChannel.getSettings`); the
/// ops that act on the connection or its linked people take `settings:write`. `configure` (which
/// carries the write-only `xapp-`/`xoxb-` tokens) and `disconnect` stay on this computer, as v1
/// kept `slackChannel.configure`/`disconnect` off its phone table. No wildcard arm: a new op
/// needs its own decision before it compiles.
pub fn slack_channel_policy(op: &goat2_contracts::SlackChannelOp) -> PhoneFramePolicy {
    use goat2_contracts::SlackChannelOp as Op;
    match op {
        Op::GetSettings | Op::ListChannels { .. } => PhoneFramePolicy::Scope("orchestration:read"),
        Op::TestPing { .. }
        | Op::Reconnect { .. }
        | Op::IssueLinkCode { .. }
        | Op::UnlinkUser { .. }
        | Op::SetToolOptIns { .. } => PhoneFramePolicy::Scope("settings:write"),
        Op::Configure { .. } | Op::Disconnect { .. } => PhoneFramePolicy::LocalUiOnly,
    }
}

/// Checks whether `frame` is authorized for a paired Pen session holding `scopes`.
pub fn phone_frame_allowed_for_scopes<S: AsRef<str>>(frame: &ClientFrame, scopes: &[S]) -> bool {
    match phone_frame_policy(frame) {
        PhoneFramePolicy::SessionControl => true,
        PhoneFramePolicy::Scope(required) => scopes.iter().any(|s| s.as_ref() == required),
        PhoneFramePolicy::Scopes(required) => required
            .iter()
            .all(|scope| scopes.iter().any(|s| s.as_ref() == *scope)),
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
#[path = "phone_scope_tests.rs"]
mod scope_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stall_stop_has_the_same_phone_scope_as_wait() {
        for kind in ["work_stall_wait", "work_stall_stop"] {
            let frame: ClientFrame = serde_json::from_value(json!({
                "type": kind, "reqId": "r", "clientRequestId": "c", "threadId": "t",
                "runId": "run", "lastActivityAt": "2027-01-15T08:00:00.000Z"
            }))
            .unwrap();
            assert!(phone_frame_allowed_for_scopes(
                &frame,
                &["orchestration:operate"]
            ));
            assert!(!phone_frame_allowed_for_scopes(
                &frame,
                &["orchestration:read"]
            ));
        }
    }

    use crate::speech::{
        AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
        SpeechBackendError, SpeechSessionConfig,
    };

    #[test]
    fn phone_hello_serializes_with_exact_wire_rules() {
        let frame = HostFrame::PhoneHello {
            push: None,
            hello: phone_mesh_hello(),
            environment_id: "mac-studio-1".into(),
            label: "Mac Studio".into(),
            phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            trust_level: Some(goat2_contracts::PhoneTrustLevel::Owner),
            scopes: Some(crate::phones::default_owner_scopes()),
        };
        let value = serde_json::to_value(&frame).expect("PhoneHello must serialize");
        assert!(value.get("push").is_none());
        let mut configured = frame.clone();
        if let HostFrame::PhoneHello { push, .. } = &mut configured {
            *push = Some(goat2_contracts::PhonePushTarget {
                base_url: "https://push.example".into(),
                account_id: "account".into(),
            });
        }
        assert_eq!(
            serde_json::to_value(configured).unwrap()["push"],
            json!({
                "baseUrl": "https://push.example", "accountId": "account"
            })
        );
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
        assert_eq!(
            value["hello"]["hostVersion"],
            goat2_host_kit::build_info::version()
        );

        let decoded: HostFrame =
            serde_json::from_value(value).expect("PhoneHello must round-trip cleanly");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn phone_hello_lists_push_only_when_the_host_serves_it() {
        let services = PhoneServices::default();
        for push in [false, true] {
            let caps = phone_hello_for(&services, push, false).capabilities;
            assert_eq!(
                caps.iter().any(|c| c == goat2_contracts::PUSH_CAPABILITY),
                push,
                "{caps:?}"
            );
            let base = phone_mesh_hello_for(&services).capabilities;
            assert_eq!(
                caps.len(),
                base.len() + usize::from(push),
                "nothing else changes"
            );
        }
    }

    #[test]
    fn phone_hello_lists_slack_channel_only_when_the_host_serves_slack() {
        let services = PhoneServices::default();
        for slack in [false, true] {
            let caps = phone_hello_for(&services, false, slack).capabilities;
            assert_eq!(
                caps.iter().any(|c| c == PHONE_CAP_SLACK_CHANNEL),
                slack,
                "{caps:?}"
            );
        }
    }

    /// A paired phone runs the Slack settings ops that carry no token; `configure` (write-only
    /// `xapp-`/`xoxb-` tokens) and `disconnect` stay on this computer for every pairing.
    #[test]
    fn phone_slack_channel_ops_allow_only_the_token_free_ones() {
        let frame = |request: serde_json::Value| -> ClientFrame {
            serde_json::from_value(json!({
                "type": "slack_channel",
                "reqId": "r",
                "clientRequestId": "c",
                "request": request,
            }))
            .unwrap()
        };
        let allowed = [
            (json!({ "op": "get_settings" }), "orchestration:read"),
            (json!({ "op": "list_channels" }), "orchestration:read"),
            (
                json!({ "op": "list_channels", "connectionId": "slack-default" }),
                "orchestration:read",
            ),
            (
                json!({ "op": "test_ping", "connectionId": "slack-default" }),
                "settings:write",
            ),
            (
                json!({ "op": "reconnect", "connectionId": "slack-default" }),
                "settings:write",
            ),
            (
                json!({ "op": "issue_link_code", "connectionId": "slack-default" }),
                "settings:write",
            ),
            (
                json!({ "op": "unlink_user", "connectionId": "slack-default", "slackUserId": "U1" }),
                "settings:write",
            ),
        ];
        for (request, scope) in allowed {
            let frame = frame(request.clone());
            assert!(phone_frame_allowed(&frame), "{request}");
            assert!(
                phone_frame_allowed_for_scopes(&frame, &[scope]),
                "{request}"
            );
            assert!(
                !phone_frame_allowed_for_scopes(&frame, &["memory:read"]),
                "{request} needs {scope}"
            );
        }
        let configure = frame(json!({
            "op": "configure",
            "enabled": true,
            "authMode": "linked",
            "unlinkedRuntimeModeCeiling": "approval-required",
            "channelScope": "all",
            "credentials": {
                "appToken": concat!("xap", "p-1-A0TEST-1234567890-abcdef"),
                "botToken": concat!("xox", "b-1234567890-1234567890123-Secret"),
            },
        }));
        let disconnect = frame(json!({ "op": "disconnect", "connectionId": "slack-default" }));
        let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
        for denied in [&configure, &disconnect] {
            assert_eq!(phone_frame_policy(denied), PhoneFramePolicy::LocalUiOnly);
            assert!(!phone_frame_allowed_for_scopes(denied, &every_scope));
        }
    }

    /// GitHub App sign-in writes this host's forge credentials: never from a phone (forge lane L2).
    #[test]
    fn github_app_sign_in_is_local_ui_only() {
        let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
        for value in [
            json!({"type":"forge_github_app","reqId":"r","clientRequestId":"c","action":"status"}),
            json!({"type":"forge_github_app","reqId":"r","clientRequestId":"c","action":"start","host":"github.com"}),
            json!({"type":"forge_github_app","reqId":"r","clientRequestId":"c","action":"signOut","host":"github.com"}),
        ] {
            let frame: ClientFrame = serde_json::from_value(value).unwrap();
            assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
            assert!(!phone_frame_allowed_for_scopes(&frame, &every_scope));
        }
    }

    #[test]
    fn phone_fleet_update_check_is_local_read_only() {
        let frame = |value| serde_json::from_value::<ClientFrame>(value).unwrap();
        let local = frame(
            json!({"type":"fleet_update_check","reqId":"r","clientRequestId":"c","hosts":["local"]}),
        );
        assert!(phone_frame_allowed_for_scopes(
            &local,
            &["orchestration:read"]
        ));
        for hosts in [json!(["remote"]), json!([]), json!(["local", "remote"])] {
            let denied = frame(
                json!({"type":"fleet_update_check","reqId":"r","clientRequestId":"c","hosts":hosts}),
            );
            assert!(!phone_frame_allowed_for_scopes(
                &denied,
                &["orchestration:read"]
            ));
        }
        let omitted = frame(json!({"type":"fleet_update_check","reqId":"r","clientRequestId":"c"}));
        assert!(!phone_frame_allowed_for_scopes(
            &omitted,
            &["orchestration:read"]
        ));
        let apply = frame(json!({"type":"fleet_update_apply","reqId":"r","clientRequestId":"c"}));
        assert!(!phone_frame_allowed_for_scopes(
            &apply,
            goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES
        ));
    }

    /// Another machine's project list and a remote thread's MCP app request are desktop-only: a phone reaches
    /// every machine itself (1-hop) and never pivots through a host to another. Without `machine` both stay
    /// what they were on the phone.
    #[test]
    fn a_paired_phone_never_reaches_another_machine_s_projects_or_app_views() {
        let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
        let machine = json!({"nodeId": "mbp-hub", "name": "Hub"});
        for local in [
            json!({"type": "subscribe_projects", "subId": "p1"}),
            json!({"type": "mcp_app_request", "reqId": "r", "clientRequestId": "c", "threadId": "t",
                "itemId": "i", "request": {"op": "call_tool", "name": "n", "arguments": {}}}),
        ] {
            let local_frame: ClientFrame = serde_json::from_value(local.clone()).unwrap();
            assert!(
                phone_frame_allowed_for_scopes(&local_frame, &every_scope),
                "{local}"
            );
            let mut remote = local;
            remote["machine"] = machine.clone();
            let remote_frame: ClientFrame = serde_json::from_value(remote.clone()).unwrap();
            assert_eq!(
                phone_frame_policy(&remote_frame),
                PhoneFramePolicy::LocalUiOnly,
                "{remote}"
            );
            assert!(
                !phone_frame_allowed_for_scopes(&remote_frame, &every_scope),
                "{remote}"
            );
        }
    }

    #[test]
    fn a_paired_phone_never_approves_a_worktree_script() {
        let approve: ClientFrame = serde_json::from_value(json!({
            "type": "approve_worktree_script", "reqId": "r", "clientRequestId": "c",
            "threadId": "t", "expectedRunId": "prep-1", "expectedDigest": "a".repeat(64),
        }))
        .unwrap();
        let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
        assert_eq!(phone_frame_policy(&approve), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed_for_scopes(&approve, &every_scope));
        // Nor for a thread on another machine: a desktop forwards it to an owner-trusted peer
        // (ui_thread_control.worktree_scripts/1), a phone never pivots through a host to approve.
        let remote: ClientFrame = serde_json::from_value(json!({
            "type": "approve_worktree_script", "reqId": "r", "clientRequestId": "c",
            "threadId": "t", "machine": {"nodeId": "mbp-hub", "name": "Hub"},
            "expectedRunId": "prep-1", "expectedDigest": "a".repeat(64),
        }))
        .unwrap();
        assert_eq!(phone_frame_policy(&remote), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed_for_scopes(&remote, &every_scope));
    }

    #[test]
    fn artifact_reads_on_this_host_need_orchestration_read_and_everything_else_is_local_ui_only() {
        // ART-UX (owner 2026-12-08): a phone or the owner's hosted web views this host's artifacts.
        let id = "art_00000000000000000000000000000000";
        let shell = json!({"kind":"web","origin":"https://app.trygoat.ai"});
        let reads = [
            json!({"type":"artifact_list"}),
            json!({"type":"artifact_get","artifactId":id}),
            json!({"type":"artifact_read_text","artifactId":id}),
            json!({"type":"artifact_render_open","artifactId":id,"shell":shell}),
        ];
        let frame = |mut sample: serde_json::Value| {
            sample["reqId"] = json!("r");
            sample["clientRequestId"] = json!("c");
            serde_json::from_value::<ClientFrame>(sample).unwrap()
        };
        for sample in reads.clone() {
            let read = frame(sample.clone());
            assert_eq!(
                phone_frame_policy(&read),
                PhoneFramePolicy::Scope("orchestration:read"),
                "{sample}"
            );
            assert!(
                phone_frame_allowed_for_scopes(&read, &["orchestration:read"]),
                "{sample}"
            );
            assert!(
                !phone_frame_allowed_for_scopes(&read, &["memory:read"]),
                "{sample}"
            );
            // Another machine's artifacts: read from that machine itself (1-hop), never through this host.
            let mut remote = sample.clone();
            remote["machine"] = json!({"nodeId":"peer","name":"Peer"});
            assert_eq!(
                phone_frame_policy(&frame(remote)),
                PhoneFramePolicy::LocalUiOnly,
                "{sample}"
            );
        }
        // A pin is a retention write: operate scope on this host, desktop-only for another machine.
        let pin = json!({"type":"artifact_set_pinned","artifactId":id,"version":1,"pinned":true});
        let local_pin = frame(pin.clone());
        assert_eq!(
            phone_frame_policy(&local_pin),
            PhoneFramePolicy::Scope("orchestration:operate")
        );
        assert!(!phone_frame_allowed_for_scopes(
            &local_pin,
            &["orchestration:read"]
        ));
        assert!(phone_frame_allowed_for_scopes(
            &local_pin,
            &["orchestration:operate"]
        ));
        let mut remote_pin = pin;
        remote_pin["machine"] = json!({"nodeId":"peer","name":"Peer"});
        assert_eq!(
            phone_frame_policy(&frame(remote_pin)),
            PhoneFramePolicy::LocalUiOnly
        );
        for sample in [
            json!({"type":"artifact_create","title":"a","kind":"html","text":"a"}),
            json!({"type":"artifact_promote","threadId":"t","path":"a"}),
            json!({"type":"artifact_restore","artifactId":id,"version":1,"expectedVersion":1}),
        ] {
            assert_eq!(
                phone_frame_policy(&frame(sample.clone())),
                PhoneFramePolicy::LocalUiOnly,
                "{sample}"
            );
        }
        let feed: ClientFrame =
            serde_json::from_value(json!({"type":"subscribe_artifacts","subId":"a"})).unwrap();
        assert_eq!(
            phone_frame_policy(&feed),
            PhoneFramePolicy::Scope("orchestration:read")
        );
        let remote_feed: ClientFrame = serde_json::from_value(json!({"type":"subscribe_artifacts","subId":"a","machine":{"nodeId":"peer","name":"Peer"}})).unwrap();
        assert_eq!(
            phone_frame_policy(&remote_feed),
            PhoneFramePolicy::LocalUiOnly
        );
    }

    #[test]
    fn phone_frame_policy_enforces_required_scopes_for_narrowed_pairings() {
        let checkout: ClientFrame = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":"7", "mode":"local"})).unwrap();
        assert!(phone_frame_allowed_for_scopes(
            &checkout,
            &["source-control:write"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &checkout,
            &["orchestration:read"]
        ));
        let with_thread: ClientFrame = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":"7", "mode":"worktree", "threadId":"t"})).unwrap();
        assert!(!phone_frame_allowed_for_scopes(
            &with_thread,
            &["source-control:write"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &with_thread,
            &["orchestration:operate"]
        ));
        assert!(phone_frame_allowed_for_scopes(
            &with_thread,
            &["source-control:write", "orchestration:operate"]
        ));
        for (mode, thread) in [("local", Some("t")), ("worktree", None)] {
            let mut value = json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":"7", "mode":mode});
            if let Some(id) = thread {
                value["threadId"] = id.into();
            }
            let frame: ClientFrame = serde_json::from_value(value).unwrap();
            assert!(phone_frame_allowed_for_scopes(
                &frame,
                &["source-control:write"]
            ));
        }
        for kind in [
            "pull_request_check_log",
            "pull_request_timeline",
            "pull_request_viewed_files",
            "pull_request_diff",
            "pull_request_diff_file_contents",
            "pull_request_linked_threads",
        ] {
            let mut value = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
            if kind == "pull_request_check_log" {
                value["checkUrl"] = "https://github.com/owner/repo/actions/runs/1".into();
            }
            if kind == "pull_request_diff_file_contents" {
                value["changeType"] = "change".into();
                value["oldPath"] = "a".into();
                value["newPath"] = "a".into();
            }
            let frame: ClientFrame = serde_json::from_value(value).unwrap();
            assert!(phone_frame_allowed_for_scopes(
                &frame,
                &["orchestration:read"]
            ));
            assert!(!phone_frame_allowed_for_scopes(
                &frame,
                &["orchestration:operate"]
            ));
        }
        for (kind, input) in [
            ("pull_request_run_action", json!({"action":"close"})),
            ("pull_request_update", json!({"title":"new"})),
            ("pull_request_comment", json!({"body":"hello"})),
            (
                "pull_request_update_comment",
                json!({"commentId":"c","kind":"issue-comment","body":"hello"}),
            ),
            (
                "pull_request_submit_review",
                json!({"verdict":"comment","body":"hello","comments":[]}),
            ),
            (
                "pull_request_reply_thread",
                json!({"threadId":"t","body":"hello"}),
            ),
            (
                "pull_request_set_thread_resolution",
                json!({"threadId":"t","resolved":true}),
            ),
            (
                "pull_request_set_reaction",
                json!({"content":"thumbs-up","reacted":true}),
            ),
            (
                "pull_request_set_file_viewed",
                json!({"path":"src/a", "viewed":true}),
            ),
            (
                "pull_request_request_reviewers",
                json!({"reviewers":[],"requested":true}),
            ),
            (
                "pull_request_set_labels",
                json!({"labels":[],"applied":true}),
            ),
            (
                "pull_request_set_assignees",
                json!({"assignees":["alice"],"assigned":true}),
            ),
            ("pull_request_set_milestone", json!({"milestone":null})),
        ] {
            let frame:ClientFrame=serde_json::from_value(json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":input})).unwrap();
            assert!(
                phone_frame_allowed_for_scopes(&frame, &["source-control:write"]),
                "{kind}"
            );
            assert!(
                !phone_frame_allowed_for_scopes(&frame, &["orchestration:read"]),
                "{kind}"
            );
        }
        for (kind, input) in [
            ("pull_request_reviewer_candidates", Some(json!({}))),
            ("pull_request_label_candidates", Some(json!({}))),
            ("pull_request_milestone_candidates", Some(json!({}))),
            (
                "pull_request_assignee_candidates",
                Some(json!({"query":"alice"})),
            ),
            ("pull_request_capabilities", None),
        ] {
            let mut raw = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
            if let Some(input) = input {
                raw["input"] = input;
            }
            let frame: ClientFrame = serde_json::from_value(raw).unwrap();
            assert!(
                phone_frame_allowed_for_scopes(&frame, &["orchestration:read"]),
                "{kind}"
            );
            assert!(
                !phone_frame_allowed_for_scopes(&frame, &["source-control:write"]),
                "{kind}"
            );
        }
        let pull: ClientFrame = serde_json::from_value(json!({
            "type": "git_pull", "reqId": "pull", "clientRequestId": "pull",
            "cwd": "/repo", "cwdOnlyIntent": "project"
        }))
        .unwrap();
        assert!(!phone_frame_allowed_for_scopes(
            &pull,
            &["orchestration:read", "filesystem:read"]
        ));
        assert!(phone_frame_allowed_for_scopes(
            &pull,
            &["source-control:write"]
        ));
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
        let rebind: ClientFrame = serde_json::from_value(json!({"type":"change_thread_workspace", "reqId":"r3", "clientRequestId":"c3", "threadId":"t", "workspaceStrategy":{"type":"existing_worktree", "worktreePath":"/sibling", "branch":"feature"}})).unwrap();
        assert!(!phone_frame_allowed_for_scopes(
            &rebind,
            &["orchestration:operate"]
        ));
        assert!(phone_frame_allowed_for_scopes(
            &rebind,
            &["source-control:write"]
        ));
        let stop_held: ClientFrame = serde_json::from_value(json!({
            "type": "stop_held_turn",
            "reqId": "r3",
            "clientRequestId": "c3",
            "threadId": "t-1",
            "nativeTurnId": "turn-1"
        }))
        .unwrap();

        let read_only = ["orchestration:read"];
        assert!(phone_frame_allowed_for_scopes(&cards, &read_only));
        assert!(phone_frame_allowed_for_scopes(&pong, &read_only));
        assert!(!phone_frame_allowed_for_scopes(&browse, &read_only));
        assert!(!phone_frame_allowed_for_scopes(&rescan, &read_only));
        assert!(!phone_frame_allowed_for_scopes(&stop_held, &read_only));

        let with_operate = ["orchestration:read", "orchestration:operate"];
        assert!(phone_frame_allowed_for_scopes(&stop_held, &with_operate));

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
            json!({"type": "set_push", "coalesceMs": 300}),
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
            json!({"type": "pull_request_search", "reqId": "r31", "clientRequestId": "c31", "cwd": "/repo", "relation": "involved", "state": "open", "limit": 20}),
            json!({"type":"git_create_branch", "reqId":"create", "clientRequestId":"create", "cwd":"/tmp", "branch":"feature"}),
            json!({"type":"git_checkout_branch", "reqId":"checkout", "clientRequestId":"checkout", "cwd":"/tmp", "branch":"main"}),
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

    #[test]
    fn mobile_live_view_switch_gates_capabilities_and_preview_frame_scopes() {
        let services = PhoneServices::default();
        let off = phone_mesh_hello_for_live_view(&services, false);
        assert!(!off.capabilities.contains(&"preview_frames".to_owned()));
        assert!(
            !off.capabilities
                .contains(&"browser_preview_frames".to_owned())
        );
        assert!(!off.capabilities.contains(&"live_view_control".to_owned()));
        assert!(
            !off.capabilities
                .contains(&"desktop_live_view_control".to_owned())
        );

        let on = phone_mesh_hello_for_live_view(&services, true);
        assert!(on.capabilities.contains(&"preview_frames".to_owned()));
        assert!(
            on.capabilities
                .contains(&"browser_preview_frames".to_owned())
        );
        assert!(on.capabilities.contains(&"live_view_control".to_owned()));
        assert!(
            on.capabilities
                .contains(&"desktop_live_view_control".to_owned())
        );

        let browser_sub: ClientFrame = serde_json::from_value(json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-b-1",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1",
            "maxWidth": 720,
            "frameIntervalMs": 250
        }))
        .expect("decode browser subscribe_preview_frames");
        assert!(phone_frame_allowed_for_scopes(
            &browser_sub,
            &["orchestration:read"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &browser_sub,
            &["source-control:write"]
        ));

        for op_frame_json in [
            json!({
                "type": "live_view_take_control",
                "reqId": "r-1",
                "clientRequestId": "c-1",
                "threadId": "t-1",
                "surface": "browser",
                "tabId": "tab-1"
            }),
            json!({
                "type": "live_view_release_control",
                "reqId": "r-2",
                "clientRequestId": "c-2",
                "threadId": "t-1",
                "surface": "browser",
                "tabId": "tab-1"
            }),
            json!({
                "type": "live_view_input",
                "reqId": "r-3",
                "threadId": "t-1",
                "surface": "browser",
                "tabId": "tab-1",
                "event": { "type": "probe", "x": 10, "y": 20 }
            }),
        ] {
            let op_frame: ClientFrame =
                serde_json::from_value(op_frame_json).expect("decode live_view op");
            assert!(phone_frame_allowed_for_scopes(
                &op_frame,
                &["orchestration:operate"]
            ));
            assert!(!phone_frame_allowed_for_scopes(
                &op_frame,
                &["orchestration:read"]
            ));
        }
    }

    #[tokio::test]
    async fn phone_speech_upgrade_enforces_ws_concurrency_cap_and_duplicate_conflict() {
        use axum::http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};

        struct DummySpeechBackend;

        #[async_trait::async_trait]
        impl SpeechBackend for DummySpeechBackend {
            async fn transcribe_chunk(
                &self,
                _session_id: &str,
                _config: &SpeechSessionConfig,
                _pcm16: &[u8],
                _accelerator: &ActiveAccelerator,
            ) -> Result<Option<String>, SpeechBackendError> {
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

            async fn cancel_session(&self, _session_id: &str) {}
        }

        struct DummyWsHost {
            store: Arc<dyn crate::store::ThreadStore>,
            cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
            thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
        }

        #[async_trait::async_trait]
        impl WsHost for DummyWsHost {
            fn ui_token(&self) -> String {
                "tok".into()
            }
            fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
                self.store.clone()
            }
            fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
                Vec::new()
            }
            fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
                self.cards_tx.subscribe()
            }
            fn watch_thread(
                &self,
                _id: &goat2_contracts::ThreadId,
            ) -> (
                tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
                Vec<crate::api::StreamingItem>,
            ) {
                (self.thread_tx.subscribe(), Vec::new())
            }
            fn live_streams(
                &self,
                _id: &goat2_contracts::ThreadId,
                _streams: &[u64],
            ) -> std::collections::HashSet<u64> {
                std::collections::HashSet::new()
            }
            fn running_items(
                &self,
                _id: &goat2_contracts::ThreadId,
            ) -> Vec<Arc<goat2_contracts::TurnItem>> {
                Vec::new()
            }
            fn item_is_running(
                &self,
                _id: &goat2_contracts::ThreadId,
                _item: &Arc<goat2_contracts::TurnItem>,
            ) -> bool {
                false
            }
            async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
                Err(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    "unused",
                ))
            }
        }

        let phones = Arc::new(Phones::in_memory());
        let invite = "0Fh_z1uKAGoODu_-";
        let noise_pub = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
        phones.live_invite_for_test(invite);
        let (pairing_id, _) = phones
            .start_pairing(
                invite,
                noise_pub,
                "123456".into(),
                "TestPhone".into(),
                "ios".into(),
                None,
            )
            .unwrap();
        phones.answer(&pairing_id, true).await.unwrap();
        let paired_id = phones.rows()[0].id.clone();
        let client = Arc::new(ServiceClient {
            id: paired_id,
            noise_pub: noise_pub.to_owned(),
            account_verified: false,
        });

        let tmp = tempfile::tempdir().unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
            crate::store::LaneAStore::open_unsynced(tmp.path())
                .unwrap()
                .0,
        );
        let (cards_tx, _) = tokio::sync::broadcast::channel(4);
        let (thread_tx, _) = tokio::sync::broadcast::channel(4);
        let speech = SpeechService::with_components(
            tmp.path().to_path_buf(),
            "tok".into(),
            Arc::new(DummySpeechBackend),
            AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
        );

        let host: Arc<dyn WsHost> = Arc::new(DummyWsHost {
            store,
            cards_tx,
            thread_tx,
        });
        let gate = PhoneGate::new();
        let services = PhoneServices {
            speech: Some(speech.clone()),
            ..PhoneServices::default()
        };
        let router = phone_router_with_services(host, phones, gate, WsOptions::default(), services)
            .layer(axum::middleware::from_fn(
                move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                    let client = client.clone();
                    async move {
                        req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                        next.run(req).await
                    }
                },
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let http = reqwest::Client::new();
        let ws_upgrade = |sid: &str| {
            let url = format!("http://{addr}/ws/speech/{sid}");
            http.get(url)
                .header(CONNECTION, "Upgrade")
                .header(UPGRADE, "websocket")
                .header(SEC_WEBSOCKET_VERSION, "13")
                .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                .send()
        };

        // Fill all SPEECH_WS_MAX_CONCURRENT (4) permits.
        let mut guards = Vec::new();
        for idx in 0..crate::speech::SPEECH_WS_MAX_CONCURRENT {
            let g = speech
                .try_register_ws_session(format!("ws-active-{idx}"))
                .expect("acquire ws session permit");
            guards.push(g);
        }

        // Duplicate session_id must return 409 CONFLICT.
        let dup_resp = ws_upgrade("ws-active-0").await.unwrap();
        assert_eq!(dup_resp.status(), reqwest::StatusCode::CONFLICT);
        assert_eq!(
            dup_resp.text().await.unwrap(),
            "speech session_id is already active"
        );

        // Distinct 5th session_id while all permits are held must return 429 TOO_MANY_REQUESTS + speech_busy.
        let busy_resp = ws_upgrade("ws-overflow-5").await.unwrap();
        assert_eq!(
            busy_resp.status(),
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            "phone_speech_upgrade must enforce SPEECH_WS_MAX_CONCURRENT with 429"
        );
        let busy_body = busy_resp.text().await.unwrap();
        assert!(
            busy_body.contains("speech_busy"),
            "expected speech_busy in 429 response body, got: {busy_body}"
        );

        // Releasing one permit must allow a new phone WS session to upgrade (101 Switching Protocols).
        guards.pop();
        let (mut ws_stream, upgrade_resp) =
            tokio_tungstenite::connect_async(format!("ws://{addr}/ws/speech/ws-after-release"))
                .await
                .expect("WS upgrade should succeed once a permit is released");
        assert_eq!(
            upgrade_resp.status(),
            axum::http::StatusCode::SWITCHING_PROTOCOLS
        );
        let _ = ws_stream.close(None).await;

        drop(guards);
        srv.abort();
    }

    #[tokio::test]
    async fn account_verified_client_admitted_on_ws_while_unlisted_unverified_returns_403() {
        use axum::http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
        use futures_util::StreamExt as _;

        struct AccountWsHost {
            store: Arc<dyn crate::store::ThreadStore>,
            cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
            thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
        }

        #[async_trait::async_trait]
        impl WsHost for AccountWsHost {
            fn ui_token(&self) -> String {
                "tok".into()
            }
            fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
                Some(goat2_contracts::MachineRef {
                    node_id: "bta2tvttcvlybk73uxfzckcji4".into(),
                    name: "mbp-hub".into(),
                })
            }
            fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
                self.store.clone()
            }
            fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
                Vec::new()
            }
            fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
                self.cards_tx.subscribe()
            }
            fn watch_thread(
                &self,
                _id: &goat2_contracts::ThreadId,
            ) -> (
                tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
                Vec<crate::api::StreamingItem>,
            ) {
                (self.thread_tx.subscribe(), Vec::new())
            }
            fn live_streams(
                &self,
                _id: &goat2_contracts::ThreadId,
                _streams: &[u64],
            ) -> std::collections::HashSet<u64> {
                std::collections::HashSet::new()
            }
            fn running_items(
                &self,
                _id: &goat2_contracts::ThreadId,
            ) -> Vec<Arc<goat2_contracts::TurnItem>> {
                Vec::new()
            }
            fn item_is_running(
                &self,
                _id: &goat2_contracts::ThreadId,
                _item: &Arc<goat2_contracts::TurnItem>,
            ) -> bool {
                false
            }
            async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
                Err(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    "unused",
                ))
            }
        }

        let phones = Arc::new(Phones::in_memory());
        let tmp = tempfile::tempdir().unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
            crate::store::LaneAStore::open_unsynced(tmp.path())
                .unwrap()
                .0,
        );
        let (cards_tx, _) = tokio::sync::broadcast::channel(4);
        let (thread_tx, _) = tokio::sync::broadcast::channel(4);
        let host: Arc<dyn WsHost> = Arc::new(AccountWsHost {
            store,
            cards_tx,
            thread_tx,
        });
        let gate = PhoneGate::new();

        // 1. Unlisted client with account_verified=false is rejected with 403 Forbidden.
        let unlisted = Arc::new(ServiceClient {
            id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            noise_pub: "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI".into(),
            account_verified: false,
        });
        assert!(!still_active(&gate.subscribe(), &phones, &unlisted));
        let unlisted_router = phone_router(
            host.clone(),
            phones.clone(),
            gate.clone(),
            WsOptions::default(),
        )
        .layer(axum::middleware::from_fn({
            let client = unlisted.clone();
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let client = client.clone();
                async move {
                    req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                    next.run(req).await
                }
            }
        }));
        let unlisted_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unlisted_addr = unlisted_listener.local_addr().unwrap();
        let unlisted_srv = tokio::spawn(async move {
            let _ = axum::serve(unlisted_listener, unlisted_router).await;
        });
        let resp = reqwest::Client::new()
            .get(format!("http://{unlisted_addr}/ws"))
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);
        unlisted_srv.abort();

        // 2. Same-account verified browser client (unlisted in Phones) is admitted on /ws with Owner scopes.
        let verified = Arc::new(ServiceClient {
            id: "web-acct:0123456789abcdef".into(),
            noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
            account_verified: true,
        });
        assert!(still_active(&gate.subscribe(), &phones, &verified));
        let session = PhoneSession {
            client: verified.clone(),
            phones: phones.clone(),
            membership: phones.watch_membership(),
            gate: gate.subscribe(),
            mobile_live_view: MobileLiveView::Off,
            _guard: None,
        };
        assert!(session.is_still_active());
        let allowed_frame: ClientFrame =
            serde_json::from_value(json!({ "type": "subscribe_cards", "subId": "c1" })).unwrap();
        let denied_frame: ClientFrame = serde_json::from_value(json!({
            "type": "create_phone_invite",
            "reqId": "r1",
            "clientRequestId": "c1"
        }))
        .unwrap();
        assert!(session.frame_allowed(&allowed_frame));
        assert!(!session.frame_allowed(&denied_frame));

        let verified_router = phone_router(host, phones, gate, WsOptions::default()).layer(
            axum::middleware::from_fn({
                let client = verified.clone();
                move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                    let client = client.clone();
                    async move {
                        req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                        next.run(req).await
                    }
                }
            }),
        );
        let verified_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let verified_addr = verified_listener.local_addr().unwrap();
        let verified_srv = tokio::spawn(async move {
            let _ = axum::serve(verified_listener, verified_router).await;
        });

        let (mut ws_stream, upgrade_resp) =
            tokio_tungstenite::connect_async(format!("ws://{verified_addr}/ws"))
                .await
                .expect("account_verified client must be admitted on /ws");
        assert_eq!(
            upgrade_resp.status(),
            axum::http::StatusCode::SWITCHING_PROTOCOLS
        );
        let first = ws_stream
            .next()
            .await
            .expect("expected PhoneHello frame")
            .expect("valid ws frame");
        let text = first.into_text().expect("text PhoneHello");
        let hello: HostFrame = serde_json::from_str(&text).expect("decode PhoneHello");
        match hello {
            HostFrame::PhoneHello {
                phone_id,
                trust_level,
                scopes,
                ..
            } => {
                assert_eq!(phone_id.len(), 26);
                assert!(
                    phone_id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)),
                    "phone_id must satisfy ^[a-z2-7]{{26}}$, got {phone_id}"
                );
                assert_eq!(trust_level, Some(goat2_contracts::PhoneTrustLevel::Owner));
                assert_eq!(scopes, Some(crate::phones::default_owner_scopes()));
            }
            other => panic!("expected PhoneHello, got {other:?}"),
        }
        let _ = ws_stream.close(None).await;
        verified_srv.abort();
    }
}

#[cfg(test)]
mod mobile_live_view_mode_tests {
    use super::*;
    use serde_json::json;

    fn frame(value: serde_json::Value) -> ClientFrame {
        serde_json::from_value(value).expect("decode frame")
    }

    #[test]
    fn switch_values_parse_with_browser_view_default_and_fail_closed() {
        assert_eq!(MobileLiveView::parse(None), MobileLiveView::BrowserView);
        assert_eq!(MobileLiveView::parse(Some("")), MobileLiveView::BrowserView);
        assert_eq!(
            MobileLiveView::parse(Some("browser")),
            MobileLiveView::BrowserView
        );
        for on in ["1", "true", "YES", " on ", "full"] {
            assert_eq!(
                MobileLiveView::parse(Some(on)),
                MobileLiveView::Full,
                "{on}"
            );
        }
        for off in ["0", "false", "no", "off", "maybe"] {
            assert_eq!(
                MobileLiveView::parse(Some(off)),
                MobileLiveView::Off,
                "{off}"
            );
        }
    }

    #[test]
    fn default_mode_lets_phones_watch_browser_tabs_only() {
        let services = PhoneServices::default();
        let caps = phone_mesh_hello_for_mode(&services, MobileLiveView::BrowserView).capabilities;
        assert!(caps.contains(&"browser_preview_frames".to_owned()));
        for absent in [
            "preview_frames",
            "live_view_control",
            "desktop_live_view_control",
        ] {
            assert!(!caps.contains(&absent.to_owned()), "{absent}");
        }
        let browser = frame(
            json!({"type": "subscribe_preview_frames", "subId": "s1", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
        );
        let desktop = frame(
            json!({"type": "subscribe_preview_frames", "subId": "s2", "threadId": "t-1", "surface": "desktop"}),
        );
        let unspecified =
            frame(json!({"type": "subscribe_preview_frames", "subId": "s3", "threadId": "t-1"}));
        let take = frame(
            json!({"type": "live_view_take_control", "reqId": "r1", "clientRequestId": "c1", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
        );
        let mode = MobileLiveView::BrowserView;
        assert!(mode.admits(&browser));
        assert!(!mode.admits(&desktop));
        assert!(
            !mode.admits(&unspecified),
            "an unspecified surface means desktop"
        );
        assert!(!mode.admits(&take));
        assert!(MobileLiveView::Full.admits(&desktop) && MobileLiveView::Full.admits(&take));
        assert!(!MobileLiveView::Off.admits(&browser));
        assert!(
            phone_mesh_hello_for_mode(&services, MobileLiveView::Off)
                .capabilities
                .iter()
                .all(|cap| !cap.contains("preview") && !cap.contains("live_view"))
        );

        // Paired phones (account_verified=false) are ALWAYS refused live_view_navigate (Rule 6),
        // even under MobileLiveView::Full.
        let nav = frame(json!({
            "type": "live_view_navigate",
            "reqId": "r-nav",
            "clientRequestId": "c-nav",
            "threadId": "t-1",
            "url": "https://example.com"
        }));
        let take_desktop = frame(json!({
            "type": "live_view_take_control",
            "reqId": "r-d",
            "clientRequestId": "c-d",
            "threadId": "t-1",
            "surface": "desktop"
        }));
        assert!(!MobileLiveView::Full.admits(&nav));
        assert!(!MobileLiveView::Full.admits_for_client(&nav, false));
        assert!(!MobileLiveView::BrowserView.admits_for_client(&take, false));

        // Account-verified hosted web under BrowserView is admitted for browser control & navigate,
        // NOT desktop CUA, and Off still blocks everything.
        assert!(MobileLiveView::BrowserView.admits_for_client(&nav, true));
        assert!(MobileLiveView::BrowserView.admits_for_client(&take, true));
        assert!(!MobileLiveView::BrowserView.admits_for_client(&take_desktop, true));
        assert!(!MobileLiveView::Off.admits_for_client(&nav, true));
        assert!(!MobileLiveView::Off.admits_for_client(&take, true));
    }

    #[test]
    fn account_join_answer_is_strictly_local_ui_only() {
        let approve = frame(json!({
            "type": "account_join_answer",
            "reqId": "r-acct-1",
            "clientRequestId": "c-acct-1",
            "id": "8D65 E213",
            "accept": true
        }));
        let deny = frame(json!({
            "type": "account_join_answer",
            "reqId": "r-acct-2",
            "clientRequestId": "c-acct-2",
            "id": "8D65 E213",
            "accept": false
        }));
        assert_eq!(phone_frame_policy(&approve), PhoneFramePolicy::LocalUiOnly);
        assert_eq!(phone_frame_policy(&deny), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed(&approve));
        assert!(!phone_frame_allowed(&deny));
    }

    #[test]
    fn phone_update_settings_allows_only_notification_fields_under_settings_write() {
        let notif_only = frame(json!({
            "type": "update_settings",
            "reqId": "r-n1",
            "clientRequestId": "c-n1",
            "notifications": {
                "turnCompleteMode": "long_only",
                "phoneOnlyWhenAway": true,
                "awayAfterSecs": 45,
                "heldEscalationSecs": 30,
                "muteExemptNeedsYou": true
            }
        }));
        assert_eq!(
            phone_frame_policy(&notif_only),
            PhoneFramePolicy::Scope("settings:write")
        );

        let bot_alerts_only = frame(json!({
            "type": "update_settings",
            "reqId": "r-n2",
            "clientRequestId": "c-n2",
            "goatBotAlerts": "needs_you"
        }));
        assert_eq!(
            phone_frame_policy(&bot_alerts_only),
            PhoneFramePolicy::Scope("settings:write")
        );

        // Empty frame, remote machine target, and mixed frames stay LocalUiOnly.
        for blocked in [
            json!({"type": "update_settings", "reqId": "r-e", "clientRequestId": "c-e"}),
            json!({
                "type": "update_settings",
                "reqId": "r-m",
                "clientRequestId": "c-m",
                "notifications": {"turnCompleteMode": "off"},
                "machine": {"nodeId": "node-1", "name": "Mac Studio"}
            }),
            json!({
                "type": "update_settings",
                "reqId": "r-cua",
                "clientRequestId": "c-cua",
                "notifications": {"turnCompleteMode": "off"},
                "computerUseEnabled": false
            }),
            json!({
                "type": "update_settings",
                "reqId": "r-rla",
                "clientRequestId": "c-rla",
                "notifications": {"turnCompleteMode": "off"},
                "remoteLiveAccess": {"desktop": "off"}
            }),
            json!({
                "type": "update_settings",
                "reqId": "r-po",
                "clientRequestId": "c-po",
                "notifications": {"turnCompleteMode": "off"},
                "providerOrder": ["codex"]
            }),
        ] {
            assert_eq!(
                phone_frame_policy(&frame(blocked.clone())),
                PhoneFramePolicy::LocalUiOnly,
                "must deny {blocked}"
            );
        }

        let presence = frame(json!({
            "type": "set_client_presence",
            "seq": 1,
            "deviceKind": "mobile",
            "focused": true,
            "visible": true,
            "voiceActive": false,
            "bannersDeliverable": true
        }));
        assert_eq!(
            phone_frame_policy(&presence),
            PhoneFramePolicy::SessionControl
        );
    }
}
