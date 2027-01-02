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

use std::path::Path as FsPath;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use base64::Engine as _;
use futures_util::SinkExt;
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, HostFrame, MeshHello, PhoneTrustLevel,
};
use goat2_host_mesh::temp_web_sessions::TemporaryWebSessions;
use goat2_mesh::pen::ServiceClient;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;
#[cfg(test)]
use {
    goat2_host_mesh::temp_web_sessions::TempWebAdmission, goat2_mesh::pen::ServiceTempWeb,
    tokio::sync::mpsc,
};

use crate::api::WsHost;
use crate::assets::AssetService;
use crate::assets::uploads::AttachmentUploads;
use crate::phones::Phones;
use crate::speech::realtime::{self, byok_http, v2 as live_v2};
use crate::speech::{SPEECH_WS_PATH, SpeechService, SpeechSessionConfig};
use crate::ws::{FleetCache, InboxWires, Tx, WsOptions, error, send};

mod auth;
mod connection;
mod session;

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

pub(crate) use auth::VerifiedOwnerPhone;
pub(super) use auth::{PhoneAddr, PhoneAuth};
pub use auth::{PhoneDeliveryClient, PhoneGate, accept_phone_delivery, accept_temp_web_delivery};
use auth::{
    client_admitted, delivery_session_grant, forbid_temporary_web, require_operate_for_artifact_ai,
    require_owner_phone_account_access, require_paired_phone, require_phone_operate_scope,
    require_phone_read_scope, require_phone_speech_scope, temporary_web_read_only_http,
};
#[cfg(test)]
use auth::{now_unix_ms, still_active};
use connection::{AbortOnDrop, upgrade};
pub use connection::{serve_phones, serve_phones_and_temp_web};
pub use live_view::*;
use live_voice::*;
pub use policy::*;
pub(super) use session::PhoneSession;
#[cfg(test)]
pub(super) use session::SealTarget;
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

fn build_speech_routes(auth: PhoneAuth) -> Router<PhoneApp> {
    let transcribe = Router::new()
        .route(PHONE_VOICE_TRANSCRIBE_PATH, post(phone_voice_transcribe))
        .layer(DefaultBodyLimit::max(VOICE_TRANSCRIBE_MAX_BODY_BYTES));
    let no_store_providers = Router::new()
        .route(
            byok_http::LIVE_VOICE_PROVIDERS_PATH,
            get(phone_live_providers),
        )
        .route(
            byok_http::LIVE_VOICE_PROVIDER_VOICES_PATH,
            get(phone_live_provider_voices),
        )
        .layer(map_response(|mut response: Response| async move {
            crate::account_http::attach_no_store_headers(&mut response);
            response
        }));
    // Speech runs on the pairing's live scopes before any handler reads the body or opens a session.
    Router::new()
        .route(SPEECH_WS_PATH, get(phone_speech_upgrade))
        .route(PHONE_VOICE_PREWARM_PATH, post(phone_voice_prewarm))
        .route(
            realtime::LIVE_VOICE_CAPABILITIES_PATH,
            get(phone_live_capabilities),
        )
        .route(
            realtime::LIVE_VOICE_SESSIONS_PATH,
            post(phone_live_start_session),
        )
        .route(
            realtime::LIVE_VOICE_BARGE_IN_PATH,
            post(phone_live_barge_in),
        )
        .route(
            realtime::LIVE_VOICE_STOP_PATH,
            post(phone_live_stop_session),
        )
        .route(realtime::LIVE_VOICE_WS_PATH, get(phone_live_ws_upgrade))
        .route(live_v2::CAPABILITIES_PATH, get(phone_live_v2_capabilities))
        .route(live_v2::SESSIONS_PATH, post(phone_live_v2_start))
        .route(live_v2::WS_PATH, get(phone_live_v2_upgrade))
        .route(
            byok_http::LIVE_VOICE_SETTINGS_PATH,
            put(phone_live_put_settings),
        )
        .route(
            byok_http::LIVE_VOICE_PROVIDER_KEY_PATH,
            put(phone_live_put_provider_key).delete(phone_live_delete_provider_key),
        )
        .route(byok_http::LIVE_VOICE_TTS_PATH, post(phone_live_tts))
        .merge(no_store_providers)
        .merge(transcribe)
        .route_layer(from_fn_with_state(auth, require_phone_speech_scope))
}

