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
use goat2_mesh::pen::{
    ControlError, DeliveryListener, PenNode, Registration, RegistrationEvent, ServiceKey,
    SnapshotWatch, WatchStale, listen_deliveries, register, watch_snapshots,
};
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::control_plane::{RaftServiceHealth, VoterPath};
use crate::ws::WsOptions;
use crate::ws::peer::{PeerAccess, PeerCapability, PeerIo, PeerRole, peer_router, serve_peers};
use crate::ws::phone::{
    PhoneDeliveryClient, PhoneGate, PhoneServices, phone_router_with_services,
    serve_phones_and_temp_web,
};
use goat2_host_mesh::memory::sync as mem_sync;

// The service name and this host's Pen channel and node live in goat2-host-peer (PART_HOT Wave 2 W2-boot).
pub use goat2_host_peer::pen::{SERVICE, pen_channel, pen_node, should_supervise};
pub use goat2_host_peer::pen_retry::RaftReconnectPolicy;
use goat2_host_peer::pen_retry::{RETRY, RaftReconnectBackoff, Reopens, next_restart};

/// The longest a run serves on a member list it cannot refresh (its watch ended and is being opened again, or opened
/// and sent nothing): past it the run ends and every stream closes, so a member removed meanwhile keeps no access.
pub(crate) const SNAPSHOT_STALE_LIMIT: Duration = Duration::from_secs(15);

/// Derives the channel's primary dedicated Pen push relay URL (`pen/internal/relays/{release,dev}.txt`
/// entry 0, approved by mobile `RelayCredentialPolicy`) when the node has not left its mesh, is not
/// marked down, does not belong to another channel, and has not opted out of allowlisted relays.
fn default_push_relay_url(data_dir: &Path) -> Option<String> {
    let node = pen_node(data_dir);
    if node.left_mesh() || node.dir.join("down").exists() {
        return None;
    }
    if matches!(
        node.check_channel(),
        Err(goat2_mesh::pen::NodeError::OtherChannel { .. } | goat2_mesh::pen::NodeError::Read(..))
    ) {
        return None;
    }
    let allowed = goat2_host_mesh::phones::allowed_relays(node.channel);
    if !goat2_host_core::push::config::pen_config_allows_default_relay(&node.dir, &allowed) {
        return None;
    }
    allowed.into_iter().next()
}

/// Resolves this host's push relay configuration from `GOAT2_PUSH_RELAY_URL`, `push-relay.json`,
/// or (when `allow_default` is true) the channel's primary dedicated Pen relay.
pub fn push_relay_config(
    data_dir: &Path,
    allow_default: bool,
) -> Option<goat2_host_core::push::config::PushRelayConfig> {
    goat2_host_core::push::config::PushRelayConfig::load_with_default(data_dir, || {
        allow_default
            .then(|| default_push_relay_url(data_dir))
            .flatten()
    })
}

/// Re-validates push relay policy on every Doorbell delivery so runtime opt-outs, private-relay
/// switches, `relaysOff`, `pen/down`, `pen/left`, or channel mismatches never leak credentials to
/// a stale startup relay URL, while fresh-install sign-in works without restarting the host.
struct GuardedPenCredentials {
    data_dir: PathBuf,
    pen_home: PathBuf,
    allow_default: bool,
    expected_base_url: String,
    expected_account_override: Option<String>,
}

impl goat2_host_ports::push::doorbell::CredentialSource for GuardedPenCredentials {
    fn load(
        &self,
    ) -> Result<
        goat2_host_core::push::credentials::PushCredentials,
        goat2_host_core::push::credentials::CredError,
    > {
        let Some(current) = push_relay_config(&self.data_dir, self.allow_default) else {
            return Err(goat2_host_core::push::credentials::CredError::Read);
        };
        if current.base_url != self.expected_base_url
            || current.account_override != self.expected_account_override
        {
            return Err(goat2_host_core::push::credentials::CredError::Read);
        }
        goat2_host_core::push::credentials::load(
            &self.pen_home,
            self.expected_account_override.as_deref(),
        )
    }
}

