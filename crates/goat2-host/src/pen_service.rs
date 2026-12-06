//! This host's Pen 2 service `goat2` (R-D S14; owner-approved design, 2026-11-30): the server side of real remote
//! links. The host finds its channel's node from its own data folder (`<data dir>/pen`: `~/.goat2/pen` for release,
//! `~/.goat2-dev/pen` for Dev, so a Dev host never touches the release node and a test host with a scratch data
//! folder finds none), watches the node's snapshot, registers `goat2` with a loopback delivery listener (proof
//! before any byte, 64 handshakes, 32 per node, 512 in total) and hands each proved delivery that
//! [PeerAccess::peer_may] allows to the peer router. Members come from the snapshot: one that leaves loses its
//! streams at once; a new mesh or node id starts the service over. No node, or a node in no mesh: nothing is
//! registered, and the host tries again later.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::MachinePath;
use goat2_mesh::pen::discovery::{
    DiscoveryCache, MdnsTransport, UdpMdnsTransport, discover_peers_into_cache, is_valid_peer_addr,
};
use goat2_mesh::pen::{
    DeliveryListener, DiscoveredPeer, MdnsError, PenNode, Registration, RegistrationEvent,
    ServiceKey, WatchStale, listen_deliveries, register, watch_snapshots,
};
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::control_plane::{RaftServiceHealth, VoterPath};
use crate::ws::WsOptions;
use crate::ws::peer::{
    Peer, PeerAccess, PeerCapability, PeerIo, PeerRole, accept_delivery, peer_router, serve_peers,
};
use crate::ws::phone::{
    PhoneGate, PhoneServices, accept_phone_delivery, phone_router_with_services, serve_phones,
};

// The service name and this host's Pen channel and node live in goat2-host-peer (PART_HOT Wave 2 W2-boot).
pub use goat2_host_peer::pen::{SERVICE, pen_channel, pen_node};

pub(crate) fn push_target(data_dir: &Path) -> Option<goat2_contracts::PhonePushTarget> {
    let cfg = goat2_host_core::push::config::PushRelayConfig::load(data_dir)?;
    let credentials = goat2_host_core::push::credentials::load(
        &pen_node(data_dir).dir,
        cfg.account_override.as_deref(),
    )
    .ok()?;
    Some(goat2_contracts::PhonePushTarget {
        base_url: cfg.base_url,
        account_id: credentials.account_id,
    })
}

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
/// Interval between periodic LAN mDNS peer discovery sweeps inside a Pen session.
const MDNS_DISCOVERY_INTERVAL: Duration = Duration::from_secs(30);
/// Receive window for each LAN mDNS browse sweep.
const MDNS_BROWSE_WINDOW: Duration = Duration::from_secs(2);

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

/// Bounded exponential backoff policy for re-registering `goat2-raft` within an active Pen run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaftReconnectPolicy {
    pub initial_delay: Duration,
    pub max_delay: Duration,
    /// A registration that stayed healthy for at least this duration resets the next delay back
    /// to `initial_delay`.
    pub stable_after: Duration,
}

impl Default for RaftReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(30),
            stable_after: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RaftReconnectBackoff {
    policy: RaftReconnectPolicy,
    current_delay: Duration,
    attempts: u32,
}

impl RaftReconnectBackoff {
    pub(crate) fn new(policy: RaftReconnectPolicy) -> Self {
        Self {
            policy,
            current_delay: Duration::ZERO,
            attempts: 0,
        }
    }

    /// Records a failed registration or unexpected disconnect after `connected_for` and returns
    /// the bounded backoff delay before the next registration attempt.
    pub(crate) fn on_failure(&mut self, connected_for: Option<Duration>) -> Duration {
        self.attempts = self.attempts.saturating_add(1);
        let floor = self.policy.initial_delay.max(Duration::from_millis(1));
        let cap = self.policy.max_delay.max(floor);
        let next = if connected_for.is_some_and(|d| d >= self.policy.stable_after)
            || self.current_delay.is_zero()
        {
            floor
        } else {
            self.current_delay.saturating_mul(2).clamp(floor, cap)
        };
        self.current_delay = next;
        next
    }

    pub(crate) fn attempts(&self) -> u32 {
        self.attempts
    }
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

/// Pen's `down` marker: the user explicitly stopped the Pen daemon (`goat2-pen down`), so the
/// host supervisor must not respawn it while this marker is present.
fn down_marker_present(node: &PenNode) -> bool {
    node.dir.join("down").exists()
}

/// Starts a host-managed `goat2-pen` supervisor for `data_dir` when the Pen node directory is
/// initialized for this host's channel, has not left its mesh or been marked down, and the
/// binary is installed.
pub fn spawn_supervisor(data_dir: &Path) -> Option<crate::pen_supervisor::PenSupervisor> {
    let node = pen_node(data_dir);
    if node.check_channel().is_err() || node.left_mesh() || down_marker_present(&node) {
        return None;
    }
    let config = supervisor_config(data_dir)?;
    Some(crate::pen_supervisor::PenSupervisor::start(config))
}

/// Spawns both the Pen service loop and a managed [`crate::pen_supervisor::PenSupervisor`]
/// lifecycle loop for `data_dir`.
///
/// The supervisor starts only when `<data_dir>/pen` is initialized for this host's channel and
/// has neither left its mesh nor been marked down, checks periodically so a node initialized
/// later is picked up and a node that leaves or is marked down stops cleanly, and tears down
/// both the supervisor and the service task when the returned [`tokio::task::JoinHandle`] is
/// aborted on host shutdown.
pub fn spawn_managed(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let _service = AbortOnDrop(spawn(host, data_dir.clone(), options, mesh));
        let node = pen_node(&data_dir);
        let mut supervisor: Option<crate::pen_supervisor::PenSupervisor> = None;
        loop {
            let should_supervise =
                node.check_channel().is_ok() && !node.left_mesh() && !down_marker_present(&node);
            if !should_supervise {
                if let Some(sup) = supervisor.take() {
                    tracing::info!(
                        dir = %node.dir.display(),
                        channel = ?node.channel,
                        "stopping managed goat2-pen supervisor"
                    );
                    sup.stop().await;
                }
            } else if supervisor.is_none()
                && let Some(config) = supervisor_config(&data_dir)
            {
                tracing::info!(
                    dir = %node.dir.display(),
                    channel = ?node.channel,
                    "starting managed goat2-pen supervisor"
                );
                supervisor = Some(crate::pen_supervisor::PenSupervisor::start(config));
            }
            tokio::time::sleep(RETRY).await;
        }
    })
}

/// Target mesh and verified membership set used to filter LAN mDNS peers.
#[derive(Debug, Clone, Copy)]
pub struct LanDiscoveryTarget<'a> {
    pub mesh_id: &'a str,
    pub self_id: &'a str,
    pub verified_members: &'a BTreeSet<String>,
}

/// Handle to a session-scoped LAN mDNS peer discovery loop.
///
/// Dropping this handle aborts the background discovery task immediately.
pub struct LanPeerDiscovery {
    peers_rx: watch::Receiver<Vec<DiscoveredPeer>>,
    _task: AbortOnDrop,
}

impl LanPeerDiscovery {
    /// Returns the most recently verified LAN peers discovered via mDNS.
    pub fn peers(&self) -> Vec<DiscoveredPeer> {
        self.peers_rx.borrow().clone()
    }

    /// Subscribes to verified LAN peer updates.
    pub fn subscribe(&self) -> watch::Receiver<Vec<DiscoveredPeer>> {
        self.peers_rx.clone()
    }
}

type LanPeerFingerprint = Vec<(String, String, u16, Vec<std::net::IpAddr>, String)>;

fn lan_peer_fingerprint(peers: &[DiscoveredPeer]) -> LanPeerFingerprint {
    peers
        .iter()
        .map(|p| {
            (
                p.node_id.clone(),
                p.host.clone(),
                p.port,
                p.addrs.clone(),
                p.version.clone(),
            )
        })
        .collect()
}

