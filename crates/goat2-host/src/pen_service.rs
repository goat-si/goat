//! This host's Pen 2 service `goat2` (R-D S14; owner-approved design, 2026-11-30): the server side of real remote
//! links. The host finds its channel's node from its own data folder (`<data dir>/pen`: `~/.goat2/pen` for release,
//! `~/.goat2-dev/pen` for Dev, so a Dev host never touches the release node and a test host with a scratch data
//! folder finds none), watches the node's snapshot, registers `goat2` with a loopback delivery listener (proof
//! before any byte, 16 handshakes, 32 per node, 128 in total) and hands each proved delivery that
//! [PeerAccess::peer_may] allows to the peer router. Members come from the snapshot: one that leaves loses its
//! streams at once; a new mesh or node id starts the service over. No node, or a node in no mesh: nothing is
//! registered, and the host tries again later.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_mesh::pen::{
    DeliveryListener, PenChannel, PenNode, Registration, RegistrationEvent, ServiceKey, WatchStale,
    listen_deliveries, register, watch_snapshots,
};
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::ws::WsOptions;
use crate::ws::peer::{
    Peer, PeerAccess, PeerCapability, PeerIo, accept_delivery, peer_router, serve_peers,
};
use crate::ws::phone::{PhoneGate, accept_phone_delivery, phone_router, serve_phones};

/// The service name other hosts dial.
pub const SERVICE: &str = "goat2";

/// The Pen service name for the replicated Raft control plane (`goat2-raft`).
///
/// Pen service names (`goat2_mesh::pen::valid_service_name`) permit only lowercase ASCII letters,
/// digits, and hyphens (`a-z`, `0-9`, `-`) and forbid dots (`.`), so the logical `goat2.raft`
/// control-plane service registers on Pen as `goat2-raft` (`goat2_control::wire::SERVICE`).
pub const RAFT_SERVICE: &str = crate::control_plane::RAFT_SERVICE;

/// When no node runs here (or it is in no mesh), look again this much later; also the longest wait after a run ended.
const RETRY: Duration = Duration::from_secs(30);
/// A run that ended (its registration, watch or identity changed) starts again after this, doubling up to [RETRY]
/// while runs keep ending quickly; a flat 30 s dropped every link for 30 s (lane D G1b, 200 members).
const RESTART_FIRST: Duration = Duration::from_secs(1);
/// A run that lasted this long resets the restart wait.
const STABLE_RUN: Duration = Duration::from_secs(60);

/// Watch reopens within one run: the first after [REOPEN_FIRST], doubling to [REOPEN_MAX] while they keep coming within
/// [REOPEN_QUIET]; [REOPEN_BURST] in [REOPEN_WINDOW] end the run (then the run's restart backoff applies).
#[derive(Default)]
struct Reopens {
    wait: Duration,
    last: Option<std::time::Instant>,
    recent: std::collections::VecDeque<std::time::Instant>,
}

const REOPEN_FIRST: Duration = Duration::from_millis(250);
const REOPEN_MAX: Duration = Duration::from_secs(4);
const REOPEN_QUIET: Duration = Duration::from_secs(30);
const REOPEN_WINDOW: Duration = Duration::from_secs(60);
const REOPEN_BURST: usize = 8;

impl Reopens {
    /// The wait before the next reopen at now, or None when the run should end.
    fn next(&mut self, now: std::time::Instant) -> Option<Duration> {
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) > REOPEN_WINDOW)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= REOPEN_BURST {
            return None;
        }
        self.recent.push_back(now);
        self.wait = match self.last {
            Some(last) if now.duration_since(last) < REOPEN_QUIET => {
                (self.wait * 2).clamp(REOPEN_FIRST, REOPEN_MAX)
            }
            _ => REOPEN_FIRST,
        };
        self.last = Some(now);
        Some(self.wait)
    }
}

/// The wait before the next run, after one that ended having lasted ran, when the previous wait was wait.
fn next_restart(wait: Duration, ran: Duration) -> Duration {
    if ran >= STABLE_RUN {
        RESTART_FIRST
    } else {
        (wait * 2).clamp(RESTART_FIRST, RETRY)
    }
}

/// The Pen channel of a host: the Dev app's data folder `.goat2-dev` (exactly that name) is Dev, any other release
/// (lane E P3 on 680b773895: a scratch folder named "x-dev" must not pick Dev).
pub fn pen_channel(data_dir: &Path) -> PenChannel {
    let dev = data_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == ".goat2-dev");
    if dev {
        PenChannel::Dev
    } else {
        PenChannel::Release
    }
}

/// This host's node: `<data dir>/pen` of its channel (never `$GOAT2_PEN_HOME` from the environment).
pub fn pen_node(data_dir: &Path) -> PenNode {
    let dir = data_dir.join("pen");
    let dir = dir.to_string_lossy();
    PenNode::locate(
        Some(&dir),
        Path::new("/"),
        Path::new("/"),
        pen_channel(data_dir),
    )
}

/// Builds a [`crate::pen_supervisor::SupervisorConfig`] for `data_dir` when a channel-matching
/// `goat2-pen` binary is available on this machine.
pub fn supervisor_config(data_dir: &Path) -> Option<crate::pen_supervisor::SupervisorConfig> {
    let channel = pen_channel(data_dir);
    let binary = crate::pen_links::pen_binary(channel)?;
    Some(crate::pen_supervisor::SupervisorConfig::for_data_dir(
        data_dir, binary,
    ))
}

/// Starts a host-managed `goat2-pen` supervisor for `data_dir` when the binary is installed.
pub fn spawn_supervisor(data_dir: &Path) -> Option<crate::pen_supervisor::PenSupervisor> {
    let config = supervisor_config(data_dir)?;
    Some(crate::pen_supervisor::PenSupervisor::start(config))
}