/// Builds the Doorbell's push relay route for `server.rs`. Real hosts (`allow_default == true`)
/// arm the default relay with runtime policy re-validation; fake-engine test hosts stay isolated
/// unless explicitly configured via `push-relay.json` or `GOAT2_PUSH_RELAY_URL`.
pub fn push_relay_for_server(
    data_dir: &Path,
    allow_default: bool,
) -> Option<goat2_host_ports::push::doorbell::Relay> {
    let cfg = push_relay_config(data_dir, allow_default)?;
    let creds = GuardedPenCredentials {
        data_dir: data_dir.to_path_buf(),
        pen_home: pen_node(data_dir).dir,
        allow_default,
        expected_base_url: cfg.base_url.clone(),
        expected_account_override: cfg.account_override.clone(),
    };
    Some(goat2_host_ports::push::doorbell::Relay {
        cfg,
        creds: Arc::new(creds),
    })
}

/// Where this machine's phones send push requests: the resolved push relay (explicit override or
/// channel default) and the account of this node's entitlement. None until both exist.
pub fn push_target(data_dir: &Path) -> Option<goat2_contracts::PhonePushTarget> {
    let cfg = push_relay_config(data_dir, true)?;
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

/// Builds a [`crate::pen_supervisor::SupervisorConfig`] for `data_dir` when a channel-matching
/// `goat2-pen` binary is available on this machine and GOAT2_MANAGED_PEN does not turn it off.
pub fn supervisor_config(data_dir: &Path) -> Option<crate::pen_supervisor::SupervisorConfig> {
    if goat2_mesh::pen::managed_pen_off() {
        return None;
    }
    let channel = pen_channel(data_dir);
    let binary = crate::pen_links::pen_binary(channel)?;
    Some(crate::pen_supervisor::SupervisorConfig::for_data_dir(
        data_dir, binary,
    ))
}

/// Starts a host-managed `goat2-pen` supervisor for `data_dir` when the Pen node directory is
/// initialized for this host's channel (or not made yet, see [should_supervise]), has not left its
/// mesh or been marked down, and the binary is installed.
pub fn spawn_supervisor(data_dir: &Path) -> Option<crate::pen_supervisor::PenSupervisor> {
    if !should_supervise(&pen_node(data_dir)) {
        return None;
    }
    let config = supervisor_config(data_dir)?;
    Some(crate::pen_supervisor::PenSupervisor::start(config))
}

/// Finds the supervisor configuration for a data folder (None: no matching `goat2-pen` here).
type SupervisorConfigFor =
    Box<dyn Fn(&Path) -> Option<crate::pen_supervisor::SupervisorConfig> + Send + Sync>;

/// How [spawn_managed] finds and starts its `goat2-pen`: production uses [supervisor_config] and
/// [crate::pen_supervisor::PenSupervisor::start]; tests inject a fake child.
struct ManagedPen {
    config: SupervisorConfigFor,
    spawner: Option<Arc<dyn crate::pen_supervisor::ProcessSpawner>>,
}

impl ManagedPen {
    fn production() -> Self {
        Self {
            config: Box::new(supervisor_config),
            spawner: None,
        }
    }

    fn start(
        &self,
        config: crate::pen_supervisor::SupervisorConfig,
    ) -> crate::pen_supervisor::PenSupervisor {
        match &self.spawner {
            Some(spawner) => {
                crate::pen_supervisor::PenSupervisor::start_with_spawner(config, spawner.clone())
            }
            None => crate::pen_supervisor::PenSupervisor::start(config),
        }
    }
}

/// Spawns both the Pen service loop and a managed [`crate::pen_supervisor::PenSupervisor`]
/// lifecycle loop for `data_dir`.
///
/// The supervisor starts when `<data_dir>/pen` is initialized for this host's channel, or on a
/// fresh install where no node exists yet (after connections on this network were stored off, so
/// the first Pen never listens on the LAN), and never when the node left its mesh, was marked down
/// or belongs to another channel ([should_supervise]). It checks periodically so a node that leaves
/// or is marked down stops cleanly. Host shutdown signals the returned task
/// ([goat2_host_core::core::PenServiceTask]): it stops the supervisor (SIGTERM, its grace, reaped)
/// and the service, then ends; an abort still tears both down, without waiting for goat2-pen.
pub fn spawn_managed(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> goat2_host_core::core::PenServiceTask {
    let (stop, stopping) = watch::channel(false);
    let task = spawn_managed_until(
        host,
        data_dir,
        options,
        mesh,
        ManagedPen::production(),
        stopping,
    );
    goat2_host_core::core::PenServiceTask::new(task, stop)
}

#[cfg(test)]
fn spawn_managed_with(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
    pen: ManagedPen,
) -> tokio::task::JoinHandle<()> {
    // Never signalled: the task runs until it is aborted.
    spawn_managed_until(host, data_dir, options, mesh, pen, watch::channel(false).1)
}

fn spawn_managed_until(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
    pen: ManagedPen,
    mut stopping: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let lan = mesh.lan.clone();
        let diagnostics = mesh.diagnostics.clone();
        let node = pen_node(&data_dir);
        let mut pen_impl =
            goat2_host_mesh::pen_node::impl_start(node.channel, diagnostics.as_ref());
        if pen_impl.pen_off {
            return stop_requested(&mut stopping).await; // GOAT_PEN_IMPL=rust without goat2-pen-rust: no Pen at all
        }
        let wake = Arc::new(tokio::sync::Notify::new());
        // A Pen session that registers or ends makes the supervisor probe at once (Perf-R7 idle cadence).
        let pen_seen = Arc::new(tokio::sync::Notify::new());
        // Everything that drives Pen reads the implementation when it starts, so a fallback to Go starts it again.
        let start_service = || {
            AbortOnDrop(spawn_woken(
                host.clone(),
                data_dir.clone(),
                options.clone(),
                mesh.clone(),
                Some(wake.clone()),
                Some(pen_seen.clone()),
            ))
        };
        let mut _service = start_service();
        let managed_off = goat2_mesh::pen::managed_pen_off();
        if managed_off {
            tracing::info!("GOAT2_MANAGED_PEN is off: this host starts no goat2-pen");
        }
        // A fresh install (no Pen node yet) has nothing to migrate: its setting is stored off before any Pen starts
        // (docs/design/pen-lan-off.md, slice 2b review r2).
        let fresh = node.check_channel().is_err();
        if let Some(lan) = &lan {
            lan.settle_fresh_install(!fresh);
        }
        let mut supervisor: Option<crate::pen_supervisor::PenSupervisor> = None;
        let mut _ready = None;
        loop {
            if managed_off && let Some(plan) = &pen_impl.fallback {
                plan.follow_unmanaged(&node).await;
            }
            if !should_supervise(&node) {
                _ready = None;
                if let Some(sup) = supervisor.take() {
                    tracing::info!(
                        dir = %node.dir.display(),
                        channel = ?node.channel,
                        "stopping managed goat2-pen supervisor"
                    );
                    sup.stop().await;
                }
            } else if supervisor.is_none()
                && fresh_install_settled(lan.as_ref(), fresh)
                && let Some(mut config) = (pen.config)(&data_dir)
            {
                config.spawn_env = lan_spawn_env(lan.clone(), node.channel);
                config.node_report = diagnostics.clone().map(|d| {
                    crate::pen_supervisor::NodeReport(Arc::new(move |p| d.report_pen_node(p)))
                });
                config.impl_report = pen_impl.report.clone();
                config.fallback = pen_impl.fallback.clone();
                tracing::info!(
                    dir = %node.dir.display(),
                    channel = ?node.channel,
                    "starting managed goat2-pen supervisor"
                );
                let sup = pen.start(config);
                _ready = Some(AbortOnDrop(tokio::spawn(wake_when_healthy(
                    sup.subscribe(),
                    wake.clone(),
                ))));
                supervisor = Some(sup);
            }
            tokio::select! {
                () = tokio::time::sleep(RETRY) => {}
                () = pen_seen.notified() => {
                    if let Some(sup) = &supervisor {
                        sup.probe_now();
                    }
                }
                () = goat2_host_mesh::pen_node::moved_to_go(pen_impl.fallback.as_ref()) => {
                    // the default Rust cannot run here (Phase 4b): everything starts again on Go, and diagnostics say why
                    _ready = None;
                    if let Some(sup) = supervisor.take() {
                        sup.stop().await;
                    }
                    pen_impl = goat2_host_mesh::pen_node::impl_start(node.channel, diagnostics.as_ref());
                    _service = start_service();
                }
                () = stop_requested(&mut stopping) => {
                    if let Some(sup) = supervisor.take() {
                        tracing::info!(dir = %node.dir.display(), "stopping managed goat2-pen: host shutdown");
                        sup.stop().await;
                    }
                    return;
                }
            }
        }
    })
}

