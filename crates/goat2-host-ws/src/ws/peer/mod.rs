//! The peer router: what another machine of this mesh reaches over the Pen 2 service stream
//! `goat2`. A separate axum Router on the same host state, never mounted on the UI listener and fed
//! only Pen-delivered streams ([serve_peers]); the caller is the Pen node the delivery proved,
//! never a bearer token. Card streams force `includeRemote` off so cards never travel two hops,
//! and every stream shares the host's queue cap, frame cap, and listener caps. Authorization is
//! enforced fail-closed in [PeerAccess::peer_may] by member role ([PeerRole]) and explicit member
//! revocation; any member leaving the mesh, losing its role capability, or being revoked has its
//! affected open streams closed immediately. Local cordon/drain state
//! ([goat2_fleet::admission::DrainState]) is reported authoritatively on `/mesh/host_status` and
//! enforced fail-closed on new placements (`handle_remote_launch`), while keeping open `/mesh/rpc`
//! streams alive so in-flight runs and receipt replays complete cleanly.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, Request, State, WebSocketUpgrade};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame};
use tokio::sync::{mpsc, watch};

use super::{AFTER_CARDS_SENT, Tx, WsHost, WsOptions, cards, error, send};

pub mod compression;
mod feeds;
mod mux;
mod panel;
mod panel_stream;
mod preview_viewers;
mod rpc;
mod thread;

pub use crate::ws::prompt_suggestion::MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS;
use feeds::*;
use mux::*;
use panel::*;
use panel_stream::*;
use preview_viewers::*;
use rpc::*;
pub(crate) use rpc::{
    PEER_RPC_WRITE_TIMEOUT, close_peer_socket_bounded, write_peer_frame_bounded,
    write_peer_pong_bounded, write_peer_text_bounded,
};
use thread::*;
pub use thread::{MESH_CAP_UI_THREAD_FIND, MESH_CAP_UI_THREAD_HISTORY_BACKFILL, thread_hello};

// Protocol constants, wire types, peer identity and roles, and the peer stream type live in
// goat2-host-peer (PART_HOT Wave 0b); this path keeps resolving them.
pub use goat2_host_peer::peer::*;
// The peer gate (`PeerAccess` and its `DrainSource` port) and this host's default `mesh_hello` live
// in goat2-host-peer too (PART_HOT Wave 2 W2-boot).
pub use goat2_host_peer::access::{DrainSource, PeerAccess};
pub use goat2_host_peer::hello::this_hello;

/// Builds `mesh_hello` for `host`: this host's capabilities plus the bot model policy one when
/// the host serves it.
pub fn hello_for_host(host: &dyn WsHost) -> goat2_contracts::MeshHello {
    let mut hello = this_hello();
    if host.bot_model_policy() {
        hello
            .capabilities
            .push(goat2_contracts::BOT_MODEL_POLICY_CAPABILITY.to_owned());
    }
    // Advertised only by a host that enforces remote live access on every remote live path.
    if host.live_access().is_some() {
        hello
            .capabilities
            .push(goat2_contracts::LIVE_ACCESS_CAPABILITY.to_owned());
        // Remote Phone Use is served only under the same enforcement (S6 / 6C-3).
        hello
            .capabilities
            .push(goat2_contracts::remote_phone::REMOTE_PHONE_CAPABILITY.to_owned());
    }
    // Advertised only by a host with a desktop engine that enforces remoteLiveAccess.desktop on it.
    if crate::ws::remote_app::serves_remote_app(host) {
        hello
            .capabilities
            .push(goat2_contracts::REMOTE_APP_CAPABILITY.to_owned());
    }
    if host.connectors_service().is_some() {
        hello
            .capabilities
            .push(MESH_CAP_REMOTE_MCP_PROXY.to_owned());
    }
    hello
}

// `build_peer_host_status` and `build_peer_host_status_with_telemetry` live in goat2-host-ports (PART_HOT Wave 2
// W2-ports): the peer router and the MCP host status both build the snapshot with them.
pub use goat2_host_ports::ws::peer::{
    build_peer_host_status, build_peer_host_status_with_telemetry,
};

/// A proved Pen delivery as a peer stream, or None (dropped: the connection closes) when this
/// caller has no peer capability (phone, revoked, self, or non-member). The listener already
/// proved it and holds its place.
pub fn accept_delivery(
    access: &PeerAccess,
    delivery: goat2_mesh::pen::Delivery,
) -> Option<(PeerIo, Peer)> {
    // a phone's or a pairing's delivery never reaches the peer router (it serves members only)
    let Some(caller) = delivery.identity.caller() else {
        tracing::info!("peer stream refused: not a member delivery");
        return None;
    };
    if !access.peer_has_any_capability(&caller.node_id) {
        tracing::info!(
            node = %caller.node_id,
            "peer stream refused: caller has no peer capability"
        );
        return None;
    }
    let peer = Peer {
        node_id: caller.node_id.clone(),
        name: caller.name.clone(),
    };
    tracing::info!(node = %peer.node_id, "peer stream accepted");
    Some((delivered_peer_io(delivery), peer))
}

