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
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame};
use tokio::sync::{mpsc, watch};

use super::{AFTER_CARDS_SENT, Tx, WsHost, WsOptions, cards, error, send};

// Protocol constants, wire types, peer identity and roles, and the peer stream type live in
// goat2-host-peer (PART_HOT Wave 0b); this path keeps resolving them.
pub use goat2_host_peer::peer::*;
// The peer gate (`PeerAccess` and its `DrainSource` port) and this host's default `mesh_hello` live
// in goat2-host-peer too (PART_HOT Wave 2 W2-boot).
pub use goat2_host_peer::access::{DrainSource, PeerAccess};
pub use goat2_host_peer::hello::this_hello;

/// Builds `mesh_hello` for `host`, advertising [MESH_CAP_REMOTE_UPDATE] only when both the
/// coordinator and a live remote-update transport executor are configured.
pub fn hello_for_host(host: &dyn WsHost) -> goat2_contracts::MeshHello {
    let mut hello = this_hello();
    if host.remote_update().is_some() && host.remote_update_executor().is_configured() {
        hello.capabilities.push(MESH_CAP_REMOTE_UPDATE.to_owned());
    }
    if host.bot_model_policy() {
        hello
            .capabilities
            .push(goat2_contracts::BOT_MODEL_POLICY_CAPABILITY.to_owned());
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
    Some((peer_io(delivery.rest, delivery.stream), peer))
}

/// Peer streams as an axum listener: each accepted stream comes with the peer Pen proved.
struct PeerListener {
    rx: mpsc::Receiver<(PeerIo, Peer)>,
}

#[derive(Debug, Clone)]
struct PeerAddr(Arc<Peer>);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PeerListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PeerListener>) -> Self {
        stream.remote_addr().clone()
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

/// The peer router (only ever served by [serve_peers]).
pub fn peer_router(host: Arc<dyn WsHost>, access: Arc<PeerAccess>, options: WsOptions) -> Router {
    Router::new()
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
        .route(
            PEER_REMOTE_UPDATE_PATH,
            axum::routing::get(upgrade_remote_update),
        )
        .with_state(PeerApp {
            host,
            access,
            options,
            search_gate: crate::search::ws::Gate::default(),
        })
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
        return axum::http::StatusCode::FORBIDDEN.into_response();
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
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PeerAddr>(),
    )
    .await;
}

async fn upgrade_host_status(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer host_status refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| host_status_connection(socket, app, peer, machine))
}

/// Resolves only when `node_id` loses [PeerCapability::ReadHostStatus] (or the member watch closes);
/// unrelated mesh membership updates never resolve this future.
async fn wait_host_status_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::ReadHostStatus) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

async fn host_status_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
) {
    let mut members = app.access.subscribe_members();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    let payload = build_peer_host_status_with_telemetry(
        app.host.as_ref(),
        machine,
        app.access.reported_drain_state(),
        None,
    );
    let Ok(payload_text) = serde_json::to_string(&payload) else {
        let _ = socket.close().await;
        return;
    };
    if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
        tracing::warn!(
            node = %peer.node_id,
            bytes = payload_text.len(),
            "peer host_status payload exceeded host frame cap"
        );
        let _ = socket.close().await;
        return;
    }
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_host_status_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost host_status access mid-send: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct UsageQuery {
    #[serde(default)]
    refresh: Option<bool>,
}

/// `/mesh/live_heads` (Plane ①): `mesh_hello`, then this host's whole live heads digest, then close. Same gate as
/// `/mesh/host_status` (the digest is a projection of what the status counts).
async fn upgrade_live_heads(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let (Some(machine), Some(digest)) = (app.host.this_machine(), app.host.live_heads_digest())
    else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| live_heads_connection(socket, app, peer, machine, digest))
}

async fn live_heads_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    digest: goat2_mesh::live_heads::LiveHeadDigest,
) {
    let mut members = app.access.subscribe_members();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine,
    };
    let (Ok(hello_text), Ok(payload_text)) = (
        serde_json::to_string(&hello),
        serde_json::to_string(&digest),
    ) else {
        let _ = socket.close().await;
        return;
    };
    if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
        let _ = socket.close().await;
        return;
    }
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_host_status_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost host_status access mid-send: closing live heads stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

async fn upgrade_usage(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    axum::extract::Query(query): axum::extract::Query<UsageQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadUsage)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer usage refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let refresh = query.refresh.unwrap_or(false);
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| usage_connection(socket, app, peer, machine, refresh))
}

async fn wait_usage_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::ReadUsage) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

async fn resolve_peer_usage_snapshot(
    host: &Arc<dyn WsHost>,
    refresh: bool,
) -> Option<goat2_contracts::UsageLedgerSnapshot> {
    if refresh {
        match tokio::time::timeout(PEER_USAGE_REFRESH_TIMEOUT, host.query_usage(true)).await {
            Ok(snapshot) => snapshot,
            Err(_) => {
                // Bounded refresh exceeded budget: fall back to cached snapshot only if the cache
                // has already completed at least one real scan; never report an unscanned empty
                // snapshot as zero usage.
                if host.usage_has_scanned() == Some(false) {
                    None
                } else {
                    host.watch_usage().map(|rx| rx.borrow().clone())
                }
            }
        }
    } else if host.usage_has_scanned() == Some(false) {
        // Truly cold cache (never scanned yet): wait up to PEER_USAGE_REFRESH_TIMEOUT for the
        // first scan to populate real totals. If it still has not finished in time, close the
        // socket without sending zeros so the fleet rollup reports the peer as unreachable rather
        // than quietly counting zero usage (while keeping the background scan running).
        let _ = host.watch_usage();
        tokio::time::timeout(PEER_USAGE_REFRESH_TIMEOUT, host.query_usage(false))
            .await
            .unwrap_or_default()
    } else if let Some(rx) = host.watch_usage() {
        // Warm cache fast path: return cached snapshot immediately without blocking on a full
        // rescan; `watch_usage()` automatically kicks off a non-blocking background refresh
        // whenever the cache is stale.
        Some(rx.borrow().clone())
    } else {
        // Fallback for hosts/mocks that only implement `query_usage`.
        host.query_usage(false).await
    }
}

async fn usage_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    refresh: bool,
) {
    let mut members = app.access.subscribe_members();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        let Some(snapshot) = resolve_peer_usage_snapshot(&app.host, refresh).await else {
            let _ = socket.close().await;
            return Ok::<(), axum::Error>(());
        };
        let payload = PeerHostUsage {
            machine,
            collected_at: crate::util::now_rfc3339(),
            snapshot,
        };
        let Ok(payload_text) = serde_json::to_string(&payload) else {
            let _ = socket.close().await;
            return Ok(());
        };
        if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
            tracing::warn!(
                node = %peer.node_id,
                bytes = payload_text.len(),
                "peer usage payload exceeded host frame cap"
            );
            let _ = socket.close().await;
            return Ok(());
        }
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_usage_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost usage access mid-send: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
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

async fn upgrade_panel_stream(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(device_id) = app.host.peer_device_id(&peer.node_id) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if !panel_stream_allowed(&app, &peer, &device_id) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| Box::pin(panel_stream_connection(socket, app, peer, device_id)))
}

struct PanelPeer<'a> {
    app: &'a PeerApp,
    peer: &'a Arc<Peer>,
    device_id: &'a str,
}

enum PeerTerminalInput {
    Write {
        terminal_id: String,
        data: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
}

struct AbortGuard(tokio::task::JoinHandle<()>);
impl Drop for AbortGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Mirrors local `terminal::ws::Conn`'s stop-on-overflow state machine for `/mesh/panel_stream`:
/// once the bounded peer input queue fills for a terminal, further writes/resizes for that terminal
/// are dropped quietly (never delivering a partial command/paste) until a new `SubscribeTerminal`
/// arrives AND the queue drains.
struct PeerTerminalInputGate {
    tx: mpsc::Sender<PeerTerminalInput>,
    stopped: std::collections::HashSet<String>,
    resume: std::collections::HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum PeerEnqueueOutcome {
    Enqueued,
    Suppressed,
    Overflowed,
}

impl PeerTerminalInputGate {
    fn new(tx: mpsc::Sender<PeerTerminalInput>) -> Self {
        Self {
            tx,
            stopped: std::collections::HashSet::new(),
            resume: std::collections::HashSet::new(),
        }
    }

    fn drained(&self) -> bool {
        self.tx.capacity() == self.tx.max_capacity()
    }

    fn resume_input(&mut self, terminal_id: &str) {
        if !self.stopped.contains(terminal_id) {
            return;
        }
        if self.drained() {
            self.stopped.remove(terminal_id);
            self.resume.remove(terminal_id);
        } else {
            self.resume.insert(terminal_id.to_owned());
        }
    }

    fn enqueue(&mut self, item: PeerTerminalInput) -> PeerEnqueueOutcome {
        let id = match &item {
            PeerTerminalInput::Write { terminal_id, .. }
            | PeerTerminalInput::Resize { terminal_id, .. } => terminal_id.clone(),
        };
        if self.stopped.contains(&id) {
            if !(self.resume.contains(&id) && self.drained()) {
                return PeerEnqueueOutcome::Suppressed;
            }
            self.stopped.remove(&id);
            self.resume.remove(&id);
        }
        match self.tx.try_send(item) {
            Ok(()) => PeerEnqueueOutcome::Enqueued,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.stopped.insert(id);
                PeerEnqueueOutcome::Overflowed
            }
            Err(mpsc::error::TrySendError::Closed(_)) => PeerEnqueueOutcome::Suppressed,
        }
    }
}

async fn peer_terminal_input_worker(
    mut rx: mpsc::Receiver<PeerTerminalInput>,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
    mut members: tokio::sync::watch::Receiver<BTreeSet<String>>,
    ctrl_tx: mpsc::UnboundedSender<super::Tagged>,
) {
    let allow: crate::terminal::client::FrameGuard = {
        let app = app.clone();
        let peer = peer.clone();
        let device_id = device_id.clone();
        Arc::new(move || panel_peer_allowed(&app, &peer, &device_id))
    };
    loop {
        if !allow() {
            break;
        }
        let item = tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !allow() {
                    break;
                }
                continue;
            }
            next = rx.recv() => match next {
                Some(item) => item,
                None => break,
            },
        };
        if !allow() {
            break;
        }
        let Some(service) = app.host.terminals() else {
            let tid = match &item {
                PeerTerminalInput::Write { terminal_id, .. }
                | PeerTerminalInput::Resize { terminal_id, .. } => terminal_id,
            };
            let _ = ctrl_tx.send((
                serde_json::json!({
                    "type": "error",
                    "code": "terminal_error",
                    "message": format!("{tid}: terminals are not available in this host"),
                }),
                None,
            ));
            continue;
        };
        match item {
            PeerTerminalInput::Write { terminal_id, data } => {
                let write = service.write_guarded(&terminal_id, &data, allow.clone());
                tokio::pin!(write);
                let res = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !allow() {
                                return;
                            }
                        }
                        res = &mut write => break res,
                    }
                };
                if let Err(err) = res
                    && !matches!(err, crate::terminal::TerminalError::Ended(_))
                {
                    let ce = crate::terminal::ws::command_err(err);
                    let _ = ctrl_tx.send((
                        serde_json::json!({
                            "type": "error",
                            "code": "terminal_error",
                            "message": format!("{terminal_id}: {}", ce.message),
                        }),
                        None,
                    ));
                }
            }
            PeerTerminalInput::Resize {
                terminal_id,
                cols,
                rows,
            } => {
                let resize = service.resize_guarded(&terminal_id, cols, rows, allow.clone());
                tokio::pin!(resize);
                let res = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !allow() {
                                return;
                            }
                        }
                        res = &mut resize => break res,
                    }
                };
                if let Err(err) = res
                    && !matches!(err, crate::terminal::TerminalError::Ended(_))
                {
                    let ce = crate::terminal::ws::command_err(err);
                    let _ = ctrl_tx.send((
                        serde_json::json!({
                            "type": "error",
                            "code": "terminal_error",
                            "message": format!("{terminal_id}: {}", ce.message),
                        }),
                        None,
                    ));
                }
            }
        }
    }
}