/// Spawns both the Pen service loop and, when a `goat2-pen` binary is present, a managed
/// [`crate::pen_supervisor::PenSupervisor`] for `data_dir`.
pub fn spawn_managed(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> (
    Option<crate::pen_supervisor::PenSupervisor>,
    tokio::task::JoinHandle<()>,
) {
    let supervisor = spawn_supervisor(&data_dir);
    let task = spawn(host, data_dir, options, mesh);
    (supervisor, task)
}

/// What a run needs to link the other members' cards (R-D S16).
#[derive(Clone)]
pub struct MeshParts {
    pub links: Arc<crate::remote_links::RemoteLinks>,
    pub bindings: Arc<crate::pen_links::Bindings>,
    pub alerts: Arc<crate::pen_links::IdentityAlerts>,
    /// Where the current run's member links live (forget_machine, open_machine, set_machine_interest, host.status read it).
    pub current: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    /// This machine's phones: every registration gets their list (service.clients), R-D phones slice 3b.
    pub phones: Arc<crate::phones::Phones>,
    /// Optional fleet wake callback (wired to host scheduler touch so `subscribe_fleet` wakes immediately).
    pub on_change: Option<crate::pen_links::ChangeHook>,
    /// Optional embedded Raft control plane. When present and active, this Pen service run also
    /// registers [`RAFT_SERVICE`] (`goat2-raft`) and wires peer discovery and outbound dialing.
    pub control_plane: Option<Arc<crate::control_plane::ControlPlaneHandle>>,
}

/// Runs the service until the returned task is aborted (host shutdown).
pub fn spawn(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let node = pen_node(&data_dir);
        let mut restart = Duration::ZERO;
        loop {
            if node.check_channel().is_ok() && !node.left_mesh() {
                let started = std::time::Instant::now();
                match session(&host, &node, options, &mesh).await {
                    Ok(reason) => {
                        restart = next_restart(restart, started.elapsed());
                        tracing::info!(
                            %reason,
                            wait_ms = restart.as_millis() as u64,
                            "pen service goat2 ended; starting it again"
                        );
                        tokio::time::sleep(restart).await;
                        continue;
                    }
                    Err(reason) => tracing::debug!(%reason, "pen service goat2 not running"),
                }
            }
            tokio::time::sleep(RETRY).await;
        }
    })
}

