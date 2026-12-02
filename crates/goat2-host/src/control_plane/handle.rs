//! Host-level lifecycle handle for the replicated control plane (`goat2-control`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use goat2_control::disk::{ClusterInfo, ControlDir, DiskLogStore};
use goat2_control::node::{Clock, ProposeError, system_clock};
use goat2_control::state::LineageId;
use goat2_control::store::StateMachineStore;
use goat2_control::{
    Command, ControlNode, ControlTimings, NodeConfig, NodeId, RaftRequest, RaftResponse, Response,
};
use goat2_mesh::pen::SnapshotMember;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{oneshot, watch};

use crate::control_plane::status::{ControlPlaneHealth, ControlPlaneState, RaftMemberView};
use crate::control_plane::transport::{PeerDirectory, RaftDialer, SwappableRaftDialer};
use crate::pen_links::Bindings;

/// Environment variable selecting the host's control-plane startup mode.
pub const CONTROL_PLANE_ENV: &str = "GOAT2_CONTROL_PLANE";

/// Startup mode for the host's control plane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlPlaneMode {
    Disabled,
    Standalone,
    ClusterMember {
        node_id: NodeId,
        cluster_id: String,
        bootstrap_single_voter: bool,
    },
}

/// Configuration for starting a [`ControlPlaneHandle`].
#[derive(Clone)]
pub struct ControlPlaneConfig {
    pub data_dir: PathBuf,
    pub machine_id: String,
    pub mode: ControlPlaneMode,
    pub timings: ControlTimings,
    pub campaign: bool,
    pub clock: Option<Clock>,
}

impl fmt::Debug for ControlPlaneConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlPlaneConfig")
            .field("data_dir", &self.data_dir)
            .field("machine_id", &self.machine_id)
            .field("mode", &self.mode)
            .field("timings", &self.timings)
            .field("campaign", &self.campaign)
            .field("clock", &self.clock.as_ref().map(|_| "<custom>"))
            .finish()
    }
}

impl ControlPlaneConfig {
    /// Builds a config from [`CONTROL_PLANE_ENV`], falling back to resuming an existing
    /// `<data_dir>/control/cluster.json` as [`ControlPlaneMode::Standalone`] or staying
    /// [`ControlPlaneMode::Disabled`] when unset.
    pub fn from_env(data_dir: PathBuf, machine_id: String) -> Self {
        let cluster_exists = data_dir.join("control").join("cluster.json").exists();
        let mode = match std::env::var(CONTROL_PLANE_ENV) {
            Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "standalone" | "on" => ControlPlaneMode::Standalone,
                "0" | "false" | "off" => ControlPlaneMode::Disabled,
                _ if cluster_exists => ControlPlaneMode::Standalone,
                _ => ControlPlaneMode::Disabled,
            },
            Err(_) => {
                if cluster_exists {
                    ControlPlaneMode::Standalone
                } else {
                    ControlPlaneMode::Disabled
                }
            }
        };
        Self {
            data_dir,
            machine_id,
            mode,
            timings: ControlTimings::direct(),
            campaign: true,
            clock: None,
        }
    }

    pub fn disabled(data_dir: PathBuf, machine_id: String) -> Self {
        Self {
            data_dir,
            machine_id,
            mode: ControlPlaneMode::Disabled,
            timings: ControlTimings::direct(),
            campaign: true,
            clock: None,
        }
    }

    pub fn standalone(data_dir: PathBuf, machine_id: String) -> Self {
        Self {
            data_dir,
            machine_id,
            mode: ControlPlaneMode::Standalone,
            timings: ControlTimings::direct(),
            campaign: true,
            clock: None,
        }
    }

    pub fn cluster_member(
        data_dir: PathBuf,
        machine_id: String,
        node_id: NodeId,
        cluster_id: impl Into<String>,
        bootstrap_single_voter: bool,
    ) -> Self {
        Self {
            data_dir,
            machine_id,
            mode: ControlPlaneMode::ClusterMember {
                node_id,
                cluster_id: cluster_id.into(),
                bootstrap_single_voter,
            },
            timings: ControlTimings::direct(),
            campaign: true,
            clock: None,
        }
    }
}