/// Keepalive period of a panel stream that carries a live preview (see remote_panel::PREVIEW_SILENCE).
const PREVIEW_KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(1);

async fn write_panel_frame(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    text: String,
    target: &PanelPeer<'_>,
    members: &mut tokio::sync::watch::Receiver<BTreeSet<String>>,
    timer: &mut tokio::time::Interval,
    last_seen: Instant,
    gate: Option<(Arc<crate::cua::live_frames::LiveStateSignal>, u64)>,
) -> bool {
    let write = sink.send(Message::Text(text.into()));
    let deadline = tokio::time::sleep(PEER_RPC_WRITE_TIMEOUT);
    // A live preview JPEG whose control-state generation changes mid-write (Pause, Private,
    // Stop, Revoke on this machine) is abandoned with the stream, never finished late (as the
    // local UI socket does, ws/mod.rs write_frame_with_cancel).
    let gate_closed = async {
        match gate {
            Some((signal, expected)) => super::preview_gate_closed(&signal, expected).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(write);
    tokio::pin!(deadline);
    tokio::pin!(gate_closed);
    loop {
        tokio::select! {
            biased;
            () = &mut gate_closed => return false,
            changed = members.changed() => {
                if changed.is_err() || !panel_stream_allowed(target.app, target.peer, target.device_id) {
                    return false;
                }
            }
            _ = &mut deadline => return false,
            _ = timer.tick() => {
                if !panel_stream_allowed(target.app, target.peer, target.device_id)
                    || last_seen.elapsed() >= target.app.options.ping_interval.saturating_mul(3)
                {
                    return false;
                }
            }
            result = &mut write => return result.is_ok(),
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn handle_peer_settings_stream_frame(
    frame: ClientFrame,
    app: &PeerApp,
    peer: &Arc<Peer>,
    device_id: &str,
    tx: &Tx,
    subs: &mut HashMap<String, (super::Sub, PeerCapability)>,
    providers_subs: &super::ProvidersFlush,
    refresh_permits: &Arc<tokio::sync::Semaphore>,
) {
    match frame {
        ClientFrame::SubscribeSettings {
            sub_id,
            machine: None,
        } => {
            if !settings_peer_allowed(app, peer, device_id) {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "not_allowed",
                    "Peer is not permitted to access settings on this machine",
                );
                return;
            }
            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many panel subscriptions on this stream",
                );
                return;
            }
            subs.remove(&sub_id);
            providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            match app.host.watch_settings() {
                Some(rx) => {
                    let sub_tx = tx.tagged();
                    let live = sub_tx.live.clone();
                    let id = sub_id.clone();
                    let handle = tokio::spawn(async move {
                        super::settings_feed(rx, sub_tx, id).await;
                    });
                    subs.insert(
                        sub_id,
                        (
                            super::Sub::new(handle, None, live),
                            PeerCapability::ManageSettings,
                        ),
                    );
                }
                None => error(
                    tx,
                    Some(sub_id),
                    None,
                    "not_available",
                    "this feed is not available yet",
                ),
            }
        }
        ClientFrame::SubscribeProviders {
            sub_id,
            machine: None,
        } => {
            if !settings_peer_allowed(app, peer, device_id) {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "not_allowed",
                    "Peer is not permitted to access settings on this machine",
                );
                return;
            }
            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many panel subscriptions on this stream",
                );
                return;
            }
            subs.remove(&sub_id);
            providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            let rx = app.host.watch_providers();
            let handoff = app.host.provider_handoff();
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let id = sub_id.clone();
            let (flush_tx, flush_rx) = mpsc::unbounded_channel();
            providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(sub_id.clone(), flush_tx);
            let handle = tokio::spawn(async move {
                super::providers(rx, sub_tx, id, flush_rx, handoff).await;
            });
            subs.insert(
                sub_id,
                (
                    super::Sub::new(handle, None, live),
                    PeerCapability::ManageSettings,
                ),
            );
        }
        frame @ ClientFrame::RefreshProviders { machine: None, .. } => {
            let req_id = match &frame {
                ClientFrame::RefreshProviders { req_id, .. } => req_id.clone(),
                _ => unreachable!(),
            };
            if !settings_peer_allowed(app, peer, device_id) {
                send(
                    tx,
                    HostFrame::command_err(
                        req_id,
                        crate::api::command_error(
                            crate::api::Reason::NotAllowed,
                            "Peer is not permitted to manage settings on this machine",
                        ),
                    ),
                );
                return;
            }
            let Ok(permit) = refresh_permits.clone().try_acquire_owned() else {
                send(
                    tx,
                    HostFrame::command_err(
                        req_id,
                        goat2_contracts::CommandError {
                            code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                            reason: "busy".to_owned(),
                            message: "too many concurrent provider refreshes on this peer stream"
                                .to_owned(),
                            retryable: true,
                            details: None,
                        },
                    ),
                );
                return;
            };
            let (app, peer, device_id, tx, providers_subs) = (
                app.clone(),
                peer.clone(),
                device_id.to_owned(),
                tx.clone(),
                providers_subs.clone(),
            );
            tokio::spawn(async move {
                let _permit = permit;
                if !settings_peer_allowed(&app, &peer, &device_id) {
                    send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            crate::api::command_error(
                                crate::api::Reason::NotAllowed,
                                "Peer is not permitted to manage settings on this machine",
                            ),
                        ),
                    );
                    return;
                }
                match Box::pin(app.host.command(frame)).await {
                    Ok(value) => {
                        if !settings_peer_allowed(&app, &peer, &device_id) {
                            send(
                                &tx,
                                HostFrame::command_err(
                                    req_id,
                                    crate::api::command_error(
                                        crate::api::Reason::NotAllowed,
                                        "Peer is not permitted to manage settings on this machine",
                                    ),
                                ),
                            );
                            return;
                        }
                        super::flush_providers(&providers_subs).await;
                        send(&tx, HostFrame::command_ok(req_id, value));
                    }
                    Err(err) => send(&tx, HostFrame::command_err(req_id, err)),
                }
            });
        }
        _ => {}
    }
}