/// One run: from the first snapshot until the watch, the registration or the node's identity changes.
async fn session(
    host: &Arc<dyn WsHost>,
    node: &PenNode,
    options: WsOptions,
    mesh: &MeshParts,
) -> Result<String, String> {
    let mut snapshots = watch_snapshots(node).await.map_err(|e| e.to_string())?;
    let first = snapshots
        .snapshots
        .recv()
        .await
        .ok_or("the snapshot watch closed")?;
    if first.mesh.is_empty() || first.self_id.is_empty() {
        return Err("this node is in no mesh".into());
    }
    let key = ServiceKey::random();
    let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
        channel: node.channel,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: first.mesh.clone(),
        self_id: first.self_id.clone(),
    });
    let access = PeerAccess::new(first.self_id.clone());
    access.set_members(member_ids(&first));
    let phone_gate = PhoneGate::new();
    // axum runs each accepted stream in its own task, so aborting the server does not end them: when this run ends
    // (returned or aborted on shutdown), every stream it admitted closes through its access / gate (review of
    // 680b7738955, P1)
    let _close = CloseOnDrop(access.clone());
    let _close_phones = ClosePhonesOnDrop(phone_gate.clone());
    let mut listener: DeliveryListener = listen_deliveries(pin).await.map_err(|e| e.to_string())?;
    let mut registration: Registration = register(node, SERVICE, listener.port, &key)
        .await
        .map_err(|e| e.to_string())?;
    // the events stay with this run; the registration is shared with the phone list, which sends its ops on it
    let mut events = std::mem::replace(&mut registration.events, mpsc::channel(1).1);
    let registration = Arc::new(registration);
    mesh.phones.set_node(node_info(node, &first));
    mesh.phones.attach(registration.clone()).await;
    let _phones = DetachOnDrop(mesh.phones.clone());
    tracing::info!(mesh = %first.mesh, node = %first.self_id, "pen service goat2 registered");
    let (peers, peer_rx) = mpsc::channel(128);
    let server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(host.clone(), access.clone(), options),
    ));
    let _server = AbortOnDrop(server);
    // a paired phone's streams (ServiceFrom::Client): the dedicated phone router, never the peer router
    let (phone_streams, phone_rx) = mpsc::channel(128);
    let phone_server = tokio::spawn(serve_phones(
        phone_rx,
        phone_router(host.clone(), mesh.phones.clone(), phone_gate, options),
    ));
    let _phone_server = AbortOnDrop(phone_server);
    // a phone's pairing streams (service-pair on this machine's invite): the pairing handler, never the peer router
    let (pairings, pairing_rx) = mpsc::channel(16);
    let machine_host = host.clone();
    let pairing_server = tokio::spawn(crate::phone_pairing::serve_pairings(
        pairing_rx,
        crate::phone_pairing::pairing_router(
            Arc::new(move || crate::phone_pairing::phone_machine(machine_host.as_ref())),
            mesh.phones.clone(),
        ),
    ));
    let _pairing_server = AbortOnDrop(pairing_server);
    // the other members' cards: one link per member through Pen (no Pen binary: this run serves but does not dial)
    let pen_links = crate::pen_links::pen_binary(node.channel).map(|binary| {
        crate::pen_links::PenLinks::with_on_change(
            node.clone(),
            binary,
            first.self_id.clone(),
            mesh.links.clone(),
            mesh.bindings.clone(),
            mesh.alerts.clone(),
            mesh.on_change.clone(),
        )
    });
    if let Some(links) = &pen_links {
        links.set_peer_access(access.clone());
        links.sync(&first.members);
    }
    let _clear_memory_access = host.memory().map(|memory| {
        memory.set_peer_access(Some(access.clone()));
        struct ClearMemoryAccessOnDrop(Arc<crate::memory::MemoryService>);
        impl Drop for ClearMemoryAccessOnDrop {
            fn drop(&mut self) {
                self.0.set_peer_access(None);
            }
        }
        ClearMemoryAccessOnDrop(memory)
    });
    *mesh.current.lock().unwrap_or_else(|p| p.into_inner()) = pen_links.clone();
    let _current = ClearOnDrop(mesh.current.clone());
    // Replicated Raft control plane over Pen service `goat2-raft` (logical `goat2.raft`).
    // Degrades cleanly if `goat2-raft` cannot register so `goat2` card links stay healthy.
    let active_cp = mesh
        .control_plane
        .as_ref()
        .filter(|cp| cp.is_active())
        .cloned();
    let _detach_cp = active_cp
        .as_ref()
        .map(|cp| DetachControlPlaneOnDrop(cp.clone()));
    let mut raft_reg = if let Some(cp) = &active_cp {
        cp.sync_pen_snapshot(&first.members, &mesh.bindings);
        cp.set_bindings(Some(mesh.bindings.clone()));
        if let Some(binary) = crate::pen_links::pen_binary(node.channel) {
            cp.attach_transport(
                Arc::new(crate::control_plane::PenRaftDialer::new(
                    node.clone(),
                    binary,
                    cp.peers(),
                    mesh.bindings.clone(),
                )),
                Some(mesh.bindings.clone()),
            );
        }
        let raft_key = ServiceKey::random();
        let (raft_pin_tx, raft_pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
            channel: node.channel,
            key: raft_key.clone(),
            name: RAFT_SERVICE.into(),
            mesh: first.mesh.clone(),
            self_id: first.self_id.clone(),
        });
        match listen_deliveries(raft_pin).await {
            Ok(raft_listener) => {
                match register(node, RAFT_SERVICE, raft_listener.port, &raft_key).await {
                    Ok(mut reg) => {
                        let events = std::mem::replace(&mut reg.events, mpsc::channel(1).1);
                        tracing::info!(
                            mesh = %first.mesh,
                            node = %first.self_id,
                            service = RAFT_SERVICE,
                            "pen service goat2-raft registered"
                        );
                        Some(RaftServiceSession {
                            _pin_tx: raft_pin_tx,
                            listener: raft_listener,
                            events,
                            _reg: reg,
                        })
                    }
                    Err(err) => {
                        tracing::warn!(
                            %err,
                            service = RAFT_SERVICE,
                            "pen service goat2-raft registration failed; continuing with goat2 only"
                        );
                        None
                    }
                }
            }
            Err(err) => {
                tracing::warn!(
                    %err,
                    service = RAFT_SERVICE,
                    "pen service goat2-raft delivery listener failed; continuing with goat2 only"
                );
                None
            }
        }
    } else {
        None
    };
    let mut reopens = Reopens::default();
    loop {
        let (mut raft_listener, mut raft_events) = match raft_reg.as_mut() {
            Some(r) => (Some(&mut r.listener), Some(&mut r.events)),
            None => (None, None),
        };
        let mut drop_raft = false;
        tokio::select! {
            delivery = listener.deliveries.recv() => {
                let Some(delivery) = delivery else { return Ok("the delivery listener closed".into()) };
                dispatch_delivery(delivery, &access, &mesh.phones, &pairings, &phone_streams, &peers);
            }
            delivery = recv_delivery(&mut raft_listener) => {
                match delivery {
                    Some(delivery) => {
                        if let Some(cp) = &active_cp {
                            dispatch_raft_delivery(delivery, &access, cp);
                        }
                    }
                    None => {
                        tracing::warn!(
                            service = RAFT_SERVICE,
                            "pen service goat2-raft delivery listener closed; continuing with goat2 only"
                        );
                        drop_raft = true;
                    }
                }
            }
            snapshot = snapshots.snapshots.recv() => {
                let Some(snapshot) = snapshot else {
                    // a watch that ended (a gen gap, lag, or the node closing it) is opened again in place: the run,
                    // its registration and its links stay (lane D G1b/G1c: ending the run dropped every link); a bad
                    // line or a refusal ends the run. Reopens keep a floor (lane E P2 on 1720d106688).
                    let stale = (&mut snapshots.stale).await.ok();
                    if !matches!(
                        stale,
                        Some(WatchStale::Lagged) | Some(WatchStale::Gap { .. }) | Some(WatchStale::Closed)
                    ) {
                        return Ok(format!("the snapshot watch ended: {stale:?}"));
                    }
                    let Some(wait) = reopens.next(std::time::Instant::now()) else {
                        return Ok(format!("the snapshot watch kept ending: {stale:?}"));
                    };
                    tracing::debug!(?stale, wait_ms = wait.as_millis() as u64, "pen snapshot watch ended; opening it again");
                    tokio::time::sleep(wait).await;
                    snapshots = watch_snapshots(node).await.map_err(|e| e.to_string())?;
                    continue;
                };
                if snapshot.mesh != first.mesh || snapshot.self_id != first.self_id {
                    // another mesh or node identity: every stream of this run ends and the service starts over
                    return Ok("the node's mesh or identity changed".into());
                }
                access.set_members(member_ids(&snapshot));
                mesh.phones.set_node(node_info(node, &snapshot));
                if let Some(links) = &pen_links {
                    links.sync(&snapshot.members);
                }
                if let Some(cp) = &active_cp {
                    cp.sync_pen_snapshot(&snapshot.members, &mesh.bindings);
                }
            }
            event = events.recv() => match event {
                // an invite that is used up or burned ends at the node; its waiting pairings end at expiry or answer
                Some(RegistrationEvent::Line(_))
                | Some(RegistrationEvent::InviteExhausted { .. })
                | Some(RegistrationEvent::InviteBurned { .. }) => {}
                Some(RegistrationEvent::Replaced { .. }) | Some(RegistrationEvent::Closed) | None => return Ok("the registration ended".into()),
            },
            event = recv_opt(&mut raft_events) => match event {
                Some(RegistrationEvent::Line(_))
                | Some(RegistrationEvent::InviteExhausted { .. })
                | Some(RegistrationEvent::InviteBurned { .. }) => {}
                Some(RegistrationEvent::Replaced { .. })
                | Some(RegistrationEvent::Closed)
                | None => {
                    tracing::warn!(
                        service = RAFT_SERVICE,
                        "pen service goat2-raft registration ended; continuing with goat2 only"
                    );
                    drop_raft = true;
                }
            },
            // the node did not take the phone list: a broken registration stays broken, so register again
            () = mesh.phones.rejoin_wanted() => return Ok("the node did not take the phone list".into()),
        }
        if drop_raft {
            raft_reg = None;
        }
    }
}