/// Errors produced by [`ControlPlaneHandle`] operations.
#[derive(Debug, thiserror::Error)]
pub enum ControlPlaneError {
    #[error("control plane io error: {0}")]
    Io(#[from] io::Error),
    #[error("control plane superseded by lineage {0:?}")]
    Superseded(LineageId),
    #[error("control plane fatal error: {0}")]
    Fatal(String),
    #[error("control plane initialize error: {0}")]
    Initialize(String),
    #[error(transparent)]
    Propose(#[from] ProposeError),
    #[error("control plane inactive: {0}")]
    Inactive(&'static str),
    #[error("control plane timeout: {0}")]
    Timeout(String),
}

struct RuntimeState {
    state: ControlPlaneState,
    cluster: Option<ClusterInfo>,
    superseded_by: Option<LineageId>,
    error: Option<String>,
    node: Option<Arc<ControlNode>>,
    superseded_watcher: Option<tokio::task::AbortHandle>,
    membership_watcher: Option<tokio::task::AbortHandle>,
}

/// Host handle owning the local `goat2-control` Raft node, its swappable transport, peer
/// directory, and fail-closed lifecycle state.
pub struct ControlPlaneHandle {
    runtime: RwLock<RuntimeState>,
    dialer: SwappableRaftDialer,
    peers: Arc<PeerDirectory>,
    bindings: RwLock<Option<Arc<Bindings>>>,
    membership_by_machine: RwLock<HashMap<String, NodeId>>,
    shutdown_tx: watch::Sender<bool>,
}

impl ControlPlaneHandle {
    /// Returns a disabled handle performing zero disk IO.
    pub fn disabled() -> Arc<Self> {
        let (shutdown_tx, _) = watch::channel(false);
        Arc::new(Self {
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Disabled,
                cluster: None,
                superseded_by: None,
                error: None,
                node: None,
                superseded_watcher: None,
                membership_watcher: None,
            }),
            dialer: SwappableRaftDialer::new(),
            peers: PeerDirectory::new(),
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(HashMap::new()),
            shutdown_tx,
        })
    }

    /// Returns a fail-closed handle recording a startup error so the host can continue serving
    /// local work while `/health` exposes the control-plane failure.
    pub fn failed(reason: String) -> Arc<Self> {
        let (shutdown_tx, _) = watch::channel(true);
        Arc::new(Self {
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Failed,
                cluster: None,
                superseded_by: None,
                error: Some(reason),
                node: None,
                superseded_watcher: None,
                membership_watcher: None,
            }),
            dialer: SwappableRaftDialer::new(),
            peers: PeerDirectory::new(),
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(HashMap::new()),
            shutdown_tx,
        })
    }

    /// Starts the control plane according to `config` with no initial transport dialer attached.
    pub async fn start(config: ControlPlaneConfig) -> Result<Arc<Self>, ControlPlaneError> {
        Self::start_inner(config, None).await
    }

    /// Starts the control plane according to `config` with `dialer` attached immediately.
    pub async fn start_with_dialer(
        config: ControlPlaneConfig,
        dialer: Arc<dyn RaftDialer>,
    ) -> Result<Arc<Self>, ControlPlaneError> {
        Self::start_inner(config, Some(dialer)).await
    }

    async fn start_inner(
        config: ControlPlaneConfig,
        initial_dialer: Option<Arc<dyn RaftDialer>>,
    ) -> Result<Arc<Self>, ControlPlaneError> {
        if config.mode == ControlPlaneMode::Disabled {
            return Ok(Self::disabled());
        }

        let dir = ControlDir::open(&config.data_dir)?;
        let info = match dir.cluster()? {
            Some(existing) => {
                if let Some(newer) = existing.superseded_by.clone() {
                    tracing::warn!(
                        cluster_id = %existing.cluster_id,
                        node_id = existing.node_id,
                        ?newer,
                        "control plane record is superseded; staying fail-closed"
                    );
                    let (shutdown_tx, _) = watch::channel(true);
                    return Ok(Arc::new(Self {
                        runtime: RwLock::new(RuntimeState {
                            state: ControlPlaneState::Superseded,
                            cluster: Some(existing),
                            superseded_by: Some(newer),
                            error: None,
                            node: None,
                            superseded_watcher: None,
                            membership_watcher: None,
                        }),
                        dialer: SwappableRaftDialer::new(),
                        peers: PeerDirectory::new(),
                        bindings: RwLock::new(None),
                        membership_by_machine: RwLock::new(HashMap::new()),
                        shutdown_tx,
                    }));
                }
                if existing.machine != config.machine_id {
                    tracing::warn!(
                        persisted = %existing.machine,
                        configured = %config.machine_id,
                        node_id = existing.node_id,
                        "control plane cluster.json machine id differs from host config; keeping persisted identity"
                    );
                }
                if let ControlPlaneMode::ClusterMember {
                    node_id,
                    cluster_id,
                    ..
                } = &config.mode
                    && (*node_id != existing.node_id || *cluster_id != existing.cluster_id)
                {
                    tracing::warn!(
                        persisted_node_id = existing.node_id,
                        configured_node_id = *node_id,
                        persisted_cluster_id = %existing.cluster_id,
                        configured_cluster_id = %cluster_id,
                        "control plane cluster.json identity differs from ClusterMember config; keeping persisted identity"
                    );
                }
                existing
            }
            None => {
                let (node_id, cluster_id) = match &config.mode {
                    ControlPlaneMode::Disabled => unreachable!(),
                    ControlPlaneMode::Standalone => (1u64, uuid::Uuid::new_v4().to_string()),
                    ControlPlaneMode::ClusterMember {
                        node_id,
                        cluster_id,
                        ..
                    } => (*node_id, cluster_id.clone()),
                };
                let fresh = ClusterInfo {
                    v: 1,
                    cluster_id,
                    lineage: LineageId::first(),
                    node_id,
                    machine: config.machine_id.clone(),
                    superseded_by: None,
                };
                dir.save_cluster(&fresh)?;
                fresh
            }
        };

        let log = DiskLogStore::open(&dir)?;
        let state_machine = StateMachineStore::open(&dir)?;
        let dialer = match initial_dialer {
            Some(d) => SwappableRaftDialer::with_dialer(d),
            None => SwappableRaftDialer::new(),
        };
        let transport = Arc::new(goat2_control::wire::StreamTransport::new(dialer.clone()));
        let clock = config.clock.unwrap_or_else(system_clock);

        let node = ControlNode::start(
            NodeConfig {
                id: info.node_id,
                lineage: info.lineage.clone(),
                timings: config.timings,
                campaign: config.campaign,
                authorizer: None,
            },
            transport,
            log,
            state_machine,
            clock,
        )
        .await
        .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?;
        let node = Arc::new(node);

        let should_bootstrap = matches!(
            config.mode,
            ControlPlaneMode::Standalone
                | ControlPlaneMode::ClusterMember {
                    bootstrap_single_voter: true,
                    ..
                }
        );
        if should_bootstrap {
            let initialized = node
                .raft()
                .is_initialized()
                .await
                .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?;
            if !initialized {
                let basic_node = serde_json::from_value(serde_json::json!({
                    "addr": info.machine,
                }))
                .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                let voters = BTreeMap::from([(info.node_id, basic_node)]);
                node.initialize(voters)
                    .await
                    .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
            }
        }

        let (shutdown_tx, _) = watch::channel(false);
        let mut initial_members = HashMap::new();
        initial_members.insert(info.machine.clone(), info.node_id);
        let handle = Arc::new(Self {
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Active,
                cluster: Some(info),
                superseded_by: None,
                error: None,
                node: Some(node.clone()),
                superseded_watcher: None,
                membership_watcher: None,
            }),
            dialer,
            peers: PeerDirectory::new(),
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(initial_members),
            shutdown_tx,
        });
        handle.refresh_membership(&node).await;

        let weak = Arc::downgrade(&handle);
        let mut superseded_rx = node.superseded();
        let watcher = tokio::spawn(async move {
            if superseded_rx.wait_for(|s| s.is_some()).await.is_ok() {
                let Some(newer) = superseded_rx.borrow().clone() else {
                    return;
                };
                if let Some(handle) = weak.upgrade() {
                    handle.on_superseded(dir, newer).await;
                }
            }
        })
        .abort_handle();

        let weak_membership = Arc::downgrade(&handle);
        let node_for_membership = node.clone();
        let membership_watcher = tokio::spawn(async move {
            let mut seen_log_id = node_for_membership
                .raft()
                .wait(None)
                .metrics(|_| true, "initial membership")
                .await
                .ok()
                .map(|m| *m.membership_config.log_id());
            loop {
                let target = seen_log_id;
                let Ok(m) = node_for_membership
                    .raft()
                    .wait(None)
                    .metrics(
                        |m| Some(*m.membership_config.log_id()) != target,
                        "membership change",
                    )
                    .await
                else {
                    return;
                };
                seen_log_id = Some(*m.membership_config.log_id());
                let Some(handle) = weak_membership.upgrade() else {
                    return;
                };
                handle.update_membership_cache(
                    m.membership_config
                        .membership()
                        .nodes()
                        .map(|(id, basic)| (basic.addr.clone(), *id)),
                );
            }
        })
        .abort_handle();

        {
            let mut rt = handle.runtime.write().unwrap_or_else(|p| p.into_inner());
            if rt.state == ControlPlaneState::Active {
                rt.superseded_watcher = Some(watcher);
                rt.membership_watcher = Some(membership_watcher);
            } else {
                // Only abort the superseded watcher if shutdown won; if `on_superseded` inside
                // `watcher` itself moved `state` to `Superseded`, let it finish saving and
                // clearing the dialer/shutdown watch.
                if rt.state == ControlPlaneState::Stopped {
                    watcher.abort();
                }
                membership_watcher.abort();
            }
        }

        Ok(handle)
    }

    fn update_membership_cache(&self, entries: impl IntoIterator<Item = (String, NodeId)>) {
        let mut map = self
            .membership_by_machine
            .write()
            .unwrap_or_else(|p| p.into_inner());
        map.clear();
        for (machine, id) in entries {
            map.insert(machine, id);
        }
    }

    async fn refresh_membership(&self, node: &ControlNode) {
        if let Ok(m) = node
            .raft()
            .wait(None)
            .metrics(|_| true, "membership snapshot")
            .await
        {
            self.update_membership_cache(
                m.membership_config
                    .membership()
                    .nodes()
                    .map(|(id, basic)| (basic.addr.clone(), *id)),
            );
        }
    }

    async fn on_superseded(&self, dir: ControlDir, newer: LineageId) {
        let (cluster_to_save, membership_watcher) = {
            let mut rt = self.runtime.write().unwrap_or_else(|p| p.into_inner());
            if rt.state == ControlPlaneState::Stopped {
                return;
            }
            rt.state = ControlPlaneState::Superseded;
            rt.superseded_by = Some(newer.clone());
            rt.node = None;
            if let Some(cluster) = rt.cluster.as_mut() {
                cluster.superseded_by = Some(newer.clone());
            }
            (rt.cluster.clone(), rt.membership_watcher.take())
        };
        if let Some(watcher) = membership_watcher {
            watcher.abort();
        }
        if let Some(cluster) = cluster_to_save {
            let newer_log = newer.clone();
            let res = tokio::task::spawn_blocking(move || dir.save_cluster(&cluster)).await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    tracing::warn!(%e, ?newer_log, "failed to persist superseded_by in control/cluster.json");
                }
                Err(e) => {
                    tracing::warn!(%e, ?newer_log, "superseded_by persistence task failed");
                }
            }
        }
        self.dialer.clear();
        let _ = self.shutdown_tx.send(true);
    }

    pub fn is_active(&self) -> bool {
        self.state() == ControlPlaneState::Active
    }

    pub fn is_superseded(&self) -> bool {
        self.state() == ControlPlaneState::Superseded
    }

    pub fn state(&self) -> ControlPlaneState {
        self.runtime.read().unwrap_or_else(|p| p.into_inner()).state
    }

    pub fn node(&self) -> Option<Arc<ControlNode>> {
        let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
        if rt.state == ControlPlaneState::Active {
            rt.node.clone()
        } else {
            None
        }
    }

    pub fn peers(&self) -> Arc<PeerDirectory> {
        self.peers.clone()
    }

    pub fn attach_transport(&self, dialer: Arc<dyn RaftDialer>, bindings: Option<Arc<Bindings>>) {
        self.dialer.set(dialer);
        self.set_bindings(bindings);
    }

    pub fn set_bindings(&self, bindings: Option<Arc<Bindings>>) {
        *self.bindings.write().unwrap_or_else(|p| p.into_inner()) = bindings;
    }

    pub fn detach_transport(&self) {
        self.dialer.clear();
        *self.bindings.write().unwrap_or_else(|p| p.into_inner()) = None;
        self.peers.clear_snapshot_members();
    }

    pub fn sync_pen_snapshot(&self, members: &[SnapshotMember], bindings: &Bindings) {
        self.peers.sync_snapshot_members(members, bindings);
    }

    pub fn clear_pen_snapshot(&self) {
        self.peers.clear_snapshot_members();
    }

    fn active_node(&self) -> Result<Arc<ControlNode>, ControlPlaneError> {
        let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
        match rt.state {
            ControlPlaneState::Active => rt
                .node
                .clone()
                .ok_or(ControlPlaneError::Inactive("control node unavailable")),
            ControlPlaneState::Superseded => Err(ControlPlaneError::Superseded(
                rt.superseded_by.clone().unwrap_or_else(LineageId::first),
            )),
            ControlPlaneState::Disabled => Err(ControlPlaneError::Inactive("disabled")),
            ControlPlaneState::Failed => Err(ControlPlaneError::Inactive("failed")),
            ControlPlaneState::Stopped => Err(ControlPlaneError::Inactive("stopped")),
        }
    }

    pub async fn propose(&self, cmd: Command) -> Result<(u64, Response), ControlPlaneError> {
        let node = self.active_node()?;
        node.propose(cmd).await.map_err(map_propose_error)
    }

    pub async fn add_learner(&self, id: NodeId, machine: &str) -> Result<(), ControlPlaneError> {
        let node = self.active_node()?;
        node.add_learner(id, machine)
            .await
            .map_err(map_propose_error)?;
        self.membership_by_machine
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(machine.to_owned(), id);
        Ok(())
    }

    pub async fn set_voters(&self, voters: BTreeSet<NodeId>) -> Result<(), ControlPlaneError> {
        let node = self.active_node()?;
        node.set_voters(voters).await.map_err(map_propose_error)
    }

    pub async fn wait_for_leader(&self, timeout: Duration) -> Result<NodeId, ControlPlaneError> {
        let node = self.active_node()?;
        let metrics = node
            .raft()
            .wait(Some(timeout))
            .metrics(|m| m.current_leader.is_some(), "leader")
            .await
            .map_err(|e| ControlPlaneError::Timeout(e.to_string()))?;
        metrics
            .current_leader
            .ok_or_else(|| ControlPlaneError::Timeout("no raft leader elected".into()))
    }

    pub async fn status(&self) -> Option<goat2_control::status::ControlStatus> {
        let node = self.node()?;
        node.status().await
    }

    pub async fn health_snapshot(&self) -> ControlPlaneHealth {
        let (state, cluster, superseded_by, error, node) = {
            let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
            (
                rt.state,
                rt.cluster.clone(),
                rt.superseded_by.clone(),
                rt.error.clone(),
                rt.node.clone(),
            )
        };

        match state {
            ControlPlaneState::Disabled => ControlPlaneHealth::disabled(),
            ControlPlaneState::Stopped => ControlPlaneHealth::stopped(),
            ControlPlaneState::Failed => ControlPlaneHealth::failed(
                error.unwrap_or_else(|| "control plane startup failed".to_owned()),
            ),
            ControlPlaneState::Superseded => {
                let newer = superseded_by.unwrap_or_else(LineageId::first);
                match cluster {
                    Some(c) => ControlPlaneHealth::superseded(
                        c.cluster_id,
                        c.node_id,
                        c.machine,
                        c.lineage,
                        newer,
                    ),
                    None => ControlPlaneHealth::stopped(),
                }
            }
            ControlPlaneState::Active => {
                let Some(node) = node else {
                    return ControlPlaneHealth::stopped();
                };
                let Ok(metrics) = node
                    .raft()
                    .wait(None)
                    .metrics(|_| true, "health snapshot")
                    .await
                else {
                    return ControlPlaneHealth::stopped();
                };
                let control_status = node.status().await;
                let membership = metrics.membership_config.membership();
                self.update_membership_cache(
                    membership
                        .nodes()
                        .map(|(id, basic)| (basic.addr.clone(), *id)),
                );
                let voter_set: BTreeSet<NodeId> = membership.voter_ids().collect();
                let leader_node_id = metrics.current_leader;
                let leader_machine =
                    leader_node_id.and_then(|id| membership.get_node(&id).map(|n| n.addr.clone()));
                let is_leader = metrics.state.is_leader();

                let mut members: Vec<RaftMemberView> = membership
                    .nodes()
                    .map(|(id, basic)| RaftMemberView {
                        node_id: *id,
                        machine: basic.addr.clone(),
                        voter: voter_set.contains(id),
                        leading: leader_node_id == Some(*id),
                    })
                    .collect();
                members.sort_by_key(|m| (!m.voter, m.node_id));

                let voters = members.iter().filter(|m| m.voter).count();
                let learners = members.iter().filter(|m| !m.voter).count();
                let last_applied_index = metrics.last_applied.map(|id| id.index());

                ControlPlaneHealth {
                    state: ControlPlaneState::Active,
                    cluster_id: cluster.as_ref().map(|c| c.cluster_id.clone()),
                    node_id: Some(node.id()),
                    machine_id: cluster.as_ref().map(|c| c.machine.clone()),
                    lineage: Some(node.lineage().clone()),
                    superseded_by: None,
                    term: Some(metrics.current_term),
                    leader_node_id,
                    leader_machine,
                    is_leader,
                    voters,
                    learners,
                    members,
                    last_applied_index,
                    error: None,
                    control_status,
                }
            }
        }
    }

    pub fn resolve_caller_node_id(&self, pen_node_id: &str) -> Option<NodeId> {
        let (self_node_id, self_machine_id) = {
            let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
            if rt.state != ControlPlaneState::Active {
                return None;
            }
            (
                rt.node.as_ref().map(|n| n.id())?,
                rt.cluster.as_ref().map(|c| c.machine.clone()),
            )
        };
        let bindings = self
            .bindings
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let resolved =
            self.peers
                .resolve_sender_node_id(pen_node_id, bindings.as_deref(), |machine_id| {
                    // Never allow a peer whose TOFU binding claims this host's own device id to
                    // resolve to this host's Raft node id (review P2-1).
                    if self_machine_id.as_deref() == Some(machine_id) {
                        return None;
                    }
                    self.membership_by_machine
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(machine_id)
                        .copied()
                })?;
        if resolved == self_node_id {
            return None;
        }
        Some(resolved)
    }

    /// Serves one verified incoming `goat2-raft` stream until EOF, sender spoofing, peer
    /// revocation, or control-plane shutdown.
    pub async fn serve_verified_stream<S, R>(
        &self,
        caller_pen_node_id: String,
        stream: S,
        revoked: R,
    ) where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        R: Future<Output = ()> + Send,
    {
        let Some(node) = self.node() else {
            tracing::warn!(
                caller_pen_node_id = %caller_pen_node_id,
                state = ?self.state(),
                "refusing incoming raft stream: control plane not active"
            );
            drop(stream);
            return;
        };

        let expected_node_id = match self.resolve_caller_node_id(&caller_pen_node_id) {
            Some(id) => id,
            None => {
                self.refresh_membership(&node).await;
                match self.resolve_caller_node_id(&caller_pen_node_id) {
                    Some(id) => id,
                    None => {
                        tracing::warn!(
                            caller_pen_node_id = %caller_pen_node_id,
                            "refusing incoming raft stream: caller Pen node id did not resolve to a remote Raft node id"
                        );
                        drop(stream);
                        return;
                    }
                }
            }
        };
        if expected_node_id == node.id() {
            tracing::warn!(
                caller_pen_node_id = %caller_pen_node_id,
                self_node_id = node.id(),
                "refusing incoming raft stream: resolved sender matches local Raft node id"
            );
            drop(stream);
            return;
        }

        let mut shutdown_rx = self.shutdown_tx.subscribe();
        if *shutdown_rx.borrow() {
            drop(stream);
            return;
        }

        let (mismatch_tx, mismatch_rx) = oneshot::channel::<()>();
        let mismatch_tx = Arc::new(Mutex::new(Some(mismatch_tx)));
        let (ended_tx, ended_rx) = watch::channel(false);

        let caller_for_log = caller_pen_node_id;
        let node_for_handler = node.clone();
        let handler = move |req: RaftRequest| {
            let node = node_for_handler.clone();
            let mismatch_tx = mismatch_tx.clone();
            let caller = caller_for_log.clone();
            let mut ended_rx = ended_rx.clone();
            async move {
                let claimed = req.sender();
                if claimed != expected_node_id {
                    tracing::warn!(
                        caller_pen_node_id = %caller,
                        expected_node_id,
                        claimed_node_id = claimed,
                        "dropping raft stream: claimed sender node id does not match verified Pen caller"
                    );
                    if let Some(tx) = mismatch_tx.lock().unwrap_or_else(|p| p.into_inner()).take() {
                        let _ = tx.send(());
                    }
                    // Block until `select!` cancels `serve_line` and drops the stream so no
                    // response frame can ever be written, then exit cleanly without leaking a task.
                    let _ = ended_rx.wait_for(|v| *v).await;
                    RaftResponse::OtherLineage {
                        current: node.lineage().clone(),
                    }
                } else {
                    node.handle(req).await
                }
            }
        };

        let wait_shutdown = async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
        };

        tokio::pin!(revoked);
        {
            let serve = goat2_control::wire::serve_line(stream, handler);
            tokio::select! {
                biased;
                _ = wait_shutdown => {}
                _ = &mut revoked => {}
                _ = mismatch_rx => {}
                () = serve => {}
            }
        }
        let _ = ended_tx.send(true);
    }

    /// Gracefully and idempotently stops the control-plane node and closes all active streams.
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.dialer.clear();
        self.peers.clear_snapshot_members();
        let (node, watcher, membership_watcher) = {
            let mut rt = self.runtime.write().unwrap_or_else(|p| p.into_inner());
            rt.state = ControlPlaneState::Stopped;
            (
                rt.node.take(),
                rt.superseded_watcher.take(),
                rt.membership_watcher.take(),
            )
        };
        if let Some(watcher) = watcher {
            watcher.abort();
        }
        if let Some(watcher) = membership_watcher {
            watcher.abort();
        }
        if let Some(node) = node {
            node.shutdown().await;
        }
    }
}

fn map_propose_error(err: ProposeError) -> ControlPlaneError {
    match err {
        ProposeError::Superseded(newer) => ControlPlaneError::Superseded(newer),
        other => ControlPlaneError::Propose(other),
    }
}