async fn panel_stream_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
) {
    let mut members = app.access.subscribe_members();
    let (mut sink, mut stream) = socket.split();
    if !panel_stream_allowed(&app, &peer, &device_id) {
        let _ = sink.close().await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        let _ = sink.close().await;
        return;
    };
    let this_machine = machine.clone();
    let git_action_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let panel_stream_open = Arc::new(std::sync::atomic::AtomicBool::new(true));
    struct StreamOpenGuard(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for StreamOpenGuard {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _panel_stream_open_guard = StreamOpenGuard(Arc::clone(&panel_stream_open));
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    send(
        &tx,
        HostFrame::MeshHello {
            hello: hello_for_host(app.host.as_ref()),
            machine,
        },
    );
    let mut subs: HashMap<String, (super::Sub, PeerCapability)> = HashMap::new();
    let providers_subs: super::ProvidersFlush = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let refresh_permits = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_RPC_IN_FLIGHT));
    let (terminal_tx, mut terminal_rx) =
        mpsc::channel::<super::Tagged>(crate::terminal::ws::TERMINAL_FRAMES);
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    let mut files_conn = crate::files::ws::Conn::default();
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<super::Tagged>();
    let (peer_input_tx, peer_input_rx) =
        mpsc::channel::<PeerTerminalInput>(crate::terminal::ws::INPUT_QUEUE);
    let mut peer_input_gate = PeerTerminalInputGate::new(peer_input_tx);
    let _peer_input_guard = AbortGuard(tokio::spawn(peer_terminal_input_worker(
        peer_input_rx,
        app.clone(),
        peer.clone(),
        device_id.clone(),
        app.access.subscribe_members(),
        terminal_ctrl_tx.clone(),
    )));
    let mut verified_terminals: HashMap<String, goat2_contracts::ThreadId> = HashMap::new();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    // A live preview on this stream: a ping every second tells the person's host this machine is
    // still there, so a stalled link wipes the picture there within its silence limit.
    let mut preview_keepalive = false;
    let mut preview_tick = tokio::time::interval(PREVIEW_KEEPALIVE);
    struct PeerLiveControlGuard {
        browser_hub: Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>>,
        desktop_hub: Option<Arc<crate::cua::live_frames::LiveFramesHub>>,
        conn_id: u64,
        alive: std::sync::Mutex<Arc<std::sync::atomic::AtomicBool>>,
    }
    impl PeerLiveControlGuard {
        fn current_alive(&self) -> Arc<std::sync::atomic::AtomicBool> {
            self.alive.lock().unwrap_or_else(|p| p.into_inner()).clone()
        }
        fn revoke_and_rotate(&self) {
            {
                let mut guard = self.alive.lock().unwrap_or_else(|p| p.into_inner());
                guard.store(false, std::sync::atomic::Ordering::SeqCst);
                *guard = Arc::new(std::sync::atomic::AtomicBool::new(true));
            }
            if let Some(hub) = &self.browser_hub {
                hub.release_all_for_connection(self.conn_id);
            }
            if let Some(hub) = &self.desktop_hub {
                hub.release_all_for_connection(self.conn_id);
            }
        }
        fn revoke_permanently(&self) {
            self.alive
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if let Some(hub) = &self.browser_hub {
                hub.release_all_for_connection(self.conn_id);
            }
            if let Some(hub) = &self.desktop_hub {
                hub.release_all_for_connection(self.conn_id);
            }
        }
    }
    impl Drop for PeerLiveControlGuard {
        fn drop(&mut self) {
            self.revoke_permanently();
        }
    }
    let live_control_conn_id = super::next_live_view_conn_id();
    let live_control_guard = PeerLiveControlGuard {
        browser_hub: app.host.browser_preview_frames(),
        desktop_hub: app.host.preview_frames(),
        conn_id: live_control_conn_id,
        alive: std::sync::Mutex::new(Arc::new(std::sync::atomic::AtomicBool::new(true))),
    };
    let peer_live_view_queue =
        super::LiveViewControlQueue::spawn(app.host.clone(), tx.clone(), live_control_conn_id);
    // Active preview subscriptions on this peer stream (sub_id -> (thread_id, surface)) enforcing
    // Privacy Rule 5 on the receiving host for both browser and desktop live views: remote
    // takeover/input requires an open preview stream for that exact surface and releases
    // automatically when that subscription closes or is revoked.
    let mut preview_subs: HashMap<
        String,
        (
            goat2_contracts::ThreadId,
            goat2_contracts::PreviewFrameSurface,
        ),
    > = HashMap::new();
    let release_preview_sub = |subs_map: &mut HashMap<
        String,
        (
            goat2_contracts::ThreadId,
            goat2_contracts::PreviewFrameSurface,
        ),
    >,
                               queue: &super::LiveViewControlQueue,
                               sub_id: &str| {
        if let Some((removed_tid, removed_surface)) = subs_map.remove(sub_id)
            && !subs_map
                .values()
                .any(|(t, s)| t == &removed_tid && *s == removed_surface)
        {
            queue.release_thread_now(&removed_tid, removed_surface, None);
        }
    };
    let panel_peer = PanelPeer {
        app: &app,
        peer: &peer,
        device_id: &device_id,
    };
    loop {
        if !panel_stream_allowed(&app, &peer, &device_id) {
            break;
        }
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !panel_stream_allowed(&app, &peer, &device_id) { break; }
                if !panel_peer_allowed(&app, &peer, &device_id) {
                    peer_live_view_queue.revoke_all_thread_tokens();
                    live_control_guard.revoke_and_rotate();
                }
                let revoked_ids: Vec<String> = subs
                    .iter()
                    .filter(|(_, (_, cap))| !app.access.peer_may(&peer.node_id, *cap))
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in revoked_ids {
                    subs.remove(&id);
                    release_preview_sub(&mut preview_subs, &peer_live_view_queue, &id);
                    providers_subs
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&id);
                    error(
                        &tx,
                        Some(id),
                        None,
                        "not_allowed",
                        "Peer is not permitted to access this feed on this machine",
                    );
                }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeArtifacts { sub_id, machine: None }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access artifacts on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            subs.remove(&sub_id);
                            match app.host.watch_artifacts() {
                                Some(rx) => {
                                    let tx = tx.for_subscription();
                                    let live = tx.live.clone();
                                    let id = sub_id.clone();
                                    let handle = tokio::spawn(async move { super::artifacts_feed(rx, tx, id).await });
                                    subs.insert(sub_id, (super::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "artifacts are not turned on on this host"),
                            }
                        }
                        Ok(ClientFrame::SubscribeTerminal { sub_id, terminal_id, after, cols, rows, thread_id: Some(tid), machine: None, resize_notifications }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            if let Err(err) = super::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            verified_terminals.insert(terminal_id.clone(), tid);
                            peer_input_gate.resume_input(&terminal_id);
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            let mut spawn_sub = |id: String, handle: tokio::task::JoinHandle<()>, live: Option<Arc<std::sync::atomic::AtomicBool>>| {
                                subs.insert(id, (super::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                            };
                            let _ = crate::terminal::ws::handle(
                                ClientFrame::SubscribeTerminal { sub_id, terminal_id, after, cols, rows, thread_id: None, machine: None, resize_notifications },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut terminal_conn,
                                &mut spawn_sub,
                            );
                        }
                        Ok(ClientFrame::TerminalInput { terminal_id, data, thread_id: Some(tid), machine: None }) => {
                            if let Some(problem) = crate::terminal::ws::input_problem(&data) {
                                error(&tx, None, None, "terminal_error", format!("{terminal_id}: {problem}"));
                                continue;
                            }
                            if verified_terminals.get(&terminal_id) != Some(&tid) {
                                if let Err(err) = super::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                    error(&tx, None, None, "terminal_error", format!("{terminal_id}: {}", err.message));
                                    continue;
                                }
                                verified_terminals.insert(terminal_id.clone(), tid);
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            if matches!(
                                peer_input_gate.enqueue(PeerTerminalInput::Write {
                                    terminal_id: terminal_id.clone(),
                                    data: data.into_bytes(),
                                }),
                                PeerEnqueueOutcome::Overflowed
                            ) {
                                error(
                                    &tx,
                                    None,
                                    None,
                                    "terminal_error",
                                    format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                                );
                            }
                        }
                        Ok(ClientFrame::TerminalResize { terminal_id, cols, rows, thread_id: Some(tid), machine: None }) => {
                            if let Some(problem) = crate::terminal::ws::grid_problem(cols, rows) {
                                error(&tx, None, None, "terminal_error", format!("{terminal_id}: {problem}"));
                                continue;
                            }
                            if verified_terminals.get(&terminal_id) != Some(&tid) {
                                if let Err(err) = super::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                    error(&tx, None, None, "terminal_error", format!("{terminal_id}: {}", err.message));
                                    continue;
                                }
                                verified_terminals.insert(terminal_id.clone(), tid);
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            if matches!(
                                peer_input_gate.enqueue(PeerTerminalInput::Resize {
                                    terminal_id: terminal_id.clone(),
                                    cols,
                                    rows,
                                }),
                                PeerEnqueueOutcome::Overflowed
                            ) {
                                error(
                                    &tx,
                                    None,
                                    None,
                                    "terminal_error",
                                    format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                                );
                            }
                        }
                        // ui_remote_panels.preview/1: a person on another machine watches one of this
                        // machine's threads' browser or computer-use live view. Same hub, slot and
                        // gate as the local UI socket; the writer drops/cancels any JPEG the gate closed on.
                        Ok(ClientFrame::SubscribePreviewFrames { sub_id, thread_id, machine: None, surface, tab_id, bundle_id, target, max_width, frame_interval_ms }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            if let Err(err) = super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &thread_id,
                                None,
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            preview_keepalive = true;
                            let effective_surface =
                                surface.unwrap_or(goat2_contracts::PreviewFrameSurface::Desktop);
                            let sub_tid = thread_id.clone();
                            if let Some(sub) = super::subscribe_preview_frames(
                                &app.host, &tx, sub_id.clone(), thread_id, surface, tab_id, bundle_id, target, max_width, frame_interval_ms,
                            ) {
                                // Ends when this member loses thread control, like the other panel streams.
                                subs.insert(sub_id.clone(), (sub, PeerCapability::ControlThreads));
                                preview_subs.insert(sub_id, (sub_tid, effective_surface));
                            }
                        }
                        Ok(ClientFrame::LiveViewTakeControl { req_id, client_request_id: _, thread_id, machine: None, surface, tab_id }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, super::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            if !preview_subs
                                .values()
                                .any(|(t, s)| t == &thread_id && *s == surface)
                            {
                                send(&tx, HostFrame::command_err(req_id, super::live_view_control_err("not_available", "Open remote live view before taking control.")));
                                continue;
                            }
                            if let Err(err) = super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &thread_id,
                                None,
                                super::remote_panel::WorkspaceAccess::Write,
                            )
                            .await
                            {
                                send(&tx, HostFrame::command_err(req_id, err));
                                continue;
                            }
                            // Re-check peer authorization AFTER async CWD validation (P0-4).
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, super::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            peer_live_view_queue.enqueue_take(
                                req_id,
                                live_control_guard.current_alive(),
                                thread_id,
                                surface,
                                tab_id,
                            );
                        }
                        Ok(ClientFrame::LiveViewReleaseControl { req_id, client_request_id: _, thread_id, machine: None, surface, tab_id }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, super::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            peer_live_view_queue.enqueue_release(
                                req_id,
                                thread_id,
                                surface,
                                tab_id,
                            );
                        }
                        Ok(ClientFrame::LiveViewInput { req_id, thread_id, machine: None, surface, tab_id, event }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, super::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            if !preview_subs
                                .values()
                                .any(|(t, s)| t == &thread_id && *s == surface)
                            {
                                send(&tx, HostFrame::command_err(req_id, super::live_view_control_err("not_available", "Open remote live view before sending input.")));
                                continue;
                            }
                            peer_live_view_queue.enqueue_input(
                                req_id,
                                thread_id,
                                surface,
                                tab_id,
                                event,
                            );
                        }
                        Ok(ClientFrame::SubscribeWorkspace { sub_id, cwd, directories, thread_id: Some(tid), machine: None }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(&cwd),
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            let mut spawn_sub = |id: String, handle: tokio::task::JoinHandle<()>, live: Option<Arc<std::sync::atomic::AtomicBool>>| {
                                subs.insert(id, (super::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                            };
                            let _ = crate::files::ws::handle(
                                ClientFrame::SubscribeWorkspace { sub_id, cwd: ws.canonical_cwd, directories, thread_id: None, machine: None },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut files_conn,
                                &mut spawn_sub,
                            );
                        }
                        Ok(ClientFrame::SubscribePullRequest { sub_id, cwd, pull_request, thread_id: Some(tid), machine: None }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = super::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_pull_request_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            pull_request,
                                            Some(tid),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, (super::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
                            }
                        }
                        Ok(ClientFrame::SubscribeVcsStatus {
                            sub_id,
                            cwd,
                            thread_id: Some(tid),
                            include_pr,
                            include_branch_changes,
                            machine: None,
                        }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = super::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_wire = cwd.as_str().to_owned();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_vcs_status_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            cwd_wire,
                                            Some(tid),
                                            include_pr == Some(true),
                                            include_branch_changes == Some(true),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, (super::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "live VCS status is not available on this host"),
                            }
                        }
                        Ok(ClientFrame::SubscribeVcsBranch {
                            sub_id,
                            cwd,
                            thread_id: Some(tid),
                            machine: None,
                        }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = super::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_wire = cwd.as_str().to_owned();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_vcs_branch_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            cwd_wire,
                                            Some(tid),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, (super::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "live VCS branch status is not available on this host"),
                            }
                        }
                        Ok(
                            frame @ (ClientFrame::SubscribeSettings { machine: None, .. }
                            | ClientFrame::SubscribeProviders { machine: None, .. }
                            | ClientFrame::RefreshProviders { machine: None, .. }),
                        ) => {
                            let replaced_sub_id = match &frame {
                                ClientFrame::SubscribeSettings { sub_id, .. }
                                | ClientFrame::SubscribeProviders { sub_id, .. } => {
                                    Some(sub_id.clone())
                                }
                                _ => None,
                            };
                            handle_peer_settings_stream_frame(
                                frame,
                                &app,
                                &peer,
                                &device_id,
                                &tx,
                                &mut subs,
                                &providers_subs,
                                &refresh_permits,
                            );
                            if let Some(sub_id) = replaced_sub_id {
                                release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            }
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            let mut spawn_sub = |_: String, _: tokio::task::JoinHandle<()>, _: Option<Arc<std::sync::atomic::AtomicBool>>| {};
                            let _ = crate::files::ws::handle(
                                ClientFrame::Unsubscribe { sub_id: sub_id.clone() },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut files_conn,
                                &mut spawn_sub,
                            );
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            providers_subs
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .remove(&sub_id);
                        }
                        Ok(mut frame @ ClientFrame::GitRunAction { thread_id: Some(_), machine: None, .. }) => {
                            let (req_id, tid, cwd_str, action) = match &frame {
                                ClientFrame::GitRunAction {
                                    req_id,
                                    thread_id: Some(tid),
                                    cwd,
                                    action,
                                    ..
                                } => (req_id.clone(), tid.clone(), cwd.as_str().to_owned(), *action),
                                _ => unreachable!(),
                            };
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                send(
                                    &tx,
                                    HostFrame::command_err(
                                        req_id,
                                        crate::api::command_error(
                                            crate::api::Reason::NotAllowed,
                                            "Peer is not permitted to access thread panels on this machine",
                                        ),
                                    ),
                                );
                                continue;
                            }
                            if git_action_busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                send(
                                    &tx,
                                    HostFrame::command_err(
                                        req_id,
                                        goat2_contracts::CommandError {
                                            code: goat2_contracts::AgentSurfaceErrorCode::Conflict,
                                            reason: "busy".into(),
                                            message:
                                                "a git action is already running on this stream"
                                                    .into(),
                                            retryable: true,
                                            details: None,
                                        },
                                    ),
                                );
                                continue;
                            }
                            struct BusyReset(Arc<std::sync::atomic::AtomicBool>);
                            impl Drop for BusyReset {
                                fn drop(&mut self) {
                                    self.0.store(false, std::sync::atomic::Ordering::SeqCst);
                                }
                            }
                            let busy_guard = BusyReset(Arc::clone(&git_action_busy));
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd_str.as_str()),
                                super::remote_panel::WorkspaceAccess::Write,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    send(
                                        &tx,
                                        HostFrame::command_err(
                                            req_id,
                                            crate::api::command_error(
                                                crate::api::Reason::NotAvailable,
                                                "Thread has no workspace folder.",
                                            ),
                                        ),
                                    );
                                    continue;
                                }
                                Err(err) => {
                                    send(&tx, HostFrame::command_err(req_id, err));
                                    continue;
                                }
                            };
                            if let Err(err) =
                                super::remote_panel::validate_peer_git_repo_boundary(&ws).await
                            {
                                send(&tx, HostFrame::command_err(req_id, err));
                                continue;
                            }
                            let canonical = match goat2_contracts::ProjectText::parse(
                                &ws.canonical_cwd,
                            ) {
                                Ok(c) => c,
                                Err(_) => {
                                    send(
                                        &tx,
                                        HostFrame::command_err(
                                            req_id,
                                            crate::api::command_error(
                                                crate::api::Reason::NotAllowed,
                                                "resolved workspace path is invalid",
                                            ),
                                        ),
                                    );
                                    continue;
                                }
                            };
                            if let ClientFrame::GitRunAction { cwd, .. } = &mut frame {
                                *cwd = canonical;
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            let host = app.host.clone();
                            let action_tx = tx.clone();
                            let action_machine = this_machine.clone();
                            let canonical_cwd = ws.canonical_cwd;
                            let check_app = app.clone();
                            let check_peer = Arc::clone(&peer);
                            let check_device_id = device_id.clone();
                            let check_open = Arc::clone(&panel_stream_open);
                            let admission_check: crate::forge::git_actions::progress::GitActionAdmissionCheck =
                                Arc::new(move || {
                                    check_open.load(std::sync::atomic::Ordering::SeqCst)
                                        && panel_peer_allowed(
                                            &check_app,
                                            &check_peer,
                                            &check_device_id,
                                        )
                                });
                            tokio::spawn(async move {
                                let _busy = busy_guard;
                                let sink = super::make_bounded_git_progress_sink(
                                    action_tx.clone(),
                                    req_id.clone(),
                                    canonical_cwd,
                                    action,
                                    Some(action_machine),
                                );
                                let reply = crate::forge::git_actions::progress::ACTIVE_GIT_ACTION_ADMISSION_CHECK
                                    .scope(
                                        admission_check,
                                        crate::forge::git_actions::progress::ACTIVE_GIT_ACTION_PROGRESS
                                            .scope(sink, WsHost::command(&*host, frame)),
                                    )
                                    .await;
                                match reply {
                                    Ok(value) => send(&action_tx, HostFrame::command_ok(req_id, value)),
                                    Err(err) => send(&action_tx, HostFrame::command_err(req_id, err)),
                                }
                            });
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                let len = out.len();
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                // A live preview slot pops its newest event right before the write: a JPEG whose
                // gate changed is dropped, a pending Private wipe is confirmed only once written.
                let (text, gate, commit) = match out.body {
                    super::Body::PreviewFrame { slot } => match slot.take_admitted() {
                        Some((text, cancel, commit)) => {
                            let gate = match cancel {
                                Some(super::WriteCancel::PreviewGate(signal, expected)) => Some((signal, expected)),
                                _ => None,
                            };
                            (text, gate, commit)
                        }
                        None => {
                            tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                            tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                            continue;
                        }
                    },
                    body => (super::Outgoing { body, live: None }.into_text(), None, None),
                };
                let ok = write_panel_frame(
                    &mut sink,
                    text,
                    &panel_peer,
                    &mut members,
                    &mut timer,
                    last_seen,
                    gate,
                )
                .await;
                if ok && let Some(commit) = commit {
                    commit.confirm();
                }
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if !ok { break; }
                last_seen = Instant::now();
            }
            Some((value, live)) = terminal_rx.recv() => {
                if !super::retired(&live) {
                    let ok = write_panel_frame(
                        &mut sink,
                        super::within_frame_cap(value.to_string()),
                        &panel_peer,
                        &mut members,
                        &mut timer,
                        last_seen,
                        None,
                    )
                    .await;
                    if !ok { break; }
                    last_seen = Instant::now();
                }
            }
            Some((value, live)) = terminal_ctrl_rx.recv() => {
                if !super::retired(&live) {
                    let ok = write_panel_frame(
                        &mut sink,
                        super::within_frame_cap(value.to_string()),
                        &panel_peer,
                        &mut members,
                        &mut timer,
                        last_seen,
                        None,
                    )
                    .await;
                    if !ok { break; }
                    last_seen = Instant::now();
                }
            }
            _ = preview_tick.tick(), if preview_keepalive => {
                let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() }) else {
                    break;
                };
                if !write_panel_frame(&mut sink, ping, &panel_peer, &mut members, &mut timer, last_seen, None).await {
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break; }
                let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() }) else {
                    break;
                };
                if !write_panel_frame(
                    &mut sink,
                    ping,
                    &panel_peer,
                    &mut members,
                    &mut timer,
                    last_seen,
                    None,
                )
                .await {
                    break;
                }
            }
        }
    }
    drop(subs);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