struct RaftServiceSession {
    _pin_tx: watch::Sender<goat2_mesh::pen::DeliveryPin>,
    listener: DeliveryListener,
    events: mpsc::Receiver<RegistrationEvent>,
    _reg: Registration,
}

async fn recv_opt<T>(rx: &mut Option<&mut mpsc::Receiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_delivery(
    listener: &mut Option<&mut DeliveryListener>,
) -> Option<goat2_mesh::pen::Delivery> {
    match listener {
        Some(listener) => listener.deliveries.recv().await,
        None => std::future::pending().await,
    }
}

/// Routes one proved Pen `goat2-raft` (`goat2.raft`) delivery strictly to the active Raft
/// control plane:
/// - Only `ServiceFrom::Member` is admitted (`Client` and `Pairing` are always dropped).
/// - Caller must satisfy `PeerAccess::peer_may(caller, PeerCapability::ControlRaft)`.
/// - Stream is wrapped in `goat2_control::wire::Prefixed` (preserving handshake `rest` bytes)
///   and served via `ControlPlaneHandle::serve_verified_stream` with immediate revocation on
///   member departure or session end.
///
/// Returns `true` if a handler task was spawned, `false` if refused/dropped.
pub fn dispatch_raft_delivery(
    delivery: goat2_mesh::pen::Delivery,
    access: &Arc<PeerAccess>,
    control_plane: &Arc<crate::control_plane::ControlPlaneHandle>,
) -> bool {
    if !control_plane.is_active() {
        tracing::debug!("raft stream refused: control plane is not active");
        return false;
    }
    let Some(caller) = delivery.identity.caller() else {
        tracing::info!("raft stream refused: not a member delivery");
        return false;
    };
    if delivery.identity.stream != RAFT_SERVICE {
        tracing::warn!(
            stream = %delivery.identity.stream,
            expected = RAFT_SERVICE,
            "raft stream refused: unexpected Pen service name"
        );
        return false;
    }
    if !access.peer_may(&caller.node_id, PeerCapability::ControlRaft) {
        tracing::info!(
            node = %caller.node_id,
            "raft stream refused: not a mesh member or is this host"
        );
        return false;
    }
    let caller_node_id = caller.node_id.clone();
    let revoked_node_id = caller_node_id.clone();
    let cp = Arc::clone(control_plane);
    let access = Arc::clone(access);
    let stream = goat2_control::wire::Prefixed::new(delivery.rest, delivery.stream);
    tracing::debug!(node = %caller_node_id, "raft stream accepted");
    tokio::spawn(async move {
        let revoked = async move {
            access
                .wait_revoked(&revoked_node_id, PeerCapability::ControlRaft)
                .await;
        };
        cp.serve_verified_stream(caller_node_id, stream, revoked)
            .await;
    });
    true
}

/// Routes one proved Pen delivery strictly by its `ServiceFrom` variant:
/// - `Pairing` -> pairing router only,
/// - `Client` -> listed-phone check -> dedicated phone router only (never `peer_router`),
/// - `Member` -> member check (`accept_delivery`) -> peer router only.
pub fn dispatch_delivery(
    delivery: goat2_mesh::pen::Delivery,
    access: &PeerAccess,
    phones: &crate::phones::Phones,
    pairings: &mpsc::Sender<(PeerIo, goat2_mesh::pen::ServicePairing)>,
    phone_streams: &mpsc::Sender<(PeerIo, goat2_mesh::pen::ServiceClient)>,
    peers: &mpsc::Sender<(PeerIo, Peer)>,
) {
    match &delivery.identity.from {
        goat2_mesh::pen::ServiceFrom::Pairing(pairing) => {
            let pairing = pairing.clone();
            tracing::info!("phone pairing stream accepted");
            // a full queue closes the stream (the phone sees the stream break and tries again)
            let _ = pairings.try_send((
                crate::ws::peer::peer_io(delivery.rest, delivery.stream),
                pairing,
            ));
        }
        goat2_mesh::pen::ServiceFrom::Client(client) => {
            let client = client.clone();
            if let Some(phone) =
                accept_phone_delivery(phones, client, delivery.rest, delivery.stream)
            {
                let _ = phone_streams.try_send(phone);
            }
        }
        goat2_mesh::pen::ServiceFrom::Member(_) => {
            if let Some(peer) = accept_delivery(access, delivery) {
                // the router's queue is as deep as the listener's live places: a full one closes the stream
                let _ = peers.try_send(peer);
            }
        }
    }
}

/// What the phone invites need from a snapshot: this node's id and Noise key and its relays.
fn node_info(
    node: &PenNode,
    snapshot: &goat2_mesh::pen::Snapshot,
) -> Option<crate::phones::NodeInfo> {
    let me = snapshot
        .members
        .iter()
        .find(|m| m.node_id == snapshot.self_id)?;
    Some(crate::phones::NodeInfo {
        channel: node.channel,
        node_id: snapshot.self_id.clone(),
        noise_pub: goat2_mesh::pen::decode_key32(&me.noise_pub)?,
        relays: snapshot.relays.iter().map(|r| r.url.clone()).collect(),
    })
}

fn member_ids(snapshot: &goat2_mesh::pen::Snapshot) -> BTreeSet<String> {
    snapshot.members.iter().map(|m| m.node_id.clone()).collect()
}

struct ClearOnDrop(Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>);

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        if let Some(links) = self.0.lock().unwrap_or_else(|p| p.into_inner()).take() {
            links.stop();
        }
    }
}