fn build_owner_account_routes(
    host: &Arc<dyn WsHost>,
    auth: &PhoneAuth,
    host_data_dir: Option<&FsPath>,
    account_data_dir: Option<&FsPath>,
    account_router: Option<Router>,
    host_bound_port: Option<u16>,
) -> Option<Router> {
    let connectors = host_data_dir.map(|dir| {
        crate::connectors_http::phone_router_with_bound_port(
            Arc::clone(host),
            dir.to_path_buf(),
            host_bound_port,
        )
        .merge(crate::google_disconnect_http::phone_router(Arc::clone(
            host,
        )))
    });
    let account = account_router.or_else(|| {
        account_data_dir.map(|dir| {
            crate::account_http::phone_account_router(dir.to_path_buf(), Some(Arc::clone(host)))
        })
    });
    let merged = match (connectors, account) {
        (Some(c), Some(a)) => Some(c.merge(a)),
        (Some(r), None) | (None, Some(r)) => Some(r),
        (None, None) => None,
    };
    merged.map(|routes| {
        routes.route_layer(from_fn_with_state(
            auth.clone(),
            require_owner_phone_account_access,
        ))
    })
}

/// Same as [phone_router_with_services] with an explicit [MobileLiveView] mode.
pub fn phone_router_with_services_and_mode(
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
    mut services: PhoneServices,
    mobile_live_view: MobileLiveView,
) -> Router {
    let account_data_dir = services.account_data_dir.take();
    let temp_web = services.temp_web_sessions.take().unwrap_or_else(|| {
        account_data_dir
            .as_deref()
            .map(crate::account_http::shared_temp_web_sessions_for_data_dir)
            .unwrap_or_else(TemporaryWebSessions::in_memory)
    });
    let auth = PhoneAuth {
        phones: Arc::clone(&phones),
        temp_web: Arc::clone(&temp_web),
        gate: gate.clone(),
    };
    let assets_router = services
        .assets
        .as_ref()
        .map(|assets| crate::assets::router(Arc::clone(assets)));
    // Uploads are write operations: strictly forbidden on read-only TemporaryWeb sessions.
    let uploads_router = services.uploads.as_ref().map(|uploads| {
        crate::assets::upload_router(Arc::clone(uploads)).route_layer(from_fn(forbid_temporary_web))
    });
    // Artifacts are read-only (GET/HEAD only) for TemporaryWeb sessions.
    let artifacts_router = services.artifacts.take().map(|r| {
        r.route_layer(from_fn_with_state(
            auth.clone(),
            require_operate_for_artifact_ai,
        ))
        .route_layer(from_fn(temporary_web_read_only_http))
    });
    let host_data_dir = account_data_dir
        .clone()
        .or_else(|| host.files_internal_dir());
    let host_bound_port = services.host_bound_port.or_else(|| {
        host_data_dir
            .as_deref()
            .and_then(|dir| live_host_bound_port(dir, &host.ui_token()))
    });
    let owner_account_routes = build_owner_account_routes(
        &host,
        &auth,
        host_data_dir.as_deref(),
        account_data_dir.as_deref(),
        services.account_router.take(),
        host_bound_port,
    );
    let (media_gen_read_routes, media_gen_write_routes) =
        match (services.assets.as_ref(), account_data_dir) {
            (Some(assets), Some(data_dir)) => {
                let read = crate::media_gen_http::phone_read_router(
                    Arc::clone(&host),
                    Arc::clone(assets),
                    data_dir.clone(),
                )
                .merge(crate::theme_studio_http::phone_read_router(Arc::clone(
                    &host,
                )))
                .merge(crate::bot_avatar_http::phone_read_router(
                    Arc::clone(&host),
                    data_dir.clone(),
                ))
                .route_layer(from_fn_with_state(auth.clone(), require_phone_read_scope));
                let write = crate::media_gen_http::phone_write_router(
                    Arc::clone(&host),
                    Arc::clone(assets),
                    data_dir.clone(),
                )
                .merge(crate::bot_avatar_http::phone_write_router(
                    Arc::clone(&host),
                    data_dir,
                ))
                .route_layer(from_fn_with_state(
                    auth.clone(),
                    require_phone_operate_scope,
                ));
                (Some(read), Some(write))
            }
            _ => (None, None),
        };
    let device_preview_routes = device_preview::router(
        Arc::clone(&host),
        auth.clone(),
        host_data_dir,
        host_bound_port,
    );
    let android_bridge_routes = services
        .devices
        .take()
        .map(|devices| android_bridge::router(auth.clone(), Some(devices)));
    let speech_routes = build_speech_routes(auth.clone());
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
    let mut router = Router::new()
        .route(PHONE_WS_PATH, get(upgrade))
        .merge(speech_routes)
        .with_state(app)
        .merge(device_preview_routes);
    for optional in [
        android_bridge_routes,
        media_gen_read_routes,
        media_gen_write_routes,
        assets_router,
        uploads_router,
        artifacts_router,
        owner_account_routes,
    ]
    .into_iter()
    .flatten()
    {
        router = router.merge(optional);
    }
    router.layer(from_fn_with_state(auth, require_paired_phone))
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