/// Most (subId, threadId) child_machines asks one thread stream is answered for; more are refused.
const MAX_CHILD_MACHINE_ASKS: usize = 64;
/// Most device ids an ask may name (the asking host's bound machines it can link).
const MAX_CHILD_MACHINE_DEVICES: usize = 64;

/// A peer's `{"type": "child_machines", "subId", "threadId", "devices": [..]}` ask on a thread
/// stream ([MESH_CAP_UI_THREAD_CHILD_MACHINES]): the subscription, the thread and the device ids the
/// asking host's mesh is bound to (at most [MAX_CHILD_MACHINE_DEVICES]; more, or an invalid one,
/// refuse the ask). None for any other message.
fn child_machines_ask(text: &str) -> Option<(String, goat2_contracts::ThreadId, Vec<String>)> {
    if !text.contains("\"child_machines\"") {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value.get("type")?.as_str()? != "child_machines" {
        return None;
    }
    let sub_id = value.get("subId")?.as_str()?;
    if sub_id.is_empty() || sub_id.len() > 256 {
        return None;
    }
    let thread_id: goat2_contracts::ThreadId =
        serde_json::from_value(value.get("threadId")?.clone()).ok()?;
    let listed = value.get("devices")?.as_array()?;
    if listed.len() > MAX_CHILD_MACHINE_DEVICES {
        return None;
    }
    let devices = listed
        .iter()
        .map(|d| {
            d.as_str()
                .filter(|d| !d.is_empty() && d.len() <= 256)
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    Some((sub_id.to_owned(), thread_id, devices))
}

async fn upgrade_thread(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(device_id) = app.host.peer_device_id(&peer.node_id) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if !thread_peer_allowed(&app, &peer, &device_id) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| thread_peer_connection(socket, app, peer, device_id))
}

async fn thread_peer_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
) {
    // Subscribe before the check, so a revocation between upgrade and connection is observed.
    let mut members = app.access.subscribe_members();
    let (mut sink, mut stream) = socket.split();
    if !thread_peer_allowed(&app, &peer, &device_id) {
        let _ = sink.close().await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        let _ = sink.close().await;
        return;
    };
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    send(
        &tx,
        HostFrame::MeshHello {
            hello: hello_for_host(app.host.as_ref()),
            machine,
        },
    );
    let mut subs: HashMap<String, super::Sub> = HashMap::new();
    let mut pages = tokio::task::JoinSet::new();
    // (subId, threadId) pairs whose child_machines ask was answered on this connection (never
    // cleared; at most MAX_CHILD_MACHINE_ASKS), and each live subscription's own sender.
    let mut children_answered: std::collections::HashSet<(String, goat2_contracts::ThreadId)> =
        std::collections::HashSet::new();
    let mut sub_txs: HashMap<String, Tx> = HashMap::new();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        if !thread_peer_allowed(&app, &peer, &device_id) {
            break;
        }
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break; }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    // A peer showing one of this host's threads asks for every machine the thread
                    // launched children on (MESH_CAP_UI_THREAD_CHILD_MACHINES; this connection already
                    // holds ReadThreads). Peer-only: a UI connection never sends or receives it.
                    Message::Text(text) if child_machines_ask(&text).is_some() => {
                        let Some((sub_id, thread_id, devices)) = child_machines_ask(&text) else { continue };
                        // Only for a live subscription of this stream, through that subscription's own
                        // byte-capped queue (dropped over the cap, never the connection's queue).
                        let Some(sub_tx) = sub_txs.get(&sub_id) else { continue };
                        // At most once per (subId, threadId) for the life of the connection (never
                        // cleared by a re-subscribe or unsubscribe), at most MAX_CHILD_MACHINE_ASKS pairs.
                        let key = (sub_id.clone(), thread_id.clone());
                        if children_answered.contains(&key) { continue; }
                        if children_answered.len() >= MAX_CHILD_MACHINE_ASKS {
                            error(sub_tx, Some(sub_id), None, "too_many_child_machine_asks", "too many child_machines asks on this stream");
                            continue;
                        }
                        children_answered.insert(key);
                        let machines = app.host.thread_child_machines(&thread_id, &devices);
                        send(sub_tx, serde_json::json!({"type": "thread_child_machines", "subId": sub_id, "threadId": thread_id, "machines": machines}));
                    }
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeThread { sub_id, thread_id, machine: None, after, compact_window, max_turns, max_bytes, accept_batches, include_inherited }) => {
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many thread subscriptions on this stream");
                                continue;
                            }
                            subs.remove(&sub_id);
                            let host = app.host.clone();
                            let sub_tx = tx.for_subscription();
                            sub_txs.insert(sub_id.clone(), sub_tx.clone());
                            let live = sub_tx.live.clone();
                            let id = sub_id.clone();
                            let (resync_tx, resync_rx) = mpsc::unbounded_channel();
                            let budget = super::TailBudget::from_subscribe(compact_window, max_turns, max_bytes);
                            let coalesce = super::Coalesce { every: app.options.coalesce, bytes: app.options.coalesce_bytes };
                            let handle = tokio::spawn(async move {
                                super::thread(host, sub_tx, id, thread_id, after, budget, accept_batches == Some(true), include_inherited == Some(true), resync_rx, coalesce, false).await
                            });
                            subs.insert(sub_id, super::Sub::new(handle, Some(resync_tx), live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => { subs.remove(&sub_id); sub_txs.remove(&sub_id); }
                        Ok(ClientFrame::ResyncItem { sub_id, item_id }) => {
                            if let Some(sender) = subs.get(&sub_id).and_then(|s| s.resync.as_ref()) { let _ = sender.send(item_id); }
                        }
                        Ok(ClientFrame::ReadPage { req_id, thread_id, machine: None, before, limit, include_inherited, inherited_cursor }) => {
                            if limit == 0 || limit > 500 {
                                error(&tx, None, Some(req_id), "bad_frame", "limit must be between 1 and 500");
                                continue;
                            }
                            if inherited_cursor.is_some() && include_inherited != Some(true) {
                                error(&tx, None, Some(req_id), "bad_frame", "inherited cursor requires opt-in");
                                continue;
                            }
                            while pages.try_join_next().is_some() {}
                            if pages.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, None, Some(req_id), "busy", "too many page reads on this stream");
                                continue;
                            }
                            let store = app.host.store();
                            let page_tx = tx.clone();
                            pages.spawn(async move {
                                let id = thread_id.clone();
                                let result = tokio::task::spawn_blocking(move || super::local_page(store.as_ref(), &id, before, limit, include_inherited, inherited_cursor)).await;
                                match result {
                                    Ok(Ok((lines, has_more, inherited_history))) => {
                                        let room = page_tx.has_burst_room();
                                        send(&page_tx, HostFrame::Page { machine: None, req_id, thread_id, lines, has_more, inherited_history });
                                        if room { page_tx.burst_done(); }
                                    }
                                    Ok(Err(e)) => error(&page_tx, None, Some(req_id), "store_error", e),
                                    Err(e) => error(&page_tx, None, Some(req_id), "store_error", e),
                                }
                            });
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                let len = out.len();
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let write = sink.send(Message::Text(out.into_text().into()));
                tokio::pin!(write);
                let sent = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break None; }
                        }
                        _ = timer.tick() => {
                            if !thread_peer_allowed(&app, &peer, &device_id)
                                || last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break None; }
                        }
                        result = &mut write => break Some(result),
                    }
                };
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if !matches!(sent, Some(Ok(()))) { break; }
                // A finished write proves the peer is still reading: under a steady stream the biased select
                // can starve the ping timer, so a busy, healthy view must not time out for lack of pongs.
                last_seen = Instant::now();
            }
            _ = pages.join_next(), if !pages.is_empty() => {}
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break; }
                send(&tx, HostFrame::Ping { at: crate::util::now_rfc3339() });
            }
        }
    }
    drop(subs);
    drop(pages);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