struct DetachOnDrop(Arc<crate::phones::Phones>);

impl Drop for DetachOnDrop {
    fn drop(&mut self) {
        self.0.detach();
    }
}

struct DetachControlPlaneOnDrop(Arc<crate::control_plane::ControlPlaneHandle>);

impl Drop for DetachControlPlaneOnDrop {
    fn drop(&mut self) {
        self.0.detach_transport();
        self.0.clear_pen_snapshot();
    }
}

struct CloseOnDrop(Arc<PeerAccess>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close_all();
    }
}

struct ClosePhonesOnDrop(PhoneGate);

impl Drop for ClosePhonesOnDrop {
    fn drop(&mut self) {
        self.0.close_all();
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_channel_and_node_come_from_the_data_folder() {
        assert_eq!(
            pen_channel(Path::new("/Users/u/.goat2-dev")),
            PenChannel::Dev
        );
        assert_eq!(
            pen_channel(Path::new("/Users/u/.goat2")),
            PenChannel::Release
        );
        assert_eq!(pen_channel(Path::new("/tmp/scratch")), PenChannel::Release);
        assert_eq!(pen_channel(Path::new("/tmp/x-dev")), PenChannel::Release);
        let dev = pen_node(Path::new("/Users/u/.goat2-dev"));
        assert_eq!(
            (dev.dir, dev.channel),
            (PathBuf::from("/Users/u/.goat2-dev/pen"), PenChannel::Dev)
        );
        // a scratch data folder (every test host) finds no node: nothing is registered anywhere
        let scratch = tempfile::tempdir().unwrap();
        assert!(pen_node(scratch.path()).check_channel().is_err());
    }

    /// A run that ends quickly restarts after 1 s, doubling to 30 s; one that lasted a minute starts over at 1 s.
    #[test]
    fn a_run_that_ended_restarts_soon_and_backs_off() {
        let s = Duration::from_secs;
        assert_eq!(next_restart(Duration::ZERO, s(2)), s(1));
        assert_eq!(next_restart(s(1), s(2)), s(2));
        assert_eq!(next_restart(s(16), s(2)), s(30));
        assert_eq!(next_restart(s(30), s(2)), s(30));
        assert_eq!(next_restart(s(30), s(61)), s(1));
    }

    /// Reopens keep a floor: 250 ms, doubling to 4 s while they keep coming, back to 250 ms after 30 s of quiet; the
    /// eighth within a minute ends the run instead (lane E P2 on 1720d106688: no hot loop).
    #[test]
    fn watch_reopens_keep_a_floor_and_a_burst_ends_the_run() {
        let t0 = std::time::Instant::now();
        let ms = Duration::from_millis;
        let mut r = Reopens::default();
        assert_eq!(r.next(t0), Some(ms(250)));
        assert_eq!(r.next(t0 + ms(300)), Some(ms(500)));
        assert_eq!(r.next(t0 + ms(900)), Some(ms(1000)));
        assert_eq!(r.next(t0 + ms(2000)), Some(ms(2000)));
        assert_eq!(r.next(t0 + ms(4100)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(8200)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(12300)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(16400)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(20500)), None, "eight in a minute");
        let mut quiet = Reopens::default();
        assert_eq!(quiet.next(t0), Some(ms(250)));
        assert_eq!(quiet.next(t0 + Duration::from_secs(31)), Some(ms(250)));
    }

    /// What a fake node's watch connection number n sends: these lines, then it closes (true) or holds the line open.
    type WatchScript = fn(usize) -> (Vec<String>, bool);

    /// A fake Pen node on a real control socket in a fresh data folder: its watch connections follow the script,
    /// service.register is answered and held (service.clients answered); every event is reported.
    #[cfg(unix)]
    async fn fake_pen(
        script: WatchScript,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        mpsc::UnboundedReceiver<&'static str>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
        // a Unix socket path is short (SUN_LEN): the default temp folder on macOS is too deep, so this socket's folder
        // is under /tmp (the AGENTS.md exception for sockets); it goes with the TempDir
        let dir = tempfile::Builder::new()
            .prefix("rdpen")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();
        let (seen, events) = mpsc::unbounded_channel::<&'static str>();
        let watches = Arc::new(AtomicUsize::new(0));
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let (seen, watches) = (seen.clone(), watches.clone());
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let mut line = String::new();
                    r.read_line(&mut line).await.unwrap();
                    let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if op["op"] == "watch.snapshot" {
                        let n = watches.fetch_add(1, Ordering::SeqCst);
                        let _ = seen.send("watch");
                        let (lines, close) = script(n);
                        // a reader that went away (the host reopened its watch) ends this connection
                        let sent = r.get_mut().write_all(lines.concat().as_bytes()).await;
                        if close || sent.is_err() {
                            return;
                        }
                        let mut rest = String::new();
                        while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                    } else if op["op"] == "service.register" {
                        let _ = seen.send("register");
                        let answer = serde_json::json!({"t": "registered", "id": "r1", "name": "goat2", "port": op["port"]});
                        r.get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .unwrap();
                        loop {
                            let mut next = String::new();
                            if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                                let _ = seen.send("register_closed");
                                return;
                            }
                            let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                            let answer = serde_json::json!({"t": "clients", "gen": v["gen"]});
                            r.get_mut()
                                .write_all(format!("{answer}\n").as_bytes())
                                .await
                                .unwrap();
                        }
                    }
                });
            }
        });
        (dir, data, events)
    }

    /// One snapshot line: this node alone, with one relay (the phone list's node info shows which line was applied).
    fn snapshot_line(seq: u64, relay: &str) -> String {
        let me = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        serde_json::json!({"t": "snapshot", "gen": seq, "mesh": "mmmmmmmmmmmmmmmmmmmmmmmmmm", "self": me,
            "members": [{"nodeId": me, "noisePub": "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY", "name": "Me", "online": true}],
            "revoked": [], "relays": [{"url": relay, "uplink": "up"}]})
        .to_string()
            + "\n"
    }

    /// Runs the Pen service against the fake until the phone list shows relay, then checks the run's registration:
    /// exactly one, never closed. Returns how many watches were opened.
    #[cfg(unix)]
    async fn run_until_applied(script: WatchScript, relay: &str) -> usize {
        let (_dir, data, mut events) = fake_pen(script).await;
        let (store, _) = crate::store::LaneAStore::open_unsynced(&data).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        let phones = Arc::new(crate::phones::Phones::in_memory());
        let mesh = MeshParts {
            links: crate::remote_links::RemoteLinks::new(),
            bindings: Arc::new(crate::pen_links::Bindings::load(&data)),
            alerts: Arc::new(Default::default()),
            current: Arc::new(std::sync::Mutex::new(None)),
            phones: phones.clone(),
            on_change: None,
            control_plane: None,
        };
        let run = spawn(Arc::new(host), data.clone(), WsOptions::default(), mesh);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let relays = phones.node_for_test().map(|n| n.relays);
            if relays == Some(vec![relay.to_owned()]) {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "not applied: {relays:?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut got = Vec::new();
        while let Ok(e) = events.try_recv() {
            got.push(e);
        }
        run.abort();
        assert_eq!(
            got.iter().filter(|e| **e == "register").count(),
            1,
            "{got:?}"
        );
        assert!(!got.contains(&"register_closed"), "the run ended: {got:?}");
        got.iter().filter(|e| **e == "watch").count()
    }

    /// Lane D G1b: a watch that skips gens is opened again inside the run (one registration, never closed), and the
    /// reopened watch's snapshot is applied.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_watch_that_skips_gens_is_opened_again_without_ending_the_run() {
        let watches = run_until_applied(
            |n| match n {
                0 => (
                    vec![
                        snapshot_line(1, "https://first.example"),
                        snapshot_line(5, "https://first.example"),
                    ],
                    false,
                ),
                _ => (vec![snapshot_line(7, "https://second.example")], false),
            },
            "https://second.example",
        )
        .await;
        assert_eq!(watches, 2);
    }

    /// Lane D G1c: right as the host registers, the node publishes a burst of gens (200 members coming online). The run
    /// keeps its one watch and applies the newest.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_burst_of_snapshots_at_registration_keeps_the_watch_and_the_run() {
        let watches = run_until_applied(
            |_| {
                let mut lines: Vec<String> = (1..40)
                    .map(|g| snapshot_line(g, "https://early.example"))
                    .collect();
                lines.push(snapshot_line(40, "https://newest.example"));
                (lines, false)
            },
            "https://newest.example",
        )
        .await;
        assert_eq!(watches, 1, "never reopened");
    }

    /// A node that closes the watch (it drops a watcher it finds behind) gets it opened again within the run.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_watch_the_node_closes_is_opened_again_without_ending_the_run() {
        let watches = run_until_applied(
            |n| match n {
                0 => (vec![snapshot_line(1, "https://first.example")], true),
                _ => (vec![snapshot_line(9, "https://second.example")], false),
            },
            "https://second.example",
        )
        .await;
        assert_eq!(watches, 2);
    }

    /// Perform the real 3-line Pen delivery proof over loopback TCP for the given canonical identity JSON `j`.
    async fn prove_loopback(
        port: u16,
        channel: PenChannel,
        key: &ServiceKey,
        service: &str,
        j: &str,
    ) -> tokio::net::TcpStream {
        use hmac::{Hmac, Mac as _};
        use sha2::Sha256;
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let nd = [0x11u8; 32];
        let line1 = format!("PENSVC/1 {}\n", goat2_mesh::pen::encode_key32(&nd));
        stream.write_all(line1.as_bytes()).await.unwrap();

        let mut reader = BufReader::new(stream);
        let mut line2 = String::new();
        reader.read_line(&mut line2).await.unwrap();
        let mut parts = line2.trim_end_matches('\n').split(' ');
        let ng_str = parts.next().unwrap();
        let ng = goat2_mesh::pen::decode_key32(ng_str).unwrap();

        let mut mac = <Hmac<Sha256>>::new_from_slice(key.bytes()).unwrap();
        let label = format!("{}-svc/1 pen", channel.proto());
        mac.update(label.as_bytes());
        mac.update(&nd);
        mac.update(&ng);
        mac.update(j.as_bytes());
        let b: [u8; 32] = mac.finalize().into_bytes().into();
        let line3 = format!("{j} {}\n", goat2_mesh::pen::encode_key32(&b));
        let mut stream = reader.into_inner();
        let _ = service;
        stream.write_all(line3.as_bytes()).await.unwrap();
        stream
    }

    #[tokio::test]
    async fn dispatch_delivery_routes_client_only_to_phones_and_drops_unlisted() {
        let dir = tempfile::tempdir().unwrap();
        let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
        let other_key = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
        std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
        std::fs::write(
            dir.path().join("mesh/phones.json"),
            serde_json::to_vec(&serde_json::json!({
                "phones": [{
                    "id": phone_id,
                    "noisePub": phone_key,
                    "name": "Pixel",
                    "platform": "android",
                    "pairedAt": "2026-12-01T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let phones = Arc::new(crate::phones::Phones::load(dir.path()));

        let key = ServiceKey::random();
        let mesh = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
        let self_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
        let member_id = "cccccccccccccccccccccccccc";
        let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
            channel: PenChannel::Release,
            key: key.clone(),
            name: SERVICE.into(),
            mesh: mesh.into(),
            self_id: self_id.into(),
        });
        let mut listener = listen_deliveries(pin).await.unwrap();
        let access = PeerAccess::new(self_id);
        access.set_members(
            [self_id.to_owned(), member_id.to_owned()]
                .into_iter()
                .collect(),
        );

        let (pairings, mut pairing_rx) = mpsc::channel(4);
        let (phone_streams, mut phone_rx) = mpsc::channel(4);
        let (peers, mut peer_rx) = mpsc::channel(4);

        // 1. Listed phone -> routed to phone_streams only (never peers or pairings)
        let listed_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{phone_id}","noisePub":"{phone_key}"}},"stream":"{SERVICE}"}}"#
        );
        let _s1 =
            prove_loopback(listener.port, PenChannel::Release, &key, SERVICE, &listed_j).await;
        let delivery = listener.deliveries.recv().await.unwrap();
        dispatch_delivery(
            delivery,
            &access,
            &phones,
            &pairings,
            &phone_streams,
            &peers,
        );
        let (_, client) = phone_rx
            .try_recv()
            .expect("listed client routed to phone_streams");
        assert_eq!(client.id, phone_id);
        assert!(peer_rx.try_recv().is_err(), "client must never enter peers");
        assert!(pairing_rx.try_recv().is_err());

        // 2. Unlisted phone (mismatched noisePub) -> dropped, enters neither phone_streams nor peers
        let bad_key_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{phone_id}","noisePub":"{other_key}"}},"stream":"{SERVICE}"}}"#
        );
        let _s2 = prove_loopback(
            listener.port,
            PenChannel::Release,
            &key,
            SERVICE,
            &bad_key_j,
        )
        .await;
        let delivery = listener.deliveries.recv().await.unwrap();
        dispatch_delivery(
            delivery,
            &access,
            &phones,
            &pairings,
            &phone_streams,
            &peers,
        );
        assert!(phone_rx.try_recv().is_err(), "mismatched key refused");
        assert!(peer_rx.try_recv().is_err());

        // 3. Member delivery -> routed to peers only
        let member_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{member_id}","signPub":"{phone_key}","noisePub":"{other_key}","name":"peer-1"}},"stream":"{SERVICE}"}}"#
        );
        let _s3 =
            prove_loopback(listener.port, PenChannel::Release, &key, SERVICE, &member_j).await;
        let delivery = listener.deliveries.recv().await.unwrap();
        dispatch_delivery(
            delivery,
            &access,
            &phones,
            &pairings,
            &phone_streams,
            &peers,
        );
        let (_, peer) = peer_rx.try_recv().expect("member routed to peers");
        assert_eq!(peer.node_id, member_id);
        assert!(phone_rx.try_recv().is_err());
    }

    #[test]
    fn close_phones_on_drop_closes_phone_gate() {
        let gate = PhoneGate::new();
        assert!(!gate.is_closed());
        {
            let _guard = ClosePhonesOnDrop(gate.clone());
            assert!(!gate.is_closed());
        }
        assert!(gate.is_closed());
    }

    /// Build a valid length-prefixed JSON wire frame carrying one `RaftRequest` (PreVote from
    /// `sender_node_id`).
    fn encode_prevote_frame(frame_id: u64, sender_node_id: u64) -> Vec<u8> {
        let req_val = serde_json::json!({
            "lineage": { "n": 1, "id": "" },
            "rpc": {
                "type": "preVote",
                "body": {
                    "vote": {
                        "leader_id": { "term": 1, "node_id": sender_node_id },
                        "committed": false
                    },
                    "last_log_id": null,
                    "leadership_transfer_from": null
                }
            }
        });
        let req: crate::control_plane::RaftRequest =
            serde_json::from_value(req_val).expect("valid RaftRequest");
        assert_eq!(req.sender(), sender_node_id);
        let body = serde_json::to_vec(&serde_json::json!({
            "id": frame_id,
            "req": req,
        }))
        .unwrap();
        let mut wire = (body.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&body);
        wire
    }

    #[tokio::test]
    async fn dispatch_raft_delivery_admits_verified_member_and_rejects_client_and_non_member() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let dir = tempfile::tempdir().unwrap();
        let cp = crate::control_plane::ControlPlaneHandle::start(
            crate::control_plane::ControlPlaneConfig::standalone(
                dir.path().to_path_buf(),
                "machine-1".into(),
            ),
        )
        .await
        .unwrap();
        cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

        let key = ServiceKey::random();
        let mesh = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
        let self_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
        let member_id = "cccccccccccccccccccccccccc";
        let outsider_id = "dddddddddddddddddddddddddd";
        let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let key_a = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
        let key_b = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";

        cp.peers().upsert_peer(crate::control_plane::PeerEndpoint {
            node_id: 2,
            machine_id: "machine-2".into(),
            pen_node_id: member_id.into(),
            noise_pub: None,
        });

        let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
            channel: PenChannel::Release,
            key: key.clone(),
            name: RAFT_SERVICE.into(),
            mesh: mesh.into(),
            self_id: self_id.into(),
        });
        let mut listener = listen_deliveries(pin).await.unwrap();
        let access = PeerAccess::new(self_id);
        access.set_members(
            [self_id.to_owned(), member_id.to_owned()]
                .into_iter()
                .collect(),
        );

        // 1. Phone client delivery on goat2-raft is always refused.
        let client_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{phone_id}","noisePub":"{key_a}"}},"stream":"{RAFT_SERVICE}"}}"#
        );
        let _s1 = prove_loopback(
            listener.port,
            PenChannel::Release,
            &key,
            RAFT_SERVICE,
            &client_j,
        )
        .await;
        let delivery = listener.deliveries.recv().await.unwrap();
        assert!(
            !dispatch_raft_delivery(delivery, &access, &cp),
            "Client delivery must be refused on goat2-raft"
        );

        // 2. Non-member and self deliveries are refused.
        let outsider_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{outsider_id}","signPub":"{key_a}","noisePub":"{key_b}","name":"outsider"}},"stream":"{RAFT_SERVICE}"}}"#
        );
        let _s2 = prove_loopback(
            listener.port,
            PenChannel::Release,
            &key,
            RAFT_SERVICE,
            &outsider_j,
        )
        .await;
        let delivery = listener.deliveries.recv().await.unwrap();
        assert!(
            !dispatch_raft_delivery(delivery, &access, &cp),
            "Non-member delivery must be refused on goat2-raft"
        );

        let self_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{self_id}","signPub":"{key_a}","noisePub":"{key_b}","name":"self-host"}},"stream":"{RAFT_SERVICE}"}}"#
        );
        let _s3 = prove_loopback(
            listener.port,
            PenChannel::Release,
            &key,
            RAFT_SERVICE,
            &self_j,
        )
        .await;
        let delivery = listener.deliveries.recv().await.unwrap();
        assert!(
            !dispatch_raft_delivery(delivery, &access, &cp),
            "Self delivery must be refused on goat2-raft"
        );

        // 3. Inactive control plane fails closed even for a verified member.
        let member_j = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{member_id}","signPub":"{key_a}","noisePub":"{key_b}","name":"peer-2"}},"stream":"{RAFT_SERVICE}"}}"#
        );
        let disabled_cp = crate::control_plane::ControlPlaneHandle::disabled();
        let _s4 = prove_loopback(
            listener.port,
            PenChannel::Release,
            &key,
            RAFT_SERVICE,
            &member_j,
        )
        .await;
        let delivery = listener.deliveries.recv().await.unwrap();
        assert!(
            !dispatch_raft_delivery(delivery, &access, &disabled_cp),
            "Disabled control plane must fail closed"
        );

        // 4. Verified member delivery roundtrips a real framed RaftRequest -> RaftResponse over Prefixed.
        let mut s5 = prove_loopback(
            listener.port,
            PenChannel::Release,
            &key,
            RAFT_SERVICE,
            &member_j,
        )
        .await;
        let frame_bytes = encode_prevote_frame(42, 2);
        s5.write_all(&frame_bytes).await.unwrap();
        s5.flush().await.unwrap();

        let delivery = listener.deliveries.recv().await.unwrap();
        assert!(
            dispatch_raft_delivery(delivery, &access, &cp),
            "Verified member delivery must be admitted"
        );

        let len = tokio::time::timeout(Duration::from_secs(5), s5.read_u32())
            .await
            .expect("reply length timeout")
            .expect("reply length read") as usize;
        let mut buf = vec![0u8; len];
        tokio::time::timeout(Duration::from_secs(5), s5.read_exact(&mut buf))
            .await
            .expect("reply body timeout")
            .expect("reply body read");
        let reply_json: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(reply_json["id"], 42);
        let res: crate::control_plane::RaftResponse =
            serde_json::from_value(reply_json["res"].clone()).expect("valid RaftResponse");
        assert!(
            matches!(res, crate::control_plane::RaftResponse::Reply(_)),
            "expected RaftResponse::Reply, got {res:?}"
        );

        drop(s5);
        cp.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fake_pen_registers_goat2_raft_when_control_plane_is_active() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let dir = tempfile::Builder::new()
            .prefix("rdpenraft")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

        let (reg_tx, mut reg_rx) = mpsc::unbounded_channel::<String>();
        let fake_node = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let reg_tx = reg_tx.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if op["op"] == "watch.snapshot" {
                        let snap = snapshot_line(1, "https://relay.example");
                        if r.get_mut().write_all(snap.as_bytes()).await.is_err() {
                            return;
                        }
                        let mut rest = String::new();
                        while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                    } else if op["op"] == "service.register" {
                        let name = op["name"].as_str().unwrap_or("").to_owned();
                        let _ = reg_tx.send(name.clone());
                        let answer = serde_json::json!({
                            "t": "registered",
                            "id": format!("reg-{name}"),
                            "name": name,
                            "port": op["port"],
                        });
                        if r.get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            let mut next = String::new();
                            if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                                return;
                            }
                            let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                            let answer = serde_json::json!({"t": "clients", "gen": v["gen"]});
                            if r.get_mut()
                                .write_all(format!("{answer}\n").as_bytes())
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                });
            }
        });

        let cp = crate::control_plane::ControlPlaneHandle::start(
            crate::control_plane::ControlPlaneConfig::standalone(data.clone(), "machine-1".into()),
        )
        .await
        .unwrap();
        cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

        let (store, _) = crate::store::LaneAStore::open_unsynced(&data).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        let phones = Arc::new(crate::phones::Phones::in_memory());
        let mesh = MeshParts {
            links: crate::remote_links::RemoteLinks::new(),
            bindings: Arc::new(crate::pen_links::Bindings::load(&data)),
            alerts: Arc::new(Default::default()),
            current: Arc::new(std::sync::Mutex::new(None)),
            phones,
            on_change: None,
            control_plane: Some(cp.clone()),
        };

        let run = spawn(Arc::new(host), data.clone(), WsOptions::default(), mesh);
        let mut seen = BTreeSet::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while seen.len() < 2 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let name = tokio::time::timeout(remaining, reg_rx.recv())
                .await
                .expect("timed out waiting for Pen service registrations")
                .expect("fake Pen node closed");
            seen.insert(name);
        }

        assert!(seen.contains(SERVICE), "expected {SERVICE} in {seen:?}");
        assert!(
            seen.contains(RAFT_SERVICE),
            "expected {RAFT_SERVICE} in {seen:?}"
        );

        run.abort();
        fake_node.abort();
        cp.shutdown().await;
    }
}