/// Filters raw mDNS-discovered peers down to verified members of the active Pen mesh:
/// excludes `self_id`, requires `peer.mesh_id == mesh_id`, requires `peer.node_id` in
/// `verified_members`, and keeps only canonical valid addresses via [`is_valid_peer_addr`].
pub fn filter_verified_lan_peers(
    peers: Vec<DiscoveredPeer>,
    mesh_id: &str,
    self_id: &str,
    verified_members: &BTreeSet<String>,
) -> Vec<DiscoveredPeer> {
    let mut verified = Vec::new();
    for mut peer in peers {
        if peer.node_id.is_empty()
            || peer.node_id == self_id
            || peer.mesh_id != mesh_id
            || !verified_members.contains(&peer.node_id)
        {
            continue;
        }
        let mut valid_addrs = Vec::new();
        for addr in peer.addrs {
            let canonical = addr.to_canonical();
            if is_valid_peer_addr(canonical) && !valid_addrs.contains(&canonical) {
                valid_addrs.push(canonical);
            }
        }
        if valid_addrs.is_empty() {
            continue;
        }
        peer.addrs = valid_addrs;
        verified.push(peer);
    }
    verified.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    verified
}

/// Runs one LAN mDNS discovery sweep over `transport`, updates `cache`, filters results against
/// verified Pen mesh members, publishes changes into `peers_tx`, and triggers `on_change` when
/// the verified peer set changes.
pub async fn run_lan_discovery_once(
    transport: &dyn MdnsTransport,
    cache: &mut DiscoveryCache,
    browse_window: Duration,
    target: &LanDiscoveryTarget<'_>,
    peers_tx: &watch::Sender<Vec<DiscoveredPeer>>,
    on_change: Option<&crate::pen_links::ChangeHook>,
) -> Result<Vec<DiscoveredPeer>, MdnsError> {
    let raw =
        discover_peers_into_cache(transport, cache, browse_window, Some(target.mesh_id)).await?;
    let verified =
        filter_verified_lan_peers(raw, target.mesh_id, target.self_id, target.verified_members);
    let changed = lan_peer_fingerprint(&verified) != lan_peer_fingerprint(&peers_tx.borrow());
    if changed {
        tracing::debug!(
            mesh = %target.mesh_id,
            count = verified.len(),
            "verified LAN mDNS peer set updated"
        );
        let _ = peers_tx.send(verified.clone());
        if let Some(hook) = on_change {
            hook();
        }
    }
    Ok(verified)
}

/// Spawns a background LAN mDNS peer discovery loop tied to the returned [`LanPeerDiscovery`]
/// handle's lifetime.
pub fn spawn_lan_discovery(
    mesh_id: String,
    self_id: String,
    members_rx: watch::Receiver<BTreeSet<String>>,
    on_change: Option<crate::pen_links::ChangeHook>,
    transport: Option<Arc<dyn MdnsTransport>>,
) -> LanPeerDiscovery {
    spawn_lan_discovery_with_timing(
        mesh_id,
        self_id,
        members_rx,
        on_change,
        transport,
        MDNS_BROWSE_WINDOW,
        MDNS_DISCOVERY_INTERVAL,
    )
}