async fn peer_connection(socket: WebSocket, app: PeerApp, peer: Arc<Peer>) {
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    // the first frame, exactly once: this host's mesh_hello (contract HostFrame::MeshHello); a host that does not
    // know its own machine yet serves no peer
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(node = %peer.node_id, "peer stream closed: this host's machine id is not known yet");
        let _ = sink.close().await;
        return;
    };
    send(
        &tx,
        HostFrame::MeshHello {
            hello: this_hello(),
            machine,
        },
    );
    let mut subs: HashMap<String, super::Sub> = HashMap::new();
    let mut members = app.access.subscribe_members();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeCards { sub_id, .. })
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS =>
                        {
                            error(&tx, Some(sub_id), None, "bad_frame", "too many card subscriptions on this stream");
                        }
                        Ok(ClientFrame::SubscribeCards { sub_id, after, .. }) => {
                            tracing::info!(node = %peer.node_id, sub = %sub_id, "peer subscribed to cards");
                            // The old subscription's task stops and its queued frames are skipped.
                            subs.remove(&sub_id);
                            let (host, sub_tx, id) = (app.host.clone(), tx.for_subscription(), sub_id.clone());
                            let live = sub_tx.live.clone();
                            // includeRemote is forced off: a peer gets this host's own cards only
                            let handle = tokio::spawn(async move { cards(host, sub_tx, id, after, None, None).await });
                            subs.insert(sub_id, super::Sub::new(handle, None, live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            if subs.remove(&sub_id).is_some() {
                                tracing::info!(node = %peer.node_id, sub = %sub_id, "peer unsubscribed");
                            }
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                // the UI's backfill signal; a peer's cards do not start host work
                if out.is(AFTER_CARDS_SENT) {
                    continue;
                }
                let len = out.len();
                // An ended subscription's frame is not written.
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let sent = sink.send(Message::Text(out.into_text().into())).await;
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if sent.is_err() {
                    break;
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadCards) {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                send(&tx, HostFrame::Ping { at: crate::util::now_rfc3339() });
            }
        }
    }
    // Every subscription's task stops with the stream.
    drop(subs);
    let _ = sink.close().await;
}

async fn upgrade_rpc(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ManageSettings)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| Box::pin(rpc_connection(socket, app, peer)))
}

/// Maximum time a `/mesh/rpc` socket write may block before closing the stalled peer stream.
const PEER_RPC_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
struct BadPeerRpcDiagnostic {
    req_id: Option<String>,
    op: Option<&'static str>,
    frame_type: Option<String>,
    reason: &'static str,
}

const KNOWN_PEER_RPC_OPS: &[&str] = &[
    "ui_new_thread_options",
    "ui_list_refs",
    "ui_start_thread",
    "ui_thread_control",
    "ui_thread_panel",
    "ui_settings",
    "ui_projects",
    "ui_patch_provider_instance",
    "ui_provider_flow",
    "opencodex_child_sync",
    "fleet_update_report",
    "machine_drain",
    "fleet_update_apply",
    "ui_attachment_offer",
    "ui_attachment_chunk",
    "ui_asset_open",
    "ui_asset_read",
    "agent_attachment_prepare",
    "agent_attachment_offer",
    "agent_attachment_chunk",
    "artifact_open",
    "artifact_read",
    "artifact_put_begin",
    "artifact_put_chunk",
    "ui_artifact_read",
    "launch_thread",
    "send_thread",
    "read_thread",
    "read_thread_options",
    "list_threads",
    "status_thread",
    "wait_thread",
    "stop_thread",
    "cancel_thread",
    "interrupt_thread",
    "organize_thread",
    "resend_thread",
    "decision_list",
    "decision_read",
    "decision_answer",
    "deliver_origin_report",
];

fn safe_peer_rpc_op(value: Option<&serde_json::Value>) -> Option<&'static str> {
    let raw = value.and_then(serde_json::Value::as_str)?;
    KNOWN_PEER_RPC_OPS.iter().copied().find(|&op| op == raw)
}

/// Structural metadata only (used for `frame.type` on known frame-carrying peer RPC ops).
fn safe_snake_identifier(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .filter(|s| {
            !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .map(str::to_owned)
}

/// Maps a `PeerRpcRequest` deserialization error to a fixed, secret-free diagnostic label.
/// Never echoes raw JSON text, field values, unknown key names, or unknown variant names.
fn classify_peer_rpc_bad_frame_error(err: &serde_json::Error) -> &'static str {
    use serde_json::error::Category;
    match err.classify() {
        Category::Syntax | Category::Eof | Category::Io => return "invalid_json",
        Category::Data => {}
    }
    let msg = err.to_string();
    for known in [
        "unknown UI command field",
        "unsupported UI command",
        "expected UI command",
        "remove_worktree requires threadId",
        "only a side chat start is a UI command",
        "invalid answer_secret_request",
        "unknown asset URL request field",
        "unsupported asset URL request",
        "expected asset URL request",
        "asset URL request without a thread",
        "expected UI panel frame",
        "missing UI panel frame type",
        "unsupported UI panel frame",
        "peer panel frame must not carry machine",
        "peer panel frame requires threadId",
        "expected UI project frame",
        "missing UI project frame type",
        "unsupported UI project frame",
        "peer project frame must not carry machine",
        "expected UI settings frame",
        "missing UI settings frame type",
        "unsupported UI settings frame",
        "peer settings frame must not carry machine",
        "invalid UI settings frame",
        "expected provider step frame",
        "missing provider step frame type",
        "unsupported provider step frame",
        "peer provider step frame must not carry machine",
        "invalid provider step frame",
    ] {
        if msg.starts_with(known) {
            return known;
        }
    }
    if msg.starts_with("missing field ") {
        "missing_field"
    } else if msg.starts_with("unknown field ") {
        "unknown_field"
    } else if msg.starts_with("unknown variant ") {
        "unknown_variant"
    } else if msg.starts_with("invalid type:") {
        "invalid_type"
    } else if msg.starts_with("invalid value:") {
        "invalid_value"
    } else if msg.starts_with("invalid length") {
        "invalid_length"
    } else {
        "decode_failed"
    }
}

fn inspect_bad_peer_rpc_frame(text: &str, err: Option<&serde_json::Error>) -> BadPeerRpcDiagnostic {
    let parsed = serde_json::from_str::<serde_json::Value>(text).ok();
    let req_id = parsed
        .as_ref()
        .and_then(|v| v.get("reqId"))
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= 256)
        .map(str::to_owned);
    let body = parsed.as_ref().and_then(|v| v.get("body"));
    let op = safe_peer_rpc_op(body.and_then(|b| b.get("op")));
    let frame_type = if matches!(
        op,
        Some(
            "ui_thread_control"
                | "ui_thread_panel"
                | "ui_settings"
                | "ui_projects"
                | "ui_provider_flow"
                | "ui_asset_open"
        )
    ) {
        safe_snake_identifier(
            body.and_then(|b| b.get("frame"))
                .and_then(|f| f.get("type")),
        )
    } else {
        None
    };
    let reason = match err {
        Some(err) => classify_peer_rpc_bad_frame_error(err),
        None => "invalid_req_id",
    };
    BadPeerRpcDiagnostic {
        req_id,
        op,
        frame_type,
        reason,
    }
}