/// Peer streams as an axum listener: each accepted stream comes with the peer Pen proved.
struct PeerListener {
    rx: mpsc::Receiver<(PeerIo, Peer)>,
}

#[derive(Debug, Clone)]
struct PeerAddr(Arc<Peer>);

#[derive(Clone)]
struct PeerConnection {
    addr: PeerAddr,
    delivery: Option<Arc<goat2_mesh::pen::ServiceIdentity>>,
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PeerListener>>
    for PeerConnection
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PeerListener>) -> Self {
        Self {
            addr: stream.remote_addr().clone(),
            delivery: peer_delivery(stream.io()),
        }
    }
}

impl axum::serve::Listener for PeerListener {
    type Io = PeerIo;
    type Addr = PeerAddr;

    async fn accept(&mut self) -> (PeerIo, PeerAddr) {
        match self.rx.recv().await {
            Some((io, peer)) => (io, PeerAddr(Arc::new(peer))),
            // no more streams: this listener stops accepting (its server runs until dropped)
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PeerAddr> {
        Ok(PeerAddr(Arc::new(Peer {
            node_id: String::new(),
            name: String::new(),
        })))
    }
}

#[derive(Clone)]
struct PeerApp {
    host: Arc<dyn WsHost>,
    access: Arc<PeerAccess>,
    options: WsOptions,
    search_gate: crate::search::ws::Gate,
}

async fn require_peer_capability(
    State((access, cap, audit_dir)): State<(
        Arc<PeerAccess>,
        PeerCapability,
        Option<std::path::PathBuf>,
    )>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    let role = access.member_role(&peer.node_id);
    if !access.peer_may(&peer.node_id, cap) {
        if cap == PeerCapability::ExecuteRemoteMcp
            && let Some(data_dir) = audit_dir
        {
            goat2_host_kit::remote_audit::record_remote_audit_best_effort(
                &data_dir,
                goat2_host_kit::remote_audit::RemoteAuditInput {
                    surface: goat2_host_kit::remote_audit::RemoteAuditSurface::PeerMcpProxy,
                    caller_node_id: peer.node_id.clone(),
                    caller_role: goat2_host_peer::audit::peer_role_label(role).to_owned(),
                    action: "peer_mcp_proxy".to_owned(),
                    target_thread_id: None,
                    target_project_id: None,
                    outcome: goat2_host_kit::remote_audit::RemoteAuditOutcome::Denied,
                    error_code: Some("capability_denied".to_owned()),
                },
            );
        }
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    request
        .extensions_mut()
        .insert(crate::peer_mcp_proxy::AuthenticatedPeerNode(
            peer.node_id.clone(),
        ));
    request
        .extensions_mut()
        .insert(crate::peer_mcp_proxy::AuthenticatedPeerRole(role));
    next.run(request).await
}

/// The peer router (only ever served by [serve_peers]).
pub fn peer_router(host: Arc<dyn WsHost>, access: Arc<PeerAccess>, options: WsOptions) -> Router {
    // The supervised OpenCodex Child link comes back once Pen knows its Home again.
    goat2_host_ports::opencodex_child_link::restore_when_ready(host.clone());
    let mut router = Router::new()
        .route(PEER_CARDS_PATH, axum::routing::get(upgrade))
        .route(PEER_THREAD_PATH, axum::routing::get(upgrade_thread))
        .route(
            PEER_PANEL_STREAM_PATH,
            axum::routing::get(upgrade_panel_stream),
        )
        .route(
            PEER_HOST_STATUS_PATH,
            axum::routing::get(upgrade_host_status),
        )
        .route(PEER_LIVE_HEADS_PATH, axum::routing::get(upgrade_live_heads))
        .route(PEER_USAGE_PATH, axum::routing::get(upgrade_usage))
        .route(PEER_MUX_PATH, axum::routing::get(upgrade_mux))
        .route(PEER_RPC_PATH, axum::routing::get(upgrade_rpc))
        .route(PEER_MEMORY_PATH, axum::routing::get(upgrade_memory))
        .route(PEER_SEARCH_PATH, axum::routing::get(upgrade_search))
        .with_state(PeerApp {
            host: host.clone(),
            access: access.clone(),
            options,
            search_gate: crate::search::ws::Gate::default(),
        });
    let audit_dir = host.audit_data_dir();
    // Another machine's UI signs in to this machine's HTTP MCP servers: its home host relays the
    // sign-in here; this machine exchanges the code and keeps the tokens (mcp_oauth_relay).
    if let Some(api) = host.mcp_oauth_api() {
        router = router.merge(crate::mcp_oauth_relay::peer_router(api).layer(
            middleware::from_fn_with_state(
                (
                    access.clone(),
                    PeerCapability::ManageSettings,
                    audit_dir.clone(),
                ),
                require_peer_capability,
            ),
        ));
    }
    if host.connectors_service().is_some() {
        router = router.merge(crate::peer_mcp_proxy::peer_router(host.clone()).layer(
            middleware::from_fn_with_state(
                (
                    access.clone(),
                    PeerCapability::ExecuteRemoteMcp,
                    audit_dir.clone(),
                ),
                require_peer_capability,
            ),
        ));
    }
    if let Some(data_dir) = host.files_internal_dir() {
        let avatar_reads = crate::bot_avatar_http::peer_read_router(data_dir.clone()).layer(
            middleware::from_fn_with_state(
                (access.clone(), PeerCapability::ReadCards, audit_dir.clone()),
                require_peer_capability,
            ),
        );
        let avatar_writes = crate::bot_avatar_http::peer_write_router(data_dir.clone())
            .merge(crate::media_gen_http::peer_bot_avatar_router(
                host.clone(),
                data_dir.clone(),
            ))
            .merge(crate::connectors_http::peer_snapshot_router(
                host.clone(),
                data_dir.clone(),
            ))
            .merge(crate::chrome_bridge_http::peer_router(
                host.clone(),
                data_dir.clone(),
            ))
            .merge(crate::aside_http::peer_router(host, data_dir))
            .layer(middleware::from_fn_with_state(
                (access, PeerCapability::ManageSettings, audit_dir),
                require_peer_capability,
            ));
        router = router.merge(avatar_reads).merge(avatar_writes);
    }
    router
}

async fn upgrade_memory(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::MemorySync)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(memory) = app.host.memory() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if !memory.is_sync_enabled() {
        return (
            axum::http::StatusCode::FORBIDDEN,
            [("x-goat2-memory-sync-reason", "disabled")],
            "memory_sync_disabled",
        )
            .into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let members = app.access.subscribe_members();
    let access = app.access.clone();
    let expected_device_id = app.host.peer_device_id(&peer.node_id);
    ws.max_message_size(goat2_contracts::limits::HOST_FRAME_MAX_BYTES)
        .max_frame_size(goat2_contracts::limits::HOST_FRAME_MAX_BYTES)
        .on_upgrade(move |socket| {
            crate::memory::peer::serve_peer_memory_connection(
                socket,
                memory,
                access,
                members,
                peer,
                machine,
                expected_device_id,
            )
        })
}

/// Serves peer streams (Pen deliveries that passed [accept_delivery]) with [peer_router] until dropped.
pub async fn serve_peers(streams: mpsc::Receiver<(PeerIo, Peer)>, router: Router) {
    let listener = PeerListener { rx: streams };
    // Keep the existing PeerAddr extractor for ordinary peer routes. Only Hub
    // negotiation needs the additional stream-local Pen delivery proof.
    let router = router.layer(middleware::map_request(
        |ConnectInfo(connection): ConnectInfo<PeerConnection>, mut request: Request| async move {
            request
                .extensions_mut()
                .insert(ConnectInfo(connection.addr));
            request
        },
    ));
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PeerConnection>(),
    )
    .await;
}

async fn upgrade(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadCards)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| peer_connection(socket, app, peer))
}

fn thread_peer_allowed(app: &PeerApp, peer: &Peer, device_id: &str) -> bool {
    !device_id.trim().is_empty()
        && app
            .access
            .peer_may(&peer.node_id, PeerCapability::ReadThreads)
        && app.host.peer_device_id(&peer.node_id).as_deref() == Some(device_id)
}

fn panel_peer_allowed(app: &PeerApp, peer: &Peer, device_id: &str) -> bool {
    !device_id.trim().is_empty()
        && app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
        && app.host.peer_device_id(&peer.node_id).as_deref() == Some(device_id)
}

fn settings_peer_allowed(app: &PeerApp, peer: &Peer, device_id: &str) -> bool {
    !device_id.trim().is_empty()
        && app
            .access
            .peer_may(&peer.node_id, PeerCapability::ManageSettings)
        && app.host.peer_device_id(&peer.node_id).as_deref() == Some(device_id)
}

fn panel_stream_allowed(app: &PeerApp, peer: &Peer, device_id: &str) -> bool {
    panel_peer_allowed(app, peer, device_id) || settings_peer_allowed(app, peer, device_id)
}

#[cfg(test)]
mod peer_terminal_gate_tests;

#[cfg(test)]
mod peer_rpc_security_tests;