fn spawn_lan_discovery_with_timing(
    mesh_id: String,
    self_id: String,
    members_rx: watch::Receiver<BTreeSet<String>>,
    on_change: Option<crate::pen_links::ChangeHook>,
    transport: Option<Arc<dyn MdnsTransport>>,
    browse_window: Duration,
    interval: Duration,
) -> LanPeerDiscovery {
    let (peers_tx, peers_rx) = watch::channel(Vec::new());
    let task = tokio::spawn(run_lan_discovery_loop(
        mesh_id,
        self_id,
        members_rx,
        peers_tx,
        on_change,
        transport,
        browse_window,
        interval,
    ));
    LanPeerDiscovery {
        peers_rx,
        _task: AbortOnDrop(task),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_lan_discovery_loop(
    mesh_id: String,
    self_id: String,
    mut members_rx: watch::Receiver<BTreeSet<String>>,
    peers_tx: watch::Sender<Vec<DiscoveredPeer>>,
    on_change: Option<crate::pen_links::ChangeHook>,
    injected_transport: Option<Arc<dyn MdnsTransport>>,
    browse_window: Duration,
    interval: Duration,
) {
    let mut transport = injected_transport;
    let mut cache = DiscoveryCache::with_mesh_filter(mesh_id.clone());

    loop {
        if transport.is_none() {
            match UdpMdnsTransport::bind_v4().await {
                Ok(udp) => {
                    tracing::debug!(
                        mesh = %mesh_id,
                        "bound LAN mDNS UDP transport on 0.0.0.0:5353"
                    );
                    transport = Some(Arc::new(udp));
                }
                Err(err) => {
                    tracing::debug!(
                        %err,
                        mesh = %mesh_id,
                        "LAN mDNS transport unavailable; degrading gracefully"
                    );
                }
            }
        }

        if let Some(active) = transport.as_ref() {
            let members = members_rx.borrow().clone();
            let target = LanDiscoveryTarget {
                mesh_id: &mesh_id,
                self_id: &self_id,
                verified_members: &members,
            };
            if let Err(err) = run_lan_discovery_once(
                active.as_ref(),
                &mut cache,
                browse_window,
                &target,
                &peers_tx,
                on_change.as_ref(),
            )
            .await
            {
                tracing::debug!(
                    %err,
                    mesh = %mesh_id,
                    "LAN mDNS browse sweep failed; will retry"
                );
            }
        }

        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            changed = members_rx.changed() => {
                if changed.is_err() {
                    return;
                }
                let members = members_rx.borrow().clone();
                let cached = cache.peers(std::time::Instant::now(), Some(&mesh_id));
                let verified = filter_verified_lan_peers(cached, &mesh_id, &self_id, &members);
                if lan_peer_fingerprint(&verified) != lan_peer_fingerprint(&peers_tx.borrow()) {
                    tracing::debug!(
                        mesh = %mesh_id,
                        count = verified.len(),
                        "verified LAN mDNS peer set updated after membership change"
                    );
                    let _ = peers_tx.send(verified);
                    if let Some(hook) = on_change.as_ref() {
                        hook();
                    }
                }
            }
        }
    }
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
    /// Authoritative local drain registry bound onto `PeerAccess` for fail-closed remote dispatch.
    pub drain_registry: Option<Arc<crate::control::machine::MachineDrainRegistry>>,
    /// Fallback local machine device id used when binding `drain_registry` before `host.this_machine()` settles.
    pub local_device_id: Option<String>,
    /// Reconnect backoff policy for `goat2-raft` registration recovery.
    pub raft_reconnect_policy: RaftReconnectPolicy,
    /// Optional host-managed speech service mounted on the paired-phone Pen router.
    pub speech: Option<Arc<crate::speech::SpeechService>>,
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
        let mut last_channel_mismatch: Option<String> = None;
        loop {
            match node.check_channel() {
                Ok(()) => {
                    last_channel_mismatch = None;
                    if !node.left_mesh() {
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
                            Err(reason) => {
                                tracing::debug!(%reason, "pen service goat2 not running")
                            }
                        }
                    }
                }
                Err(goat2_mesh::pen::NodeError::OtherChannel { dir, found, want }) => {
                    let key = format!("{dir}:{found}:{want}");
                    if last_channel_mismatch.as_deref() != Some(key.as_str()) {
                        tracing::warn!(
                            dir = %dir,
                            found_channel = %found,
                            expected_channel = %want,
                            "pen service goat2 refused: Pen node directory belongs to another channel"
                        );
                        last_channel_mismatch = Some(key);
                    }
                }
                Err(_) => {
                    last_channel_mismatch = None;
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
    if let Some(drain_registry) = &mesh.drain_registry {
        let local_device_id = host
            .this_machine()
            .map(|m| m.node_id)
            .or_else(|| mesh.local_device_id.clone());
        if let Some(device_id) = local_device_id {
            access.bind_drain_registry(drain_registry.clone(), device_id);
        }
    }
    let first_members = member_ids(&first);
    access.set_members(first_members.clone());
    let (members_tx, members_rx) = watch::channel(first_members);
    let _lan_discovery = spawn_lan_discovery(
        first.mesh.clone(),
        first.self_id.clone(),
        members_rx,
        mesh.on_change.clone(),
        None,
    );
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
    let (peers, peer_rx) = mpsc::channel(512);
    let server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(host.clone(), access.clone(), options),
    ));
    let _server = AbortOnDrop(server);
    // a paired phone's streams (ServiceFrom::Client): the dedicated phone router, never the peer router
    let active_phones = Arc::new(crate::pen_links::ActiveClientStreams::default());
    let (phone_streams, mut raw_phone_rx) = mpsc::channel(128);
    let (tracked_phone_tx, phone_rx) = mpsc::channel(128);
    let phone_tracker = Arc::clone(&active_phones);
    let _phone_forwarder = AbortOnDrop(tokio::spawn(async move {
        while let Some((io, client)) = raw_phone_rx.recv().await {
            if tracked_phone_tx
                .send((phone_tracker.track(io), client))
                .await
                .is_err()
            {
                break;
            }
        }
    }));
    let push_data_dir = node.dir.parent().map(Path::to_path_buf);
    let phone_services = PhoneServices {
        assets: host.assets(),
        uploads: host.uploads(),
        speech: mesh.speech.clone(),
        push_target: Some(Arc::new(move || {
            push_data_dir.as_deref().and_then(push_target)
        })),
    };
    let phone_server = tokio::spawn(serve_phones(
        phone_rx,
        phone_router_with_services(
            host.clone(),
            mesh.phones.clone(),
            phone_gate,
            options,
            phone_services,
        ),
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
        active_phones.attach(links);
        let obs_host = host.clone();
        links.add_active_client_check(Arc::new(move || obs_host.has_fleet_observers()));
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
    // Reconcile periodically as TOFU bindings can arrive after the first snapshot, and expire
    // seven-day holds even on a host that stays running continuously.
    let _card_holds = pen_links.as_ref().map(|links| {
        host.reconcile_remote_card_holds(links);
        let host = host.clone();
        let links = links.clone();
        AbortOnDrop(tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            interval.tick().await;
            loop {
                interval.tick().await;
                host.reconcile_remote_card_holds(&links);
            }
        }))
    });
    // Replicated Raft control plane over Pen service `goat2-raft` (logical `goat2.raft`).
    // Degrades cleanly while recovering with bounded exponential backoff so `goat2` card links stay healthy.
    let active_cp = mesh
        .control_plane
        .as_ref()
        .filter(|cp| cp.is_active())
        .cloned();
    let _detach_cp = active_cp
        .as_ref()
        .map(|cp| DetachControlPlaneOnDrop(cp.clone()));
    let mut raft_backoff = RaftReconnectBackoff::new(mesh.raft_reconnect_policy);
    let mut raft_retry_at: Option<tokio::time::Instant> = None;
    let mut raft_reg: Option<RaftServiceSession> = None;
    let mut raft_connect_task: AbortTaskOnDrop<Result<RaftServiceSession, String>> =
        AbortTaskOnDrop(None);
    if let Some(cp) = &active_cp {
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
        // Spawn initial `goat2-raft` registration off the main select loop so a slow or stalled
        // Pen registration never blocks `goat2` deliveries, snapshots, or phone updates.
        let node_clone = node.clone();
        let mesh_id = first.mesh.clone();
        let self_id = first.self_id.clone();
        raft_connect_task.set(tokio::spawn(async move {
            register_raft_service(&node_clone, &mesh_id, &self_id).await
        }));
    }

    let mut last_snapshot = first.clone();
    sync_peer_access_and_paths(
        &access,
        &last_snapshot,
        &mesh.phones,
        active_cp.as_deref(),
        &mesh.bindings,
        pen_links.as_deref(),
    );
    let mut cp_membership_rx = active_cp.as_ref().map(|cp| cp.watch_membership());
    let mut phones_membership_rx = mesh.phones.watch_membership();

    let mut reopens = Reopens::default();
    loop {
        let raft_disconnected = raft_reg.is_none();
        let raft_connecting = raft_connect_task.is_some();
        let (mut raft_listener, mut raft_events) = match raft_reg.as_mut() {
            Some(r) => (Some(&mut r.listener), Some(&mut r.events)),
            None => (None, None),
        };
        let mut drop_raft_reason: Option<String> = None;
        let mut reconnected_raft: Option<RaftServiceSession> = None;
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
                        drop_raft_reason = Some("goat2-raft delivery listener closed".into());
                    }
                }
            }
            () = sleep_until_opt(raft_retry_at), if active_cp.is_some() && raft_disconnected && !raft_connecting && raft_retry_at.is_some() => {
                raft_retry_at = None;
                if let Some(cp) = &active_cp {
                    if !cp.is_active() {
                        cp.set_raft_service_health(None);
                    } else {
                        let node_clone = node.clone();
                        let mesh_id = first.mesh.clone();
                        let self_id = first.self_id.clone();
                        raft_connect_task.set(tokio::spawn(async move {
                            register_raft_service(&node_clone, &mesh_id, &self_id).await
                        }));
                    }
                }
            }
            joined = join_opt(&mut raft_connect_task), if raft_connecting => {
                if let Some(cp) = &active_cp {
                    if !cp.is_active() {
                        cp.set_raft_service_health(None);
                        raft_retry_at = None;
                    } else {
                        match joined {
                            Ok(Ok(session)) => {
                                cp.set_raft_service_health(Some(RaftServiceHealth::registered(
                                    raft_backoff.attempts(),
                                )));
                                reconnected_raft = Some(session);
                            }
                            Ok(Err(err)) => {
                                let delay = raft_backoff.on_failure(None);
                                tracing::warn!(
                                    %err,
                                    service = RAFT_SERVICE,
                                    attempt = raft_backoff.attempts(),
                                    wait_ms = delay.as_millis() as u64,
                                    "pen service goat2-raft registration failed; scheduling reconnect"
                                );
                                cp.set_raft_service_health(Some(RaftServiceHealth::reconnecting(
                                    raft_backoff.attempts(),
                                    err,
                                )));
                                raft_retry_at = Some(tokio::time::Instant::now() + delay);
                            }
                            Err(join_err) => {
                                let err = format!("raft registration task aborted: {join_err}");
                                let delay = raft_backoff.on_failure(None);
                                tracing::warn!(
                                    %err,
                                    service = RAFT_SERVICE,
                                    attempt = raft_backoff.attempts(),
                                    wait_ms = delay.as_millis() as u64,
                                    "pen service goat2-raft registration task failed; scheduling reconnect"
                                );
                                cp.set_raft_service_health(Some(RaftServiceHealth::reconnecting(
                                    raft_backoff.attempts(),
                                    err,
                                )));
                                raft_retry_at = Some(tokio::time::Instant::now() + delay);
                            }
                        }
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
                let next_members = member_ids(&snapshot);
                access.set_members(next_members.clone());
                let _ = members_tx.send(next_members);
                mesh.phones.set_node(node_info(node, &snapshot));
                if let Some(links) = &pen_links {
                    links.sync(&snapshot.members);
                }
                if let Some(cp) = &active_cp {
                    cp.sync_pen_snapshot(&snapshot.members, &mesh.bindings);
                }
                last_snapshot = snapshot;
                sync_peer_access_and_paths(
                    &access,
                    &last_snapshot,
                    &mesh.phones,
                    active_cp.as_deref(),
                    &mesh.bindings,
                    pen_links.as_deref(),
                );
            }
            changed = watch_changed_opt(&mut cp_membership_rx) => {
                if changed {
                    sync_peer_access_and_paths(
                        &access,
                        &last_snapshot,
                        &mesh.phones,
                        active_cp.as_deref(),
                        &mesh.bindings,
                        pen_links.as_deref(),
                    );
                } else {
                    cp_membership_rx = None;
                }
            }
            changed = phones_membership_rx.changed() => {
                if changed.is_ok() {
                    sync_peer_access_and_paths(
                        &access,
                        &last_snapshot,
                        &mesh.phones,
                        active_cp.as_deref(),
                        &mesh.bindings,
                        pen_links.as_deref(),
                    );
                }
            }
            event = events.recv() => match event {
                // an invite that is used up or burned ends at the node; its waiting pairings end at expiry or answer
                Some(RegistrationEvent::Line(_))
                | Some(RegistrationEvent::InviteExhausted { .. })
                | Some(RegistrationEvent::InviteBurned { .. }) => {}
                Some(RegistrationEvent::Replaced { id }) => {
                    tracing::warn!(
                        mesh = %first.mesh,
                        node = %first.self_id,
                        channel = ?node.channel,
                        service = SERVICE,
                        registration_id = %id,
                        "pen service goat2 registration was replaced by another host on this Pen node; only one host per Pen node channel may serve it"
                    );
                    return Ok(format!("registration {id} was replaced by another host"));
                }
                Some(RegistrationEvent::Closed) | None => return Ok("the registration ended".into()),
            },
            event = recv_opt(&mut raft_events) => match event {
                Some(RegistrationEvent::Line(_))
                | Some(RegistrationEvent::InviteExhausted { .. })
                | Some(RegistrationEvent::InviteBurned { .. }) => {}
                Some(RegistrationEvent::Replaced { id }) => {
                    drop_raft_reason = Some(format!(
                        "goat2-raft registration {id} was replaced by another host"
                    ));
                }
                Some(RegistrationEvent::Closed) | None => {
                    drop_raft_reason = Some("goat2-raft registration closed".into());
                }
            },
            // the node did not take the phone list: a broken registration stays broken, so register again
            () = mesh.phones.rejoin_wanted() => return Ok("the node did not take the phone list".into()),
        }
        if let Some(session) = reconnected_raft {
            raft_reg = Some(session);
        }
        if let Some(reason) = drop_raft_reason {
            let connected_for = raft_reg.take().map(|r| r.connected_at.elapsed());
            if let Some(cp) = &active_cp {
                if cp.is_active() {
                    let delay = raft_backoff.on_failure(connected_for);
                    tracing::warn!(
                        %reason,
                        service = RAFT_SERVICE,
                        attempt = raft_backoff.attempts(),
                        wait_ms = delay.as_millis() as u64,
                        "pen service goat2-raft disconnected; scheduling reconnect"
                    );
                    cp.set_raft_service_health(Some(RaftServiceHealth::reconnecting(
                        raft_backoff.attempts(),
                        reason,
                    )));
                    raft_retry_at = Some(tokio::time::Instant::now() + delay);
                } else {
                    cp.set_raft_service_health(None);
                    raft_retry_at = None;
                }
            }
        }
    }
}