/// Extracts a bounded, non-blank `reqId` from raw peer request JSON so parse-error replies
/// (`bad_frame` / `invalid_request`) correlate back to the caller instead of leaving it hanging.
fn extract_peer_req_id(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()?
        .get("reqId")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= 256)
        .map(str::to_owned)
}

/// Whether an already-admitted `/mesh/rpc` request mutates remote state and must finish settling
/// its durable dedupe/receipt record even if the peer stream disconnects before the reply is sent.
///
/// Exhaustive match (no wildcard arm) so new mutating UI RPCs cannot be accidentally aborted on
/// stream teardown.
fn is_mutating_peer_rpc(body: &crate::mcp::remote_dispatch::PeerRpcBody) -> bool {
    use crate::mcp::remote_dispatch::PeerRpcBody;
    match body {
        PeerRpcBody::UiStartThread { .. }
        | PeerRpcBody::UiThreadControl { .. }
        | PeerRpcBody::UiPatchProviderInstance { .. }
        // A chunk hands bytes to an upload in progress: it finishes (bounded by its own timeouts)
        // so the transfer it belongs to ends with its PUT, never left waiting for its idle timeout
        // by a stream that closed under it.
        | PeerRpcBody::UiAttachmentChunk { .. }
        // An agent's chunk, likewise (lane AT).
        | PeerRpcBody::AgentAttachmentChunk { .. }
        // An artifact chunk writes into its put session's part file (lane AT PR 4): it finishes.
        | PeerRpcBody::ArtifactPutChunk { .. }
        // Holds this machine's admission until OpenCodex ends: never cut by a closing stream.
        | PeerRpcBody::OpencodexChildSync { .. }
        // A drain transition persists once started (#4438): a closing stream never leaves it half done.
        | PeerRpcBody::MachineDrain { .. }
        // Installs updates on this machine (an installer stopped midway can break the install): it finishes even if
        // the asking machine's stream closes.
        | PeerRpcBody::FleetUpdateApply { .. } => true,
        PeerRpcBody::UiThreadPanel { frame, .. } => super::remote_panel::is_mutating_panel_frame(frame),
        PeerRpcBody::UiSettings { frame } => {
            goat2_host_peer::remote_settings::is_mutating_settings_frame(frame)
        }
        // Lane RP: a peer's open or create of a project finishes even if the stream closes.
        PeerRpcBody::UiProjects { frame } => {
            goat2_host_peer::remote_projects::is_mutating_projects_frame(frame)
        }
        PeerRpcBody::UiProviderFlow { frame } => {
            goat2_host_peer::remote_settings::is_mutating_provider_flow_frame(frame)
        }
        PeerRpcBody::UiNewThreadOptions {}
        | PeerRpcBody::UiListRefs { .. }
        // Reads this machine's updates; an answer nobody waits for changes nothing.
        | PeerRpcBody::FleetUpdateReport { .. }
        | PeerRpcBody::UiAttachmentOffer { .. }
        | PeerRpcBody::AgentAttachmentPrepare { .. }
        | PeerRpcBody::AgentAttachmentOffer { .. }
        | PeerRpcBody::ArtifactOpen { .. }
        | PeerRpcBody::ArtifactRead { .. }
        | PeerRpcBody::ArtifactPutBegin { .. }
        | PeerRpcBody::UiAssetOpen { .. }
        | PeerRpcBody::UiAssetRead { .. }
        | PeerRpcBody::UiArtifactRead { .. }
        | PeerRpcBody::LaunchThread { .. }
        | PeerRpcBody::SendThread { .. }
        | PeerRpcBody::ReadThread { .. }
        | PeerRpcBody::ReadThreadOptions { .. }
        | PeerRpcBody::ListThreads { .. }
        | PeerRpcBody::StatusThread { .. }
        | PeerRpcBody::WaitThread { .. }
        | PeerRpcBody::StopThread { .. }
        | PeerRpcBody::CancelThread { .. }
        | PeerRpcBody::InterruptThread { .. }
        | PeerRpcBody::OrganizeThread { .. }
        | PeerRpcBody::ResendThread { .. }
        | PeerRpcBody::DecisionList { .. }
        | PeerRpcBody::DecisionRead { .. }
        | PeerRpcBody::DecisionAnswer { .. }
        | PeerRpcBody::DeliverOriginReport { .. } => false,
    }
}

async fn rpc_connection(socket: WebSocket, app: PeerApp, peer: Arc<Peer>) {
    use crate::mcp::remote_dispatch::{PeerRpcRequest, PeerRpcResponse};
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE checking membership so a revocation between upgrade and hello cannot be missed.
    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ManageSettings)
    {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(node = %peer.node_id, "peer rpc stream closed: this host's machine id is not known yet");
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };
    let hello = HostFrame::MeshHello {
        hello: hello_for_host(app.host.as_ref()),
        machine,
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };

    // Dedicated writer task with bounded per-frame write timeout so a slow/stalled peer can never
    // block membership revocation, ping checks, or host shutdown.
    let (out_tx, mut out_rx) = mpsc::channel::<String>(MAX_PEER_RPC_IN_FLIGHT * 2 + 2);
    if out_tx.try_send(hello_text).is_err() {
        return;
    }
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            match tokio::time::timeout(
                PEER_RPC_WRITE_TIMEOUT,
                sink.send(Message::Text(text.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        let _ = writer_done_tx.send(());
    });

    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_RPC_IN_FLIGHT));
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let mut in_flight = Vec::<(tokio::task::AbortHandle, PeerCapability)>::new();

    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let req = match serde_json::from_str::<PeerRpcRequest>(&text) {
                            Ok(req) if !req.req_id.trim().is_empty() && req.req_id.len() <= 256 => req,
                            result => {
                                let diag = inspect_bad_peer_rpc_frame(&text, result.as_ref().err());
                                tracing::warn!(
                                    node = %peer.node_id,
                                    req_id = %diag.req_id.as_deref().unwrap_or(""),
                                    op = diag.op.unwrap_or(""),
                                    frame_type = %diag.frame_type.as_deref().unwrap_or(""),
                                    reason = diag.reason,
                                    "rejected invalid peer RPC request"
                                );
                                let resp = PeerRpcResponse::err(
                                    diag.req_id.unwrap_or_default(),
                                    crate::api::ErrorCode::InvalidRequest,
                                    "bad_frame",
                                    "Invalid peer RPC request",
                                    false,
                                );
                                if let Ok(encoded) = serde_json::to_string(&resp)
                                    && out_tx.try_send(encoded).is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                        };
                        // Exhaustive capability classification: person-origin UI launch/discovery/
                        // control/panel/attachment/asset operations require ControlThreads,
                        // settings/provider operations require ManageSettings, fleet child sync
                        // requires RemoteUpdate, and agent-origin operations require RemoteDispatch.
                        let capability =
                            goat2_host_peer::access::required_peer_rpc_capability(&req.body);
                        let is_mutating_ui_control = is_mutating_peer_rpc(&req.body);
                        if !app
                            .access
                            .peer_may(&peer.node_id, capability)
                        {
                            // A worker still admitted to this RPC stream can receive a definite
                            // refusal. Dropping the stream makes the sender report unknown_outcome.
                            if let crate::mcp::remote_dispatch::PeerRpcBody::UiThreadControl { frame, .. } = &req.body
                                && goat2_host_peer::thread_commands::requires_manage_threads(frame)
                                && app.access.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
                            {
                                let denied = PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::PermissionDenied,
                                    "not_allowed", goat2_host_peer::thread_commands::MANAGE_THREADS_DENIED, false);
                                let Ok(encoded) = serde_json::to_string(&denied) else { break };
                                if out_tx.try_send(encoded).is_err() { break; }
                                continue;
                            }
                            // Likewise a drain change from a peer this machine does not trust with its settings
                            // (#4438): a definite refusal, so the sender reports it instead of an unknown outcome.
                            if matches!(req.body, crate::mcp::remote_dispatch::PeerRpcBody::MachineDrain { .. }) {
                                let denied = PeerRpcResponse::err(req.req_id, crate::api::ErrorCode::PermissionDenied,
                                    "not_allowed", "Only a full peer may change this machine's drain state", false);
                                let Ok(encoded) = serde_json::to_string(&denied) else { break };
                                if out_tx.try_send(encoded).is_err() { break; }
                                continue;
                            }
                            tracing::info!(
                                node = %peer.node_id,
                                ?capability,
                                "peer lacks required capability before frame dispatch: closing rpc stream"
                            );
                            break;
                        }
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            let resp = PeerRpcResponse::err(
                                req.req_id,
                                crate::api::ErrorCode::ResourceExhausted,
                                "too_many_requests",
                                "Too many in-flight peer RPC requests on this stream",
                                true,
                            );
                            if let Ok(encoded) = serde_json::to_string(&resp)
                                && out_tx.try_send(encoded).is_err()
                            {
                                break;
                            }
                            continue;
                        };
                        let host = app.host.clone();
                        let peer = peer.clone();
                        let access = app.access.clone();
                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            let resp =
                                Box::pin(host.handle_peer_rpc_with_access(&peer, req, &access))
                                    .await;
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerRpcResponse::err(
                                    resp.req_id,
                                    crate::api::ErrorCode::Internal,
                                    "payload_too_large",
                                    "Peer RPC response exceeded maximum frame size",
                                    false,
                                ))
                                .unwrap_or_default(),
                                Err(_) => return,
                            };
                            let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, tx.send(encoded)).await;
                        }).abort_handle();
                        in_flight.retain(|(h, _)| !h.is_finished());
                        // A person command already admitted must finish its local dedupe record even
                        // if this stream closes before the reply. Otherwise a same-key retry of a
                        // stop or answer could execute twice after an uncertain outcome.
                        if !is_mutating_ui_control {
                            in_flight.push((handle, capability));
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err()
                    || (!app.access.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
                        && !app.access.peer_may(&peer.node_id, PeerCapability::ControlThreads)
                        && !app.access.peer_may(&peer.node_id, PeerCapability::ManageSettings))
                {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its rpc stream is closed");
                    break;
                }
                in_flight.retain(|(handle, cap)| {
                    if app.access.peer_may(&peer.node_id, *cap) {
                        true
                    } else {
                        handle.abort();
                        false
                    }
                });
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && out_tx.try_send(ping).is_err()
                {
                    break;
                }
            }
        }
    }
    for (h, _) in in_flight {
        h.abort();
    }
    writer.abort();
}