/// Resolves once `stopping` turns true; never when its sender is gone without that.
async fn stop_requested(stopping: &mut watch::Receiver<bool>) {
    if stopping.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// A host run that found no node starts its first Pen only once connections on this network are stored (off), trying
/// to store it again each time: a Pen started while the setting is undecided would listen, now or after a restart that
/// no longer looks fresh. True when that is settled or this is no fresh install.
fn fresh_install_settled(lan: Option<&crate::pen_lan::LanParts>, fresh: bool) -> bool {
    match lan {
        Some(lan) if fresh => {
            lan.settle_fresh_install(false);
            lan.settings.get().direct_mode_setting().is_some()
        }
        _ => true,
    }
}

/// GOAT2_PEN_DIRECT for a Pen the host starts: nothing while the switch is not live (lan None), so Pen gets it as the
/// host inherited it (slice 2a review r1 P1); when live, read at every spawn, so a restart follows the setting.
fn lan_spawn_env(
    lan: Option<crate::pen_lan::LanParts>,
    channel: goat2_mesh::pen::PenChannel,
) -> Option<crate::pen_supervisor::SpawnEnv> {
    let lan = lan?;
    Some(crate::pen_supervisor::SpawnEnv(Arc::new(move || {
        vec![lan.spawn_env(channel)]
    })))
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
    /// Blocks the secrets that a revoked machine passed on.
    pub secret_intake: Option<Arc<goat2_host_mesh::secret_intake::SecretIntake>>,
    /// Optional fleet wake callback (wired to host scheduler touch so `subscribe_fleet` wakes immediately).
    pub on_change: Option<crate::pen_links::ChangeHook>,
    /// Connections on this network (docs/design/pen-lan-off.md); None leaves Pen's listener alone.
    pub lan: Option<crate::pen_lan::LanParts>,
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
    pub devices: Option<Arc<crate::device::DeviceService>>,
    /// Where the Pen supervisor reports a node behind the bundled goat2-pen.
    pub diagnostics: Option<crate::diagnostics::HostDiagnostics>,
}

/// Runs the service until the returned task is aborted (host shutdown).
pub fn spawn(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> tokio::task::JoinHandle<()> {
    spawn_woken(host, data_dir, options, mesh, None, None)
}

/// [spawn], also trying again as soon as wake is notified (the managed Pen turned healthy), and
/// notifying `pen_seen` when a session registers and when it ends.
fn spawn_woken(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
    wake: Option<Arc<tokio::sync::Notify>>,
    pen_seen: Option<Arc<tokio::sync::Notify>>,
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
                        let run =
                            session(&host, &node, options.clone(), &mesh, pen_seen.as_ref()).await;
                        if let (Ok(_), Some(seen)) = (&run, &pen_seen) {
                            seen.notify_one();
                        }
                        match run {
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
            tokio::select! {
                () = tokio::time::sleep(RETRY) => {}
                () = async {
                    match &wake {
                        Some(wake) => wake.notified().await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    })
}

/// One run: from the first snapshot until the watch, the registration or the node's identity
/// changes; `pen_seen` is notified once it registered with Pen.
async fn session(
    host: &Arc<dyn WsHost>,
    node: &PenNode,
    options: WsOptions,
    mesh: &MeshParts,
    pen_seen: Option<&Arc<tokio::sync::Notify>>,
) -> Result<String, String> {
    let mut first_watch = watch_snapshots(node).await.map_err(|e| e.to_string())?;
    let first = first_watch
        .snapshots
        .recv()
        .await
        .ok_or("the snapshot watch closed")?;
    // The open watch; None while it is being opened again (reopen_at, then reopen_task), when the rest of the run
    // (deliveries, registrations, phones, Raft) keeps going.
    let mut snapshots: Option<SnapshotWatch> = Some(first_watch);
    let mut reopen_at: Option<tokio::time::Instant> = None;
    let mut reopen_task: AbortTaskOnDrop<Result<SnapshotWatch, ControlError>> =
        AbortTaskOnDrop(None);
    // Set when the watch ends, cleared by the next snapshot (SNAPSHOT_STALE_LIMIT).
    let mut stale_until: Option<tokio::time::Instant> = None;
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
    // Connections on this network (docs/design/pen-lan-off.md): Pen's report and advice, and its listener kept where the
    // switch wants it for this run.
    if let Some(lan) = &mesh.lan {
        lan.observe(&first);
    }
    // when this run ends its Pen's listener report and advice no longer hold (pen-lan-off.md)
    let _forget_pen = mesh.lan.clone().map(crate::pen_lan::ForgetPenOnDrop);
    let _lan = mesh
        .lan
        .clone()
        .map(|lan| AbortOnDrop(tokio::spawn(crate::pen_lan::reconcile(node.clone(), lan))));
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
    if let Some(seen) = pen_seen {
        seen.notify_one();
    }
    let (peers, peer_rx) = mpsc::channel(512);
    let server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(host.clone(), access.clone(), options.clone()),
    ));
    let _server = AbortOnDrop(server);
    // a paired phone's or temporary web session's streams: the dedicated phone router, never peer_router
    let active_phones = Arc::new(crate::pen_links::ActiveClientStreams::default());
    let (phone_streams, mut raw_phone_rx) = mpsc::channel::<(PeerIo, PhoneDeliveryClient)>(128);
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
    let (temp_web_sessions, temp_web_revoke_replay) =
        crate::ws::pen_delivery::temp_web_sessions_for_pen_service(push_data_dir.as_deref());
    let _temp_web_revoke_replayer = temp_web_revoke_replay.map(AbortOnDrop);
    let phone_services = PhoneServices {
        assets: host.assets(),
        uploads: host.uploads(),
        speech: mesh.speech.clone(),
        push_target: Some(Arc::new({
            let d = push_data_dir.clone();
            move || d.as_deref().and_then(push_target)
        })),
        artifacts: host
            .artifact_render()
            .map(|svc| goat2_host_assets::artifact_render::router(Some(svc))),
        account_data_dir: push_data_dir.clone(),
        account_router: None,
        temp_web_sessions: Some(temp_web_sessions.clone()),
        host_bound_port: push_data_dir
            .as_deref()
            .and_then(|dir| crate::ws::phone::live_host_bound_port(dir, &host.ui_token())),
        devices: mesh.devices.clone(),
    };
    let phone_server = tokio::spawn(serve_phones_and_temp_web(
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
        mem_sync::configure_pen_links_memory(links, node, &first.mesh, host.memory());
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
    // Reconcile when a TOFU binding arrives after the first snapshot (at most once a minute), and
    // hourly so seven-day holds still expire on a host that stays running (Perf-R7).
    let _card_holds = pen_links.as_ref().map(|links| {
        // Subscribe first, so a binding saved during the first reconcile still triggers a pass.
        let bindings = mesh.bindings.watch_changes();
        host.reconcile_remote_card_holds(links);
        let host = host.clone();
        let links = links.clone();
        let cadence = goat2_host_kit::scan_loop::ScanCadence {
            active: Duration::from_secs(60),
            idle: Duration::from_secs(60 * 60),
            idle_streak: 1,
        };
        AbortOnDrop(tokio::spawn(goat2_host_kit::scan_loop::run_on_changes(
            cadence,
            bindings,
            move || {
                host.reconcile_remote_card_holds(&links);
                mem_sync::notify_memory_mesh_ready(host.memory());
            },
        )))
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
    let secret_sources = SecretSources(mesh.secret_intake.clone());
    secret_sources.compare(&last_snapshot);
    sync_peer_access_and_paths(
        &access,
        &last_snapshot,
        &mesh.phones,
        active_cp.as_deref(),
        &mesh.bindings,
        pen_links.as_deref(),
    );
    access.set_fleet_hub_mesh(Some(&last_snapshot.mesh));
    mem_sync::notify_memory_mesh_ready(host.memory());
    let mut cp_membership_rx = active_cp.as_ref().map(|cp| cp.watch_membership());
    let mut phones_membership_rx = mesh.phones.watch_membership();

    let mut reopens = Reopens::default();
    loop {
        let raft_disconnected = raft_reg.is_none();
        let raft_connecting = raft_connect_task.is_some();
        let reopening = reopen_task.is_some();
        let (mut raft_listener, mut raft_events) = match raft_reg.as_mut() {
            Some(r) => (Some(&mut r.listener), Some(&mut r.events)),
            None => (None, None),
        };
        let mut drop_raft_reason: Option<String> = None;
        let mut reconnected_raft: Option<RaftServiceSession> = None;
        tokio::select! {
            delivery = listener.deliveries.recv() => {
                let Some(delivery) = delivery else { return Ok("the delivery listener closed".into()) };
                if refused_while_stale(stale_until.is_some(), &delivery.identity.from) {
                    tracing::debug!(target: "goat2_host::pen_service", "member stream refused: the member list is being refreshed");
                    continue;
                }
                dispatch_delivery(
                    delivery,
                    &access,
                    pen_links.as_deref(),
                    &mesh.phones,
                    &temp_web_sessions,
                    &pairings,
                    &phone_streams,
                    &peers,
                );
            }
            delivery = recv_delivery(&mut raft_listener) => {
                match delivery {
                    Some(delivery) => {
                        if refused_while_stale(stale_until.is_some(), &delivery.identity.from) {
                            tracing::debug!(target: "goat2_host::pen_service", "raft stream refused: the member list is being refreshed");
                        } else if let Some(cp) = &active_cp {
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
            snapshot = recv_snapshot(&mut snapshots) => {
                let Some(snapshot) = snapshot else {
                    // a watch that ended (a gen gap, lag, or the node closing it) is opened again in place: the run,
                    // its registration and its links stay (lane D G1b/G1c: ending the run dropped every link); a bad
                    // line or a refusal ends the run. Reopens keep a floor (lane E P2 on 1720d106688) and wait in
                    // their own branch below, so nothing else in the run waits for them.
                    access.set_fleet_hub_mesh(None);
                    let stale = match snapshots.take() {
                        Some(mut ended) => (&mut ended.stale).await.ok(),
                        None => None,
                    };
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
                    reopen_at = Some(tokio::time::Instant::now() + wait);
                    stale_until.get_or_insert(tokio::time::Instant::now() + SNAPSHOT_STALE_LIMIT);
                    continue;
                };
                stale_until = None;
                if snapshot.mesh != first.mesh || snapshot.self_id != first.self_id {
                    // another mesh or node identity: every stream of this run ends and the service starts over
                    return Ok("the node's mesh or identity changed".into());
                }
                let next_members = member_ids(&snapshot);
                access.set_members(next_members.clone());
                if let Some(lan) = &mesh.lan {
                    lan.observe(&snapshot);
                }
                mesh.phones.set_node(node_info(node, &snapshot));
                if let Some(links) = &pen_links {
                    links.sync(&snapshot.members);
                    // links pinned on a relay that lost its uplink dial again over a live path
                    let lost = lost_relays(&last_snapshot, &snapshot);
                    if !lost.is_empty() {
                        links.retire_links_on_lost_relays(&lost);
                    }
                }
                if let Some(cp) = &active_cp {
                    cp.sync_pen_snapshot(&snapshot.members, &mesh.bindings);
                }
                let newly_reachable =
                    mem_sync::snapshot_has_newly_reachable_member(&last_snapshot, &snapshot);
                last_snapshot = snapshot;
                secret_sources.compare(&last_snapshot);
                sync_peer_access_and_paths(
                    &access,
                    &last_snapshot,
                    &mesh.phones,
                    active_cp.as_deref(),
                    &mesh.bindings,
                    pen_links.as_deref(),
                );
                access.set_fleet_hub_mesh(Some(&last_snapshot.mesh));
                if newly_reachable {
                    mem_sync::notify_memory_mesh_ready(host.memory());
                }
            }
            () = sleep_until_opt(stale_until), if stale_until.is_some() => {
                return Ok(format!(
                    "no fresh snapshot within {} s: the member list is stale",
                    SNAPSHOT_STALE_LIMIT.as_secs()
                ));
            }
            () = sleep_until_opt(reopen_at), if reopen_at.is_some() && !reopening => {
                reopen_at = None;
                let node = node.clone();
                reopen_task.set(tokio::spawn(async move { watch_snapshots(&node).await }));
            }
            joined = join_opt(&mut reopen_task), if reopening => {
                let err = match joined {
                    Ok(Ok(watch)) => {
                        snapshots = Some(watch);
                        continue;
                    }
                    Ok(Err(err)) => err.to_string(),
                    Err(join_err) => format!("the watch open was aborted: {join_err}"),
                };
                // the node did not take the watch (its socket is gone for a moment, or its watcher places are full):
                // try again under the same floor and burst limit, never ending the run on one failed open
                let Some(wait) = reopens.next(std::time::Instant::now()) else {
                    return Ok(format!("the snapshot watch could not be opened again: {err}"));
                };
                tracing::debug!(%err, wait_ms = wait.as_millis() as u64, "pen snapshot watch did not open again; trying later");
                reopen_at = Some(tokio::time::Instant::now() + wait);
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

mod support;
pub use support::*;

#[cfg(test)]
mod tests;