struct RaftServiceSession {
    _pin_tx: watch::Sender<goat2_mesh::pen::DeliveryPin>,
    listener: DeliveryListener,
    events: mpsc::Receiver<RegistrationEvent>,
    _reg: Registration,
    connected_at: std::time::Instant,
}

async fn register_raft_service(
    node: &PenNode,
    mesh: &str,
    self_id: &str,
) -> Result<RaftServiceSession, String> {
    let raft_key = ServiceKey::random();
    let (raft_pin_tx, raft_pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
        channel: node.channel,
        key: raft_key.clone(),
        name: RAFT_SERVICE.into(),
        mesh: mesh.to_owned(),
        self_id: self_id.to_owned(),
    });
    let raft_listener = listen_deliveries(raft_pin)
        .await
        .map_err(|err| format!("delivery listener failed: {err}"))?;
    let mut reg = register(node, RAFT_SERVICE, raft_listener.port, &raft_key)
        .await
        .map_err(|err| format!("service registration failed: {err}"))?;
    let events = std::mem::replace(&mut reg.events, mpsc::channel(1).1);
    tracing::info!(
        %mesh,
        node = %self_id,
        service = RAFT_SERVICE,
        "pen service goat2-raft registered"
    );
    Ok(RaftServiceSession {
        _pin_tx: raft_pin_tx,
        listener: raft_listener,
        events,
        _reg: reg,
        connected_at: std::time::Instant::now(),
    })
}

/// Synchronizes `PeerAccess` members, revocations, and roles (`Phone` vs full `Peer`) from the
/// live Pen snapshot, paired phones list, and active Raft control-plane state, and forwards
/// observed peer transport paths (`Direct` vs `Relay`) into the control plane.
///
/// Full mesh peers — including active Raft cluster voters — retain `PeerRole::Peer` so cross-node
/// `RemoteDispatch`, `MemorySync`, `ReadUsage`, and `ControlRaft` all continue working across the
/// cluster; paired phones remain `PeerRole::Phone` (fail-closed on the peer router) and revoked
/// members are explicitly revoked.
pub(crate) fn sync_peer_access_and_paths(
    access: &PeerAccess,
    snapshot: &goat2_mesh::pen::Snapshot,
    phones: &crate::phones::Phones,
    control_plane: Option<&crate::control_plane::ControlPlaneHandle>,
    _bindings: &crate::pen_links::Bindings,
    pen_links: Option<&crate::pen_links::PenLinks>,
) {
    access.set_members(member_ids(snapshot));
    for revoked in &snapshot.revoked {
        access.revoke_member(revoked.node_id.clone());
    }

    let phone_ids: BTreeSet<String> = phones.rows().into_iter().map(|p| p.id).collect();
    let mut roles: BTreeMap<String, PeerRole> = BTreeMap::new();
    for member in &snapshot.members {
        if member.node_id == snapshot.self_id {
            continue;
        }
        let role = if phone_ids.contains(&member.node_id) {
            PeerRole::Phone
        } else {
            PeerRole::Peer
        };
        roles.insert(member.node_id.clone(), role);
    }
    for phone_id in phone_ids {
        roles.insert(phone_id, PeerRole::Phone);
    }
    access.set_member_roles(roles);

    if let (Some(cp), Some(links)) = (control_plane.filter(|cp| cp.is_active()), pen_links) {
        let mut observed_paths = Vec::new();
        for member in &snapshot.members {
            if member.node_id == snapshot.self_id {
                continue;
            }
            if let Some(path) = links.active_path_for_node(&member.node_id) {
                let voter_path = if path == MachinePath::Relay {
                    VoterPath::Relay
                } else {
                    VoterPath::Direct
                };
                observed_paths.push((member.node_id.clone(), voter_path));
            }
        }
        if !observed_paths.is_empty() {
            cp.observe_peer_paths(observed_paths);
        }
    }
}

struct AbortTaskOnDrop<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortTaskOnDrop<T> {
    fn set(&mut self, handle: tokio::task::JoinHandle<T>) {
        if let Some(prev) = self.0.replace(handle) {
            prev.abort();
        }
    }

    fn is_some(&self) -> bool {
        self.0.is_some()
    }
}

impl<T> Drop for AbortTaskOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