async fn upgrade_remote_update(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteUpdate)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(coordinator) = app.host.remote_update() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(machine) = app.host.this_machine() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| remote_update_connection(socket, app, peer, machine, coordinator))
}

async fn remote_update_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    coordinator: Arc<crate::remote_update::RemoteUpdateCoordinator>,
) {
    use crate::remote_update::RemoteUpdateCaller;
    use crate::remote_update_dispatch::{
        RemoteUpdateRequest, RemoteUpdateResponse, execute_remote_update_request,
    };

    let (mut sink, mut stream) = socket.split();
    // Subscribe before re-checking membership so revocation racing with upgrade cannot be missed.
    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteUpdate)
    {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let hello = HostFrame::MeshHello {
        hello: hello_for_host(app.host.as_ref()),
        machine,
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };
    if tokio::time::timeout(
        PEER_RPC_WRITE_TIMEOUT,
        sink.send(Message::Text(hello_text.into())),
    )
    .await
    .is_err()
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        return;
    }

    let executor = app.host.remote_update_executor();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );

    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let has_cap = app.access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate);
                        let is_self = peer.node_id == app.access.self_id();
                        let revoked = !has_cap && !is_self;
                        let caller = RemoteUpdateCaller::mesh_peer(
                            peer.node_id.clone(),
                            has_cap,
                            is_self,
                            false,
                            revoked,
                        );
                        let resp = match serde_json::from_str::<RemoteUpdateRequest>(&text) {
                            Ok(req) => {
                                execute_remote_update_request(
                                    &coordinator,
                                    Arc::clone(&executor),
                                    &caller,
                                    req,
                                )
                                .await
                            }
                            Err(err) => RemoteUpdateResponse::err(
                                extract_peer_req_id(&text),
                                crate::api::ErrorCode::InvalidRequest,
                                "invalid_request",
                                format!("invalid peer remote update request: {err}"),
                            ),
                        };
                        let Ok(encoded) = serde_json::to_string(&resp) else {
                            break;
                        };
                        if tokio::time::timeout(
                            PEER_RPC_WRITE_TIMEOUT,
                            sink.send(Message::Text(encoded.into())),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate) {
                    tracing::info!(node = %peer.node_id, "peer lost remote_update access: closing stream");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && tokio::time::timeout(
                        PEER_RPC_WRITE_TIMEOUT,
                        sink.send(Message::Text(ping.into())),
                    )
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

async fn upgrade_mux(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer mux refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| mux_connection(socket, app, peer, machine))
}

/// Maximum time a `/mesh/mux` socket write may block before closing the stalled peer stream.
const PEER_MUX_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn mux_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
) {
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE checking membership so a revocation between upgrade and hello cannot be missed.
    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, sink.close()).await;
        return;
    };

    let (out_tx, mut out_rx) = mpsc::channel::<String>(MAX_PEER_MUX_IN_FLIGHT * 2 + 2);
    if out_tx.try_send(hello_text).is_err() {
        return;
    }
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            match tokio::time::timeout(
                PEER_MUX_WRITE_TIMEOUT,
                sink.send(Message::Text(text.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        let _ = writer_done_tx.send(());
    });

    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_MUX_IN_FLIGHT));
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let mut in_flight = Vec::<tokio::task::AbortHandle>::new();

    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let req = match serde_json::from_str::<PeerMuxRequest>(&text) {
                            Ok(req) if !req.req_id.trim().is_empty() && req.req_id.len() <= 256 => req,
                            _ => {
                                let resp = PeerMuxResponse {
                                    req_id: extract_peer_req_id(&text).unwrap_or_default(),
                                    ok: false,
                                    status: None,
                                    live_heads: None,
                                    error: Some("Invalid peer mux request".to_owned()),
                                };
                                if let Ok(encoded) = serde_json::to_string(&resp)
                                    && out_tx.try_send(encoded).is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                        };
                        // Re-check ReadHostStatus per frame so a request read in the same select!
                        // poll as a revocation or role demotion is never dispatched.
                        if !app
                            .access
                            .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
                        {
                            tracing::info!(
                                node = %peer.node_id,
                                "peer lost host_status access before mux frame dispatch: closing mux stream"
                            );
                            break;
                        }
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            let resp = PeerMuxResponse {
                                req_id: req.req_id,
                                ok: false,
                                status: None,
                                live_heads: None,
                                error: Some("Too many in-flight peer mux requests on this stream".to_owned()),
                            };
                            if let Ok(encoded) = serde_json::to_string(&resp)
                                && out_tx.try_send(encoded).is_err()
                            {
                                break;
                            }
                            continue;
                        };
                        let host = app.host.clone();
                        let access = app.access.clone();
                        let machine = machine.clone();
                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            let resp = match req.op {
                                PeerMuxOp::HostStatus => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    status: Some(build_peer_host_status_with_telemetry(
                                        host.as_ref(),
                                        machine,
                                        access.reported_drain_state(),
                                        None,
                                    )),
                                    live_heads: None,
                                    error: None,
                                },
                                PeerMuxOp::Ping => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    status: None,
                                    live_heads: None,
                                    error: None,
                                },
                                PeerMuxOp::LiveHeads => match host.live_heads_digest() {
                                    Some(digest) => PeerMuxResponse {
                                        req_id: req.req_id,
                                        ok: true,
                                        status: None,
                                        live_heads: Some(digest),
                                        error: None,
                                    },
                                    None => PeerMuxResponse {
                                        req_id: req.req_id,
                                        ok: false,
                                        status: None,
                                        live_heads: None,
                                        error: Some("Live heads are not known on this host yet".to_owned()),
                                    },
                                },
                            };
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerMuxResponse {
                                    req_id: resp.req_id,
                                    ok: false,
                                    status: None,
                                    live_heads: None,
                                    error: Some("Peer mux response exceeded maximum frame size".to_owned()),
                                })
                                .unwrap_or_default(),
                                Err(_) => return,
                            };
                            let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, tx.send(encoded)).await;
                        })
                        .abort_handle();
                        in_flight.retain(|h| !h.is_finished());
                        in_flight.push(handle);
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadHostStatus) {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its mux stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && out_tx.try_send(ping).is_err()
                {
                    break;
                }
            }
        }
    }
    for h in in_flight {
        h.abort();
    }
    writer.abort();
}

/// Maximum time a `/mesh/search` peer stream may remain open waiting for one request/reply cycle.
const PEER_SEARCH_SERVER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn upgrade_search(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::SearchThreads)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer search refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(index) = app.host.search_index() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| search_connection(socket, app, peer, machine, index))
}

async fn wait_search_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::SearchThreads) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

async fn search_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    index: Arc<crate::search::SearchIndex>,
) {
    use crate::search::federated::{PeerSearchRequest, PeerSearchResponse};

    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::SearchThreads)
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        return;
    }

    let deadline = tokio::time::Instant::now() + PEER_SEARCH_SERVER_TIMEOUT;
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };

    let exchange = async {
        socket.send(Message::Text(hello_text.into())).await?;

        let req_text = loop {
            match socket.recv().await {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Ping(payload))) => {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => return Ok::<(), axum::Error>(()),
                Some(Ok(_)) => continue,
                Some(Err(err)) => return Err(err),
            }
        };

        let response = match serde_json::from_str::<PeerSearchRequest>(&req_text) {
            Ok(wire_req) => match wire_req.into_local_request() {
                Ok(local_req) => {
                    // Anti-loop invariant: peer search ALWAYS queries the local index only,
                    // never fanning out to other peers, and is bounded by the shared search
                    // concurrency gate (`SEARCHES_IN_FLIGHT`) so peers cannot flood blocking threads.
                    match app.search_gate.admit() {
                        Some(admitted) => match admitted.slot().await {
                            Some(_permit) => {
                                match crate::search::run_search(index, local_req).await {
                                    Ok(results) => PeerSearchResponse::ok(machine.clone(), results),
                                    Err(err) => {
                                        tracing::warn!(
                                            node = %peer.node_id,
                                            %err,
                                            "peer local search failed"
                                        );
                                        PeerSearchResponse::err(
                                            Some(machine.clone()),
                                            "local thread search failed",
                                        )
                                    }
                                }
                            }
                            None => PeerSearchResponse::err(
                                Some(machine.clone()),
                                "peer search unavailable",
                            ),
                        },
                        None => PeerSearchResponse::err(
                            Some(machine.clone()),
                            "too many peer searches in flight; try again",
                        ),
                    }
                }
                Err(reason) => PeerSearchResponse::err(Some(machine.clone()), reason),
            },
            Err(_) => PeerSearchResponse::err(Some(machine.clone()), "invalid search request"),
        };

        let payload_text = match serde_json::to_string(&response) {
            Ok(text) if text.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => text,
            Ok(_) => {
                tracing::warn!(
                    node = %peer.node_id,
                    "peer search payload exceeded host frame cap"
                );
                serde_json::to_string(&PeerSearchResponse::err(
                    Some(machine),
                    "search response exceeded maximum frame size",
                ))
                .unwrap_or_default()
            }
            Err(_) => return Ok(()),
        };

        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok(())
    };

    tokio::select! {
        _ = tokio::time::timeout_at(deadline, exchange) => {}
        () = wait_search_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost search_threads access mid-query: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

#[cfg(test)]
mod peer_terminal_gate_tests {
    use super::*;

    #[test]
    fn peer_terminal_input_gate_stops_on_overflow_and_resumes_only_after_drain() {
        let (tx, mut rx) = mpsc::channel::<PeerTerminalInput>(2);
        let mut gate = PeerTerminalInputGate::new(tx);

        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"part1".to_vec(),
            }),
            PeerEnqueueOutcome::Enqueued
        );
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"part2".to_vec(),
            }),
            PeerEnqueueOutcome::Enqueued
        );
        // 3rd frame overflows: latches stopped state and triggers one INPUT_OVERFLOW notice.
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"part3".to_vec(),
            }),
            PeerEnqueueOutcome::Overflowed
        );

        // Even if one slot frees up, trailing newline MUST remain suppressed (never partial paste!).
        let _ = rx.try_recv().unwrap();
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"\n".to_vec(),
            }),
            PeerEnqueueOutcome::Suppressed
        );

        // Resubscribe before full drain marks resume pending; still suppressed until fully drained.
        gate.resume_input("t1");
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"still-blocked".to_vec(),
            }),
            PeerEnqueueOutcome::Suppressed
        );

        // Once completely drained, the next input after resume_input succeeds.
        let _ = rx.try_recv().unwrap();
        assert!(gate.drained());
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"fresh-cmd\n".to_vec(),
            }),
            PeerEnqueueOutcome::Enqueued
        );
    }
    #[test]
    fn bad_peer_rpc_diagnostic_identifies_frame_and_never_leaks_secrets() {
        use goat2_host_peer::rpc::PeerRpcRequest;
        let bad_send = serde_json::json!({
            "reqId": "req-1",
            "body": {
                "op": "ui_thread_control",
                "frame": {
                    "type": "send_input",
                    "reqId": "r",
                    "clientRequestId": "c",
                    "threadId": "t",
                    "text": "hi",
                    "mode": "followup",
                    "bogusField": true
                }
            }
        })
        .to_string();
        let err = serde_json::from_str::<PeerRpcRequest>(&bad_send).unwrap_err();
        let diag = inspect_bad_peer_rpc_frame(&bad_send, Some(&err));
        assert_eq!(diag.req_id.as_deref(), Some("req-1"));
        assert_eq!(diag.op, Some("ui_thread_control"));
        assert_eq!(diag.frame_type.as_deref(), Some("send_input"));
        assert_eq!(diag.reason, "unknown UI command field");

        // Provider-step, panel, and project custom deserializer errors preserve exact labels.
        let bad_provider = serde_json::json!({
            "reqId": "req-pf",
            "body": {
                "op": "ui_provider_flow",
                "frame": {
                    "type": "provider_auth_start",
                    "reqId": "r",
                    "clientRequestId": "c",
                    "instanceId": "codex",
                    "machine": { "nodeId": "n", "name": "N" }
                }
            }
        })
        .to_string();
        let err = serde_json::from_str::<PeerRpcRequest>(&bad_provider).unwrap_err();
        let diag = inspect_bad_peer_rpc_frame(&bad_provider, Some(&err));
        assert_eq!(diag.op, Some("ui_provider_flow"));
        assert_eq!(diag.frame_type.as_deref(), Some("provider_auth_start"));
        assert_eq!(
            diag.reason,
            "peer provider step frame must not carry machine"
        );

        // Invalid reqId reports invalid_req_id without echoing invalid id text.
        let blank_req = serde_json::json!({
            "reqId": "   ",
            "body": { "op": "ui_new_thread_options" }
        })
        .to_string();
        let diag = inspect_bad_peer_rpc_frame(&blank_req, None);
        assert_eq!(diag.req_id, None);
        assert_eq!(diag.op, Some("ui_new_thread_options"));
        assert_eq!(diag.reason, "invalid_req_id");

        // Secrets (including lowercase snake_case secrets in body.op) must never appear in diagnostics.
        let canary = "CANARY-SECRET-VALUE";
        let lower_canary = "canary_secret_value";
        for raw in [
            format!(r#"{{"reqId":"r-mal","body":"{canary}"#),
            serde_json::json!({
                "reqId": "r-sec-1",
                "body": {
                    "op": "ui_thread_control",
                    "frame": {
                        "type": "answer_secret_request",
                        "reqId": "r",
                        "clientRequestId": "c",
                        "threadId": "t",
                        "requestId": "q",
                        "answer": canary
                    }
                }
            })
            .to_string(),
            serde_json::json!({
                "reqId": "r-sec-2",
                "body": {
                    "op": "ui_thread_control",
                    "frame": {
                        "type": "answer_secret_request",
                        "reqId": "r",
                        "clientRequestId": "c",
                        "threadId": "t",
                        "requestId": "q",
                        "answer": { "type": "save", "secret": [canary] }
                    }
                }
            })
            .to_string(),
            serde_json::json!({
                "reqId": "r-sec-3",
                "body": {
                    "op": canary,
                    "frame": { "type": canary }
                }
            })
            .to_string(),
            serde_json::json!({
                "reqId": "r-sec-lower-op",
                "body": {
                    "op": lower_canary,
                    "frame": { "type": lower_canary }
                }
            })
            .to_string(),
            serde_json::json!({
                "reqId": "r-sec-4",
                canary: true,
                "body": { "op": "ui_new_thread_options" }
            })
            .to_string(),
        ] {
            let err = serde_json::from_str::<PeerRpcRequest>(&raw).unwrap_err();
            let diag = inspect_bad_peer_rpc_frame(&raw, Some(&err));
            let formatted = format!("{diag:?}");
            assert!(
                !formatted.contains("CANARY") && !formatted.contains("canary_secret"),
                "diagnostic leaked secret canary for {raw}: {formatted}"
            );
        }
    }

    #[tokio::test]
    async fn rpc_connection_advertises_bot_model_policy_via_hello_for_host_and_accepts_send_input()
    {
        use std::collections::HashSet;
        use std::sync::Mutex;
        use std::time::Duration;

        use goat2_contracts::{MachineRef, ThreadId, TurnItem};
        use goat2_host_peer::rpc::{PeerRpcRequest, PeerRpcResponse};
        use goat2_host_store::LaneAStore;
        use serde_json::{Value, json};
        use tokio::sync::broadcast;
        use tokio_tungstenite::tungstenite::Message as ClientMessage;

        use crate::api::{
            BotProfile, CardUpdate, Command, CommandReply, Reason, StreamingItem, ThreadLive,
            WsHost, command_error,
        };

        struct PolicyPeerHost {
            store: Arc<dyn crate::store::ThreadStore>,
            cards_tx: broadcast::Sender<CardUpdate>,
            thread_tx: broadcast::Sender<ThreadLive>,
            policy_on: bool,
            dispatched: Arc<Mutex<Vec<String>>>,
        }

        #[async_trait::async_trait]
        impl WsHost for PolicyPeerHost {
            fn ui_token(&self) -> String {
                "t".into()
            }
            fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
                self.store.clone()
            }
            fn bots(&self) -> Vec<BotProfile> {
                Vec::new()
            }
            fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
                self.cards_tx.subscribe()
            }
            fn watch_thread(
                &self,
                _id: &ThreadId,
            ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
                (self.thread_tx.subscribe(), Vec::new())
            }
            fn live_streams(&self, _id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
                HashSet::new()
            }
            fn running_items(&self, _id: &ThreadId) -> Vec<Arc<TurnItem>> {
                Vec::new()
            }
            fn item_is_running(&self, _id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
                false
            }
            async fn command(&self, _command: Command) -> CommandReply {
                Err(command_error(Reason::NotAvailable, "unused"))
            }
            fn this_machine(&self) -> Option<MachineRef> {
                Some(MachineRef {
                    node_id: "self-host".into(),
                    name: "Self Host".into(),
                })
            }
            fn bot_model_policy(&self) -> bool {
                self.policy_on
            }
            async fn handle_peer_rpc_with_access(
                &self,
                _peer: &Peer,
                request: PeerRpcRequest,
                _access: &Arc<PeerAccess>,
            ) -> PeerRpcResponse {
                self.dispatched.lock().unwrap().push(request.req_id.clone());
                PeerRpcResponse::ok(request.req_id, json!({ "ok": true }))
            }
        }

        for policy_on in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
            let dispatched = Arc::new(Mutex::new(Vec::new()));
            let host: Arc<dyn WsHost> = Arc::new(PolicyPeerHost {
                store: Arc::new(store),
                cards_tx: broadcast::channel(8).0,
                thread_tx: broadcast::channel(8).0,
                policy_on,
                dispatched: dispatched.clone(),
            });
            let access = PeerAccess::new("self-host");
            access.set_members(BTreeSet::from([
                "self-host".to_owned(),
                "peer-a".to_owned(),
            ]));
            access.set_member_role("peer-a", PeerRole::Peer);

            let (tx, rx) = mpsc::channel(4);
            let server_task = tokio::spawn(serve_peers(
                rx,
                peer_router(host, access, WsOptions::default()),
            ));

            let (client, server) = tokio::io::duplex(1 << 16);
            tx.send((
                peer_io(Vec::new(), server),
                Peer {
                    node_id: "peer-a".into(),
                    name: "Travel Mac".into(),
                },
            ))
            .await
            .unwrap();
            let (mut ws, _) =
                tokio_tungstenite::client_async(format!("ws://peer{PEER_RPC_PATH}"), client)
                    .await
                    .expect("rpc upgrade");
            let hello_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let ClientMessage::Text(hello_text) = hello_msg else {
                panic!("expected text hello");
            };
            let hello: Value = serde_json::from_str(&hello_text).unwrap();
            assert_eq!(hello["type"], "mesh_hello");
            let caps = hello["hello"]["capabilities"].as_array().unwrap();
            let has_policy = caps
                .iter()
                .any(|c| c.as_str() == Some(goat2_contracts::BOT_MODEL_POLICY_CAPABILITY));
            assert_eq!(
                has_policy, policy_on,
                "rpc_connection mesh_hello BOT_MODEL_POLICY_CAPABILITY mismatch for policy_on={policy_on}: {hello}"
            );

            // Send a real `send_input` with `contextRecords` and `modelOverride` over `/mesh/rpc`.
            let req = json!({
                "reqId": "rpc-4450-ws",
                "body": {
                    "op": "ui_thread_control",
                    "frame": {
                        "type": "send_input",
                        "reqId": "r-1",
                        "clientRequestId": "c-1",
                        "threadId": "thr_1",
                        "text": "hello",
                        "mode": "followup",
                        "contextRecords": [
                            { "kind": "thread", "mentionId": "m_1", "threadId": "thr_2" }
                        ],
                        "modelOverride": {
                            "selection": { "instanceId": "codex", "model": "gpt-6.1-terra" }
                        }
                    }
                }
            });
            ws.send(ClientMessage::Text(req.to_string().into()))
                .await
                .unwrap();
            let resp_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let ClientMessage::Text(resp_text) = resp_msg else {
                panic!("expected text rpc response");
            };
            let resp: PeerRpcResponse = serde_json::from_str(&resp_text).unwrap();
            assert!(resp.ok, "send_input over /mesh/rpc failed: {resp:?}");
            assert_eq!(resp.req_id, "rpc-4450-ws");
            assert_eq!(
                dispatched.lock().unwrap().as_slice(),
                &["rpc-4450-ws".to_owned()]
            );

            let _ = ws.close(None).await;
            drop(ws);
            drop(tx);
            let _ = tokio::time::timeout(Duration::from_secs(5), server_task).await;
        }
    }
}

#[cfg(test)]
#[path = "peer_rpc_security_tests.rs"]
mod peer_rpc_security_tests;