async fn join_opt<T>(task: &mut AbortTaskOnDrop<T>) -> Result<T, tokio::task::JoinError> {
    match task.0.as_mut() {
        Some(handle) => {
            let res = handle.await;
            task.0 = None;
            res
        }
        None => std::future::pending().await,
    }
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn watch_changed_opt(rx: &mut Option<watch::Receiver<u64>>) -> bool {
    match rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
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
        self.0.set_raft_service_health(None);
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
    use goat2_mesh::pen::PenChannel;

    #[test]
    fn phone_push_target_tracks_scratch_credentials() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
        let dir = tempfile::tempdir().unwrap();
        assert!(push_target(dir.path()).is_none());
        std::fs::write(
            dir.path().join("push-relay.json"),
            r#"{"baseUrl":"https://push.example"}"#,
        )
        .unwrap();
        assert!(push_target(dir.path()).is_none());
        let pen = pen_node(dir.path()).dir;
        std::fs::create_dir_all(&pen).unwrap();
        std::fs::write(
            pen.join("identity.json"),
            serde_json::json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])}).to_string(),
        )
        .unwrap();
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let claims = URL_SAFE_NO_PAD
            .encode(serde_json::json!({"nodeId": node, "accountId": "account"}).to_string());
        std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();
        let target = push_target(dir.path()).unwrap();
        assert_eq!(target.base_url, "https://push.example");
        assert_eq!(target.account_id, "account");
    }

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
                            let answer = goat2_mesh::pen::taken_list_answer(&v);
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
            drain_registry: None,
            local_device_id: None,
            raft_reconnect_policy: RaftReconnectPolicy::default(),
            speech: None,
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
                            let answer = goat2_mesh::pen::taken_list_answer(&v);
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
            drain_registry: None,
            local_device_id: None,
            raft_reconnect_policy: RaftReconnectPolicy::default(),
            speech: None,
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

    #[test]
    fn spawn_supervisor_returns_none_for_uninitialized_and_left_mesh_dirs() {
        // 1. Scratch data directory without `<data_dir>/pen/channel` never spawns a supervisor.
        let scratch = tempfile::tempdir().unwrap();
        assert!(spawn_supervisor(scratch.path()).is_none());

        // 2. Initialized node that has left its mesh (`pen/left` present) never spawns a supervisor.
        let left = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(left.path().join("pen")).unwrap();
        std::fs::write(left.path().join("pen/channel"), "release\n").unwrap();
        std::fs::write(left.path().join("pen/left"), "").unwrap();
        assert!(spawn_supervisor(left.path()).is_none());

        // 3. Mismatched channel record (`dev` in a release data dir) never spawns a supervisor.
        let wrong_channel = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(wrong_channel.path().join("pen")).unwrap();
        std::fs::write(wrong_channel.path().join("pen/channel"), "dev\n").unwrap();
        assert!(spawn_supervisor(wrong_channel.path()).is_none());

        // 4. Initialized node marked down (`pen/down` present) never spawns a supervisor.
        let down = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(down.path().join("pen")).unwrap();
        std::fs::write(down.path().join("pen/channel"), "release\n").unwrap();
        std::fs::write(down.path().join("pen/down"), "").unwrap();
        assert!(spawn_supervisor(down.path()).is_none());
    }

    #[tokio::test]
    async fn spawn_managed_runs_and_aborts_cleanly_in_scratch_dir() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let (store, _) = crate::store::LaneAStore::open_unsynced(&data).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        let mesh = MeshParts {
            links: crate::remote_links::RemoteLinks::new(),
            bindings: Arc::new(crate::pen_links::Bindings::load(&data)),
            alerts: Arc::new(Default::default()),
            current: Arc::new(std::sync::Mutex::new(None)),
            phones: Arc::new(crate::phones::Phones::in_memory()),
            on_change: None,
            control_plane: None,
            drain_registry: None,
            local_device_id: None,
            raft_reconnect_policy: RaftReconnectPolicy::default(),
            speech: None,
        };

        let handle: tokio::task::JoinHandle<()> =
            spawn_managed(Arc::new(host), data, WsOptions::default(), mesh);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!handle.is_finished());
        handle.abort();
        let _ = handle.await;
    }

    struct MockMdnsTransport {
        incoming: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
    }

    impl MockMdnsTransport {
        fn new(packets: Vec<Vec<u8>>) -> Self {
            Self {
                incoming: std::sync::Mutex::new(packets.into()),
            }
        }
    }

    impl MdnsTransport for MockMdnsTransport {
        fn send<'a>(
            &'a self,
            _packet: &'a [u8],
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), MdnsError>> + Send + 'a>>
        {
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(
            &'a self,
            buf: &'a mut [u8],
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<usize, MdnsError>> + Send + 'a>,
        > {
            let next = self.incoming.lock().unwrap().pop_front();
            Box::pin(async move {
                match next {
                    Some(pkt) => {
                        let n = pkt.len().min(buf.len());
                        buf[..n].copy_from_slice(&pkt[..n]);
                        Ok(n)
                    }
                    None => {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        Ok(0)
                    }
                }
            })
        }
    }

    fn make_mdns_peer(
        instance: &str,
        node_id: &str,
        mesh_id: &str,
        port: u16,
        addrs: Vec<std::net::IpAddr>,
    ) -> DiscoveredPeer {
        DiscoveredPeer {
            node_id: node_id.to_owned(),
            mesh_id: mesh_id.to_owned(),
            instance_name: instance.to_owned(),
            host: format!("{instance}.local."),
            port,
            addrs,
            version: "2.0.0".to_owned(),
            txt: std::collections::BTreeMap::new(),
            observed_at: std::time::Instant::now(),
            ttl: Duration::from_secs(120),
        }
    }

    #[tokio::test]
    async fn lan_discovery_filters_verified_members_and_notifies_on_change() {
        use std::net::{IpAddr, Ipv4Addr};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mesh_id = "mesh-alpha";
        let self_id = "node-self";
        let member_a = "node-member-a";
        let member_b = "node-member-b";
        let member_c = "node-member-c";
        let outsider = "node-outsider";

        let verified_members: BTreeSet<String> = [
            self_id.to_owned(),
            member_a.to_owned(),
            member_b.to_owned(),
            member_c.to_owned(),
        ]
        .into_iter()
        .collect();

        let self_peer = make_mdns_peer(
            "self-box",
            self_id,
            mesh_id,
            42420,
            vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))],
        );
        let valid_member = make_mdns_peer(
            "studio-a",
            member_a,
            mesh_id,
            42421,
            vec![
                "127.0.0.1".parse().unwrap(),
                "169.254.169.254".parse().unwrap(),
                IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)),
            ],
        );
        let outsider_peer = make_mdns_peer(
            "outsider",
            outsider,
            mesh_id,
            42422,
            vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 30))],
        );
        let other_mesh_peer = make_mdns_peer(
            "other-mesh",
            member_b,
            "mesh-beta",
            42423,
            vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 40))],
        );
        let ssrf_member = make_mdns_peer(
            "ssrf-member",
            member_c,
            mesh_id,
            42424,
            vec![
                "127.0.0.1".parse().unwrap(),
                "169.254.169.254".parse().unwrap(),
                "fd00:ec2::254".parse().unwrap(),
            ],
        );

        // 1. Direct filter_verified_lan_peers test (including IPv4-mapped IPv6 canonicalization).
        let direct = filter_verified_lan_peers(
            vec![
                self_peer.clone(),
                make_mdns_peer(
                    "studio-a",
                    member_a,
                    mesh_id,
                    42421,
                    vec![
                        "127.0.0.1".parse().unwrap(),
                        "::ffff:169.254.169.254".parse().unwrap(),
                        "::ffff:192.168.1.20".parse().unwrap(),
                    ],
                ),
                outsider_peer.clone(),
                other_mesh_peer.clone(),
                ssrf_member.clone(),
            ],
            mesh_id,
            self_id,
            &verified_members,
        );
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].node_id, member_a);
        assert_eq!(
            direct[0].addrs,
            vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))]
        );

        // 2. End-to-end mDNS sweep via run_lan_discovery_once + MockMdnsTransport.
        let svc = goat2_mesh::pen::MDNS_SERVICE_TYPE;
        let packets = vec![
            goat2_mesh::pen::encode_announcement(&self_peer, svc, 120).unwrap(),
            goat2_mesh::pen::encode_announcement(&valid_member, svc, 120).unwrap(),
            goat2_mesh::pen::encode_announcement(&outsider_peer, svc, 120).unwrap(),
            goat2_mesh::pen::encode_announcement(&other_mesh_peer, svc, 120).unwrap(),
            goat2_mesh::pen::encode_announcement(&ssrf_member, svc, 120).unwrap(),
        ];
        let transport = MockMdnsTransport::new(packets);
        let mut cache = DiscoveryCache::with_mesh_filter(mesh_id);
        let (peers_tx, peers_rx) = watch::channel(Vec::new());
        let change_count = Arc::new(AtomicUsize::new(0));
        let hook: crate::pen_links::ChangeHook = {
            let change_count = Arc::clone(&change_count);
            Arc::new(move || {
                change_count.fetch_add(1, Ordering::SeqCst);
            })
        };
        let target = LanDiscoveryTarget {
            mesh_id,
            self_id,
            verified_members: &verified_members,
        };

        let found = run_lan_discovery_once(
            &transport,
            &mut cache,
            Duration::from_millis(40),
            &target,
            &peers_tx,
            Some(&hook),
        )
        .await
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node_id, member_a);
        assert_eq!(
            found[0].addrs,
            vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))]
        );
        assert_eq!(peers_rx.borrow().len(), 1);
        assert_eq!(change_count.load(Ordering::SeqCst), 1);

        // Unchanged refresh does not spuriously re-trigger on_change.
        let refresh_transport = MockMdnsTransport::new(vec![
            goat2_mesh::pen::encode_announcement(&valid_member, svc, 120).unwrap(),
        ]);
        let found_again = run_lan_discovery_once(
            &refresh_transport,
            &mut cache,
            Duration::from_millis(40),
            &target,
            &peers_tx,
            Some(&hook),
        )
        .await
        .unwrap();
        assert_eq!(found_again.len(), 1);
        assert_eq!(change_count.load(Ordering::SeqCst), 1);

        // 3. Background loop via spawn_lan_discovery_with_timing publishes peers and reacts
        //    immediately when a member leaves the Pen snapshot.
        let (members_tx, members_rx) = watch::channel(verified_members);
        let bg_transport: Arc<dyn MdnsTransport> = Arc::new(MockMdnsTransport::new(vec![
            goat2_mesh::pen::encode_announcement(&valid_member, svc, 120).unwrap(),
        ]));
        let bg_changes = Arc::new(AtomicUsize::new(0));
        let bg_hook: crate::pen_links::ChangeHook = {
            let bg_changes = Arc::clone(&bg_changes);
            Arc::new(move || {
                bg_changes.fetch_add(1, Ordering::SeqCst);
            })
        };
        let discovery = spawn_lan_discovery_with_timing(
            mesh_id.to_owned(),
            self_id.to_owned(),
            members_rx,
            Some(bg_hook),
            Some(bg_transport),
            Duration::from_millis(40),
            Duration::from_secs(30),
        );
        let mut sub = discovery.subscribe();
        tokio::time::timeout(Duration::from_secs(2), sub.changed())
            .await
            .expect("timed out waiting for background LAN peer discovery")
            .unwrap();
        assert_eq!(discovery.peers().len(), 1);
        assert_eq!(discovery.peers()[0].node_id, member_a);
        assert_eq!(bg_changes.load(Ordering::SeqCst), 1);

        // Removing member_a from Pen membership immediately drops it from verified LAN peers.
        members_tx
            .send([self_id.to_owned()].into_iter().collect())
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), sub.changed())
            .await
            .expect("timed out waiting for membership revocation update")
            .unwrap();
        assert!(discovery.peers().is_empty());
        assert_eq!(bg_changes.load(Ordering::SeqCst), 2);
        drop(discovery);
    }

    #[test]
    fn raft_reconnect_backoff_doubles_caps_and_resets_after_stable_session() {
        let mut backoff = RaftReconnectBackoff::new(RaftReconnectPolicy {
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(4),
            stable_after: Duration::from_secs(60),
        });
        assert_eq!(backoff.attempts(), 0);
        assert_eq!(backoff.on_failure(None), Duration::from_millis(250));
        assert_eq!(backoff.attempts(), 1);
        assert_eq!(
            backoff.on_failure(Some(Duration::from_secs(1))),
            Duration::from_millis(500)
        );
        assert_eq!(
            backoff.on_failure(Some(Duration::from_secs(2))),
            Duration::from_secs(1)
        );
        assert_eq!(backoff.on_failure(None), Duration::from_secs(2));
        assert_eq!(backoff.on_failure(None), Duration::from_secs(4));
        assert_eq!(backoff.on_failure(None), Duration::from_secs(4));
        // After a stable session >= stable_after, next failure resets back to initial_delay.
        assert_eq!(
            backoff.on_failure(Some(Duration::from_secs(60))),
            Duration::from_millis(250)
        );
        assert_eq!(backoff.attempts(), 7);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn goat2_raft_recovers_after_initial_failure_and_disconnect_with_health_reporting() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let dir = tempfile::Builder::new()
            .prefix("rdpenraftrec")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

        let raft_attempts = Arc::new(AtomicUsize::new(0));
        let goat2_attempts = Arc::new(AtomicUsize::new(0));
        let (drop_raft_tx, drop_raft_rx) = tokio::sync::watch::channel(false);
        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<String>();

        let fake_node = {
            let raft_attempts = raft_attempts.clone();
            let goat2_attempts = goat2_attempts.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let raft_attempts = raft_attempts.clone();
                    let goat2_attempts = goat2_attempts.clone();
                    let mut drop_raft_rx = drop_raft_rx.clone();
                    let event_tx = event_tx.clone();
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
                            if name == SERVICE {
                                goat2_attempts.fetch_add(1, Ordering::SeqCst);
                                let _ = event_tx.send("goat2:registered".into());
                                let answer = serde_json::json!({
                                    "t": "registered",
                                    "id": "reg-goat2",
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
                                    let answer = goat2_mesh::pen::taken_list_answer(&v);
                                    if r.get_mut()
                                        .write_all(format!("{answer}\n").as_bytes())
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                            } else if name == RAFT_SERVICE {
                                let attempt = raft_attempts.fetch_add(1, Ordering::SeqCst) + 1;
                                if attempt == 1 {
                                    // Simulate initial registration failure.
                                    let err = serde_json::json!({"t": "error", "error": "temporary raft failure"});
                                    let _ =
                                        r.get_mut().write_all(format!("{err}\n").as_bytes()).await;
                                    let _ = event_tx.send("raft:failed-1".into());
                                    return;
                                }
                                let answer = serde_json::json!({
                                    "t": "registered",
                                    "id": format!("reg-raft-{attempt}"),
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
                                let _ = event_tx.send(format!("raft:registered-{attempt}"));
                                if attempt == 2 {
                                    // Wait for test signal, then drop the goat2-raft registration.
                                    let _ = drop_raft_rx.wait_for(|v| *v).await;
                                    let _ = event_tx.send("raft:dropped-2".into());
                                    return;
                                }
                                let mut rest = String::new();
                                while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                            }
                        }
                    });
                }
            })
        };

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
        let mesh = MeshParts {
            links: crate::remote_links::RemoteLinks::new(),
            bindings: Arc::new(crate::pen_links::Bindings::load(&data)),
            alerts: Arc::new(Default::default()),
            current: Arc::new(std::sync::Mutex::new(None)),
            phones: Arc::new(crate::phones::Phones::in_memory()),
            on_change: None,
            control_plane: Some(cp.clone()),
            drain_registry: None,
            local_device_id: None,
            raft_reconnect_policy: RaftReconnectPolicy {
                initial_delay: Duration::from_millis(20),
                max_delay: Duration::from_millis(100),
                stable_after: Duration::from_secs(60),
            },
            speech: None,
        };

        let run = spawn(Arc::new(host), data.clone(), WsOptions::default(), mesh);

        // Wait until attempt 2 registers goat2-raft cleanly after attempt 1 failed.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut saw_failed_1 = false;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let ev = tokio::time::timeout(remaining, event_rx.recv())
                .await
                .expect("timed out waiting for initial raft recovery")
                .expect("fake pen closed");
            if ev == "raft:failed-1" {
                saw_failed_1 = true;
            }
            if ev == "raft:registered-2" {
                break;
            }
        }
        assert!(saw_failed_1, "attempt 1 must have failed first");

        // Poll health until Registered with reconnect_attempts == 1.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let health = cp.health_snapshot().await;
            if let Some(ref rs) = health.raft_service
                && rs.state == crate::control_plane::RaftServiceState::Registered
                && rs.reconnect_attempts == 1
                && rs.last_error.is_none()
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected Registered health after first recovery, got {:?}",
                health.raft_service
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Now drop attempt 2 and verify automatic recovery to attempt 3 while goat2 stays up.
        drop_raft_tx.send_replace(true);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let ev = tokio::time::timeout(remaining, event_rx.recv())
                .await
                .expect("timed out waiting for post-disconnect raft recovery")
                .expect("fake pen closed");
            if ev == "raft:registered-3" {
                break;
            }
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let health = cp.health_snapshot().await;
            if let Some(ref rs) = health.raft_service
                && rs.state == crate::control_plane::RaftServiceState::Registered
                && rs.reconnect_attempts == 2
                && rs.last_error.is_none()
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected Registered health with 2 reconnect attempts, got {:?}",
                health.raft_service
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            goat2_attempts.load(Ordering::SeqCst),
            1,
            "primary goat2 registration must never be disrupted during goat2-raft recovery"
        );

        // Exiting the run resets raft service health cleanly via DetachControlPlaneOnDrop.
        run.abort();
        let _ = run.await;
        assert_eq!(cp.raft_service_health(), None);

        fake_node.abort();
        cp.shutdown().await;
    }

    #[tokio::test]
    async fn sync_peer_access_assigns_voter_phone_peer_roles_and_enforces_bound_drain_registry() {
        use goat2_fleet::admission::DrainState;

        let dir = tempfile::tempdir().unwrap();
        let self_pen = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let voter_pen = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
        let voter3_pen = "ffffffffffffffffffffffffff";
        let peer_pen = "cccccccccccccccccccccccccc";
        let phone_pen = "dddddddddddddddddddddddddd";
        let revoked_pen = "eeeeeeeeeeeeeeeeeeeeeeeeee";
        let key_a = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

        // Start a 3-voter cluster config so voter_pen and voter3_pen are active Raft voters.
        let cp = crate::control_plane::ControlPlaneHandle::start(
            crate::control_plane::ControlPlaneConfig::cluster_member(
                dir.path().to_path_buf(),
                "machine-1".into(),
                1,
                "cluster-roles",
                false,
            )
            .with_peers(vec![
                crate::control_plane::ClusterPeerConfig::new(2, "machine-2")
                    .with_pen_node_id(voter_pen),
                crate::control_plane::ClusterPeerConfig::new(3, "machine-3")
                    .with_pen_node_id(voter3_pen),
            ])
            .with_bootstrap_initial_voters(true),
        )
        .await
        .unwrap();

        // Add paired phone into phones.json.
        std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
        std::fs::write(
            dir.path().join("mesh/phones.json"),
            serde_json::to_vec(&serde_json::json!({
                "phones": [{
                    "id": phone_pen,
                    "noisePub": key_a,
                    "name": "Phone",
                    "platform": "ios",
                    "pairedAt": "2026-12-01T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let phones = Arc::new(crate::phones::Phones::load(dir.path()));
        let bindings = crate::pen_links::Bindings::in_memory();

        let snapshot = goat2_mesh::pen::Snapshot {
            generation: 1,
            mesh: "mmmmmmmmmmmmmmmmmmmmmmmmmm".into(),
            self_id: self_pen.into(),
            members: vec![
                goat2_mesh::pen::SnapshotMember {
                    node_id: self_pen.into(),
                    noise_pub: key_a.into(),
                    name: "Self".into(),
                    online: true,
                },
                goat2_mesh::pen::SnapshotMember {
                    node_id: voter_pen.into(),
                    noise_pub: key_a.into(),
                    name: "Voter".into(),
                    online: true,
                },
                goat2_mesh::pen::SnapshotMember {
                    node_id: peer_pen.into(),
                    noise_pub: key_a.into(),
                    name: "Peer".into(),
                    online: true,
                },
                goat2_mesh::pen::SnapshotMember {
                    node_id: phone_pen.into(),
                    noise_pub: key_a.into(),
                    name: "Phone".into(),
                    online: true,
                },
            ],
            revoked: vec![goat2_mesh::pen::SnapshotRevoked {
                node_id: revoked_pen.into(),
                name: "Revoked".into(),
            }],
            relays: Vec::new(),
        };

        let access = PeerAccess::new(self_pen);
        let drain_registry = Arc::new(crate::control::machine::MachineDrainRegistry::new());
        access.bind_drain_registry(drain_registry.clone(), "machine-1".into());

        // Full Raft cluster peer retains PeerRole::Peer (ControlRaft + RemoteDispatch + MemorySync
        // + ReadUsage), paired phone gets PeerRole::Phone (all capabilities denied), and revoked
        // / non-member nodes fail closed.
        sync_peer_access_and_paths(&access, &snapshot, &phones, Some(&cp), &bindings, None);
        assert_eq!(access.member_role(voter_pen), Some(PeerRole::Peer));
        assert_eq!(access.member_role(peer_pen), Some(PeerRole::Peer));
        assert_eq!(access.member_role(phone_pen), Some(PeerRole::Phone));
        assert!(access.is_revoked(revoked_pen));
        assert!(access.peer_may(voter_pen, PeerCapability::ControlRaft));
        assert!(access.peer_may(voter_pen, PeerCapability::RemoteDispatch));
        assert!(access.peer_may(voter_pen, PeerCapability::MemorySync));
        assert!(access.peer_may(voter_pen, PeerCapability::ReadUsage));
        assert!(access.peer_may(peer_pen, PeerCapability::RemoteDispatch));
        assert!(!access.peer_may(phone_pen, PeerCapability::ReadCards));
        assert!(!access.peer_may(phone_pen, PeerCapability::ControlRaft));
        assert!(!access.peer_may(revoked_pen, PeerCapability::ReadCards));
        assert!(!access.peer_may("zzzzzzzzzzzzzzzzzzzzzzzzzz", PeerCapability::ReadCards));

        // Bound drain registry reports live drain state while keeping stream-level RemoteDispatch
        // open so running work / receipt replays are never cut off (new launches fail closed in
        // handle_remote_launch).
        assert_eq!(drain_registry.cordon("machine-1"), Ok(DrainState::Cordoned));
        assert_eq!(access.reported_drain_state(), Some(DrainState::Cordoned));
        assert!(access.peer_may(peer_pen, PeerCapability::RemoteDispatch));
        assert!(access.peer_may(peer_pen, PeerCapability::ReadHostStatus));

        assert_eq!(drain_registry.uncordon("machine-1"), Ok(DrainState::Active));
        assert_eq!(access.reported_drain_state(), Some(DrainState::Active));
        assert!(access.peer_may(peer_pen, PeerCapability::RemoteDispatch));

        cp.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stalled_goat2_raft_registration_does_not_block_goat2_snapshots_or_deliveries() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let dir = tempfile::Builder::new()
            .prefix("rdpenraftstall")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

        let (raft_started_tx, mut raft_started_rx) = mpsc::unbounded_channel::<()>();
        let (release_raft_tx, release_raft_rx) = tokio::sync::watch::channel(false);
        let (send_snap2_tx, send_snap2_rx) = tokio::sync::watch::channel(false);

        let fake_node = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let raft_started_tx = raft_started_tx.clone();
                let mut release_raft_rx = release_raft_rx.clone();
                let mut send_snap2_rx = send_snap2_rx.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if op["op"] == "watch.snapshot" {
                        let snap1 = snapshot_line(1, "https://relay-1.example");
                        if r.get_mut().write_all(snap1.as_bytes()).await.is_err() {
                            return;
                        }
                        if send_snap2_rx.wait_for(|v| *v).await.is_ok() {
                            let snap2 = snapshot_line(2, "https://relay-2.example");
                            let _ = r.get_mut().write_all(snap2.as_bytes()).await;
                        }
                        let mut rest = String::new();
                        while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                    } else if op["op"] == "service.register" {
                        let name = op["name"].as_str().unwrap_or("").to_owned();
                        if name == RAFT_SERVICE {
                            // Signal that goat2-raft registration started, then stall until released.
                            let _ = raft_started_tx.send(());
                            let _ = release_raft_rx.wait_for(|v| *v).await;
                        }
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
                            let answer = goat2_mesh::pen::taken_list_answer(&v);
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
            phones: phones.clone(),
            on_change: None,
            control_plane: Some(cp.clone()),
            drain_registry: None,
            local_device_id: None,
            raft_reconnect_policy: RaftReconnectPolicy {
                initial_delay: Duration::from_millis(20),
                max_delay: Duration::from_millis(100),
                stable_after: Duration::from_secs(60),
            },
            speech: None,
        };

        let run = spawn(Arc::new(host), data.clone(), WsOptions::default(), mesh);

        // Wait until goat2-raft registration is actively stalled inside the child task.
        tokio::time::timeout(Duration::from_secs(5), raft_started_rx.recv())
            .await
            .expect("goat2-raft registration started")
            .expect("channel open");

        // While goat2-raft is STILL stalled, send snapshot #2 and verify the main Pen loop applies
        // it immediately without waiting for goat2-raft.
        send_snap2_tx.send_replace(true);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if phones.node_for_test().map(|n| n.relays)
                == Some(vec!["https://relay-2.example".to_owned()])
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "main Pen loop was blocked while goat2-raft registration was stalled"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            cp.raft_service_health().is_none(),
            "goat2-raft should still be in-flight while snapshot #2 was applied"
        );

        // Now unblock goat2-raft and confirm it completes cleanly to Registered.
        release_raft_tx.send_replace(true);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(health) = cp.raft_service_health()
                && health.state == crate::control_plane::RaftServiceState::Registered
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "goat2-raft did not complete registration after unblocking"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        run.abort();
        let _ = run.await;
        fake_node.abort();
        cp.shutdown().await;
    }

    /// Two apps of different channels on one machine: Nightly (`~/.goat2`, Release Pen channel,
    /// owns `~/.goat2/pen`) and Dev (`~/.goat2-dev`, Dev Pen channel, no Pen node of its own)
    /// run side by side without Dev ever touching Nightly's Pen node or displacing its registration.
    #[cfg(unix)]
    #[tokio::test]
    async fn nightly_release_and_dev_without_pen_node_run_side_by_side_without_conflict() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let home = tempfile::Builder::new()
            .prefix("n14ch")
            .tempdir_in("/tmp")
            .unwrap();
        let home_path = std::fs::canonicalize(home.path()).unwrap();
        let nightly_data = home_path.join(".goat2");
        let dev_data = home_path.join(".goat2-dev");
        std::fs::create_dir_all(nightly_data.join("pen")).unwrap();
        std::fs::create_dir_all(&dev_data).unwrap();
        std::fs::write(nightly_data.join("pen/channel"), "release\n").unwrap();

        assert_eq!(pen_channel(&nightly_data), PenChannel::Release);
        assert_eq!(pen_channel(&dev_data), PenChannel::Dev);
        assert_eq!(pen_node(&nightly_data).dir, nightly_data.join("pen"));
        assert_eq!(pen_node(&dev_data).dir, dev_data.join("pen"));
        assert!(pen_node(&nightly_data).check_channel().is_ok());
        assert!(matches!(
            pen_node(&dev_data).check_channel(),
            Err(goat2_mesh::pen::NodeError::NoRecord(_))
        ));

        let listener =
            tokio::net::UnixListener::bind(nightly_data.join("pen/control.sock")).unwrap();
        let (seen, mut events) = mpsc::unbounded_channel::<&'static str>();
        let fake_node = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if op["op"] == "watch.snapshot" {
                        let _ = seen.send("watch");
                        let _ = r
                            .get_mut()
                            .write_all(snapshot_line(1, "https://nightly.example").as_bytes())
                            .await;
                        let mut rest = String::new();
                        while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                    } else if op["op"] == "service.register" {
                        let _ = seen.send("register");
                        let answer = serde_json::json!({
                            "t": "registered",
                            "id": "r-nightly",
                            "name": "goat2",
                            "port": op["port"],
                        });
                        let _ = r
                            .get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await;
                        loop {
                            let mut next = String::new();
                            if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                                let _ = seen.send("register_closed");
                                return;
                            }
                            let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                            let answer = goat2_mesh::pen::taken_list_answer(&v);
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

        let open_host = |dir: &Path| {
            let (store, _) = crate::store::LaneAStore::open_unsynced(dir).unwrap();
            let host = crate::core::Host::open(
                crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
                Arc::new(store),
                Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
                crate::stall::StallRecorder::open(dir).unwrap(),
            )
            .unwrap();
            let phones = Arc::new(crate::phones::Phones::in_memory());
            let mesh = MeshParts {
                links: crate::remote_links::RemoteLinks::new(),
                bindings: Arc::new(crate::pen_links::Bindings::load(dir)),
                alerts: Arc::new(Default::default()),
                current: Arc::new(std::sync::Mutex::new(None)),
                phones: phones.clone(),
                on_change: None,
                control_plane: None,
                drain_registry: None,
                local_device_id: None,
                raft_reconnect_policy: RaftReconnectPolicy::default(),
                speech: None,
            };
            (Arc::new(host), phones, mesh)
        };

        let (nightly_host, nightly_phones, nightly_mesh) = open_host(&nightly_data);
        let (dev_host, dev_phones, dev_mesh) = open_host(&dev_data);

        // Deterministically verify Dev's direct session() check fails closed (no Dev Pen node)
        // without touching Nightly's Release Pen socket.
        let dev_ws_host: Arc<dyn WsHost> = dev_host.clone();
        let dev_err = session(
            &dev_ws_host,
            &pen_node(&dev_data),
            WsOptions::default(),
            &dev_mesh,
        )
        .await
        .expect_err("Dev host without a Dev Pen node must fail closed immediately");
        assert!(
            dev_err.contains(".goat2-dev/pen"),
            "Dev refusal should reference Dev's own Pen folder, got: {dev_err}"
        );

        let nightly_run = spawn(
            nightly_host,
            nightly_data.clone(),
            WsOptions::default(),
            nightly_mesh,
        );
        let dev_run = spawn(dev_host, dev_data.clone(), WsOptions::default(), dev_mesh);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if nightly_phones.node_for_test().map(|n| n.relays)
                == Some(vec!["https://nightly.example".to_owned()])
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "nightly host did not register on its Release Pen node"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            dev_phones.node_for_test().is_none(),
            "Dev host without a Dev Pen node must never attach to Nightly's Release Pen node"
        );

        let mut got = Vec::new();
        while let Ok(ev) = events.try_recv() {
            got.push(ev);
        }
        assert_eq!(
            got.iter().filter(|e| **e == "register").count(),
            1,
            "only Nightly should register on the Release Pen node: {got:?}"
        );
        assert!(
            !got.contains(&"register_closed"),
            "Nightly registration must stay intact: {got:?}"
        );

        nightly_run.abort();
        dev_run.abort();
        fake_node.abort();
    }

    /// When another host replaces this host's `goat2` registration on the same Pen node, Pen emits
    /// `{"t":"replaced","id":old.id}` (`pen/internal/daemon/services.go:500`), and `session`
    /// returns the explicit replacement reason naming the displaced registration id.
    #[cfg(unix)]
    #[tokio::test]
    async fn replaced_registration_reports_displaced_id() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let dir = tempfile::Builder::new()
            .prefix("n14rep")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

        let fake_node = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if op["op"] == "watch.snapshot" {
                        let _ = r
                            .get_mut()
                            .write_all(snapshot_line(1, "https://r.example").as_bytes())
                            .await;
                        let mut rest = String::new();
                        while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                    } else if op["op"] == "service.register" {
                        let reg = serde_json::json!({
                            "t": "registered",
                            "id": "r1",
                            "name": "goat2",
                            "port": op["port"],
                        });
                        let _ = r.get_mut().write_all(format!("{reg}\n").as_bytes()).await;
                        // Answer the initial service.clients sync so phones.attach succeeds
                        // before the Pen node sends the Replaced event carrying old.id ("r1").
                        let mut next = String::new();
                        if r.read_line(&mut next).await.unwrap_or(0) > 0 {
                            let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                            let clients = goat2_mesh::pen::taken_list_answer(&v);
                            let replaced = serde_json::json!({"t": "replaced", "id": "r1"});
                            let _ = r
                                .get_mut()
                                .write_all(format!("{clients}\n{replaced}\n").as_bytes())
                                .await;
                        }
                    }
                });
            }
        });

        let (store, _) = crate::store::LaneAStore::open_unsynced(&data).unwrap();
        let host: Arc<dyn WsHost> = Arc::new(
            crate::core::Host::open(
                crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into()),
                Arc::new(store),
                Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
                crate::stall::StallRecorder::open(&data).unwrap(),
            )
            .unwrap(),
        );
        let mesh = MeshParts {
            links: crate::remote_links::RemoteLinks::new(),
            bindings: Arc::new(crate::pen_links::Bindings::load(&data)),
            alerts: Arc::new(Default::default()),
            current: Arc::new(std::sync::Mutex::new(None)),
            phones: Arc::new(crate::phones::Phones::in_memory()),
            on_change: None,
            control_plane: None,
            drain_registry: None,
            local_device_id: None,
            raft_reconnect_policy: RaftReconnectPolicy::default(),
            speech: None,
        };
        let node = pen_node(&data);
        let reason = tokio::time::timeout(
            Duration::from_secs(5),
            session(&host, &node, WsOptions::default(), &mesh),
        )
        .await
        .expect("session must end promptly on replacement")
        .expect("replacement ends the run cleanly");
        assert_eq!(reason, "registration r1 was replaced by another host");

        fake_node.abort();
    }
}
