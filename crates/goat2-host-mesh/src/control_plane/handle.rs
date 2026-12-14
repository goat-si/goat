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
    VoterPath,
};
use goat2_mesh::pen::SnapshotMember;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{oneshot, watch};

use crate::control_plane::status::{
    ControlPlaneHealth, ControlPlaneState, ControlTimingsPreset, RaftMemberView, RaftServiceHealth,
};
use crate::control_plane::transport::{
    PeerDirectory, PeerEndpoint, RaftDialer, SwappableRaftDialer,
};
use crate::pen_links::Bindings;

mod auto;
mod config;
mod start;

pub use config::{
    CONTROL_PLANE_BOOTSTRAP_ENV, CONTROL_PLANE_CAMPAIGN_ENV, CONTROL_PLANE_CLUSTER_ID_ENV,
    CONTROL_PLANE_ENV, CONTROL_PLANE_NODE_ID_ENV, CONTROL_PLANE_PEERS_ENV,
    CONTROL_PLANE_TRANSPORT_ENV, ClusterPeerConfig, ControlPlaneConfig, ControlPlaneMode,
    ControlTransportMode, resolve_control_timings, timings_preset,
};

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
    bootstrap_leader: Option<ClusterPeerConfig>,
    superseded_by: Option<LineageId>,
    error: Option<String>,
    node: Option<Arc<ControlNode>>,
    superseded_watcher: Option<tokio::task::AbortHandle>,
    membership_watcher: Option<tokio::task::AbortHandle>,
    peer_sync_watcher: Option<tokio::task::AbortHandle>,
}

impl RuntimeState {
    fn abort_watchers(&mut self) {
        for watcher in [
            self.membership_watcher.take(),
            self.superseded_watcher.take(),
            self.peer_sync_watcher.take(),
        ]
        .into_iter()
        .flatten()
        {
            watcher.abort();
        }
    }
}

/// Host handle owning the local `goat2-control` Raft node, its swappable transport, peer
/// directory, and fail-closed lifecycle state.
pub struct ControlPlaneHandle {
    runtime: RwLock<RuntimeState>,
    lifecycle: tokio::sync::RwLock<()>,
    auto_config: Option<ControlPlaneConfig>,
    dialer: SwappableRaftDialer,
    peers: Arc<PeerDirectory>,
    bindings: RwLock<Option<Arc<Bindings>>>,
    membership_by_machine: RwLock<HashMap<String, NodeId>>,
    voter_ids: RwLock<BTreeSet<NodeId>>,
    membership_version: watch::Sender<u64>,
    configured_timings: ControlTimings,
    transport_mode: ControlTransportMode,
    observed_voter_paths: RwLock<BTreeMap<NodeId, VoterPath>>,
    raft_service_health: RwLock<Option<RaftServiceHealth>>,
    /// The Home the fleet snapshot last read, kept for when the state machine is busy applying.
    pub(super) fleet_home: Mutex<Option<goat2_control::MachineId>>,
    shutdown_tx: watch::Sender<bool>,
}

impl ControlPlaneHandle {
    /// Returns a disabled handle performing zero disk IO.
    pub fn disabled() -> Arc<Self> {
        let (shutdown_tx, _) = watch::channel(false);
        let (membership_version, _) = watch::channel(0);
        Arc::new(Self {
            lifecycle: Default::default(),
            auto_config: None,
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Disabled,
                cluster: None,
                bootstrap_leader: None,
                superseded_by: None,
                error: None,
                node: None,
                superseded_watcher: None,
                membership_watcher: None,
                peer_sync_watcher: None,
            }),
            dialer: SwappableRaftDialer::new(),
            peers: PeerDirectory::new(),
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(HashMap::new()),
            voter_ids: RwLock::new(BTreeSet::new()),
            membership_version,
            configured_timings: ControlTimings::direct(),
            transport_mode: ControlTransportMode::Auto,
            observed_voter_paths: RwLock::new(BTreeMap::new()),
            raft_service_health: RwLock::new(None),
            fleet_home: Mutex::new(None),
            shutdown_tx,
        })
    }

    /// Returns a fail-closed handle recording a startup error so the host can continue serving
    /// local work while `/health` exposes the control-plane failure.
    pub fn failed(reason: String) -> Arc<Self> {
        let (shutdown_tx, _) = watch::channel(true);
        let (membership_version, _) = watch::channel(0);
        Arc::new(Self {
            lifecycle: Default::default(),
            auto_config: None,
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Failed,
                cluster: None,
                bootstrap_leader: None,
                superseded_by: None,
                error: Some(reason),
                node: None,
                superseded_watcher: None,
                membership_watcher: None,
                peer_sync_watcher: None,
            }),
            dialer: SwappableRaftDialer::new(),
            peers: PeerDirectory::new(),
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(HashMap::new()),
            voter_ids: RwLock::new(BTreeSet::new()),
            membership_version,
            configured_timings: ControlTimings::direct(),
            transport_mode: ControlTransportMode::Auto,
            observed_voter_paths: RwLock::new(BTreeMap::new()),
            raft_service_health: RwLock::new(None),
            fleet_home: Mutex::new(None),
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

    fn update_membership_cache(
        &self,
        entries: impl IntoIterator<Item = (String, NodeId)>,
        voters: impl IntoIterator<Item = NodeId>,
    ) {
        let next_map: HashMap<String, NodeId> = entries.into_iter().collect();
        let next_voters: BTreeSet<NodeId> = voters.into_iter().collect();
        let map_changed = {
            let mut map = self
                .membership_by_machine
                .write()
                .unwrap_or_else(|p| p.into_inner());
            let changed = *map != next_map;
            if changed {
                *map = next_map;
            }
            changed
        };
        let voters_changed = {
            let mut set = self.voter_ids.write().unwrap_or_else(|p| p.into_inner());
            let changed = *set != next_voters;
            if changed {
                *set = next_voters;
            }
            changed
        };
        if map_changed || voters_changed {
            if self.auto_config.is_some() {
                self.dialer.invalidate();
                if self
                    .bindings
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .is_some()
                    && !self.voter_node_ids().is_empty()
                {
                    // Once the first membership arrives, only live Pen bindings
                    // may resolve production traffic, including the old leader.
                    self.peers.clear_endpoints();
                }
            }
            self.membership_version.send_modify(|v| {
                *v = v.saturating_add(1);
            });
        }
    }

    fn guard_node(
        &self,
        node: &ControlNode,
    ) -> Option<std::sync::RwLockReadGuard<'_, RuntimeState>> {
        let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
        if rt
            .node
            .as_deref()
            .is_some_and(|active| std::ptr::eq(active, node))
        {
            Some(rt)
        } else {
            None
        }
    }

    async fn refresh_membership(&self, node: &ControlNode) {
        if let Ok(m) = node
            .raft()
            .wait(None)
            .metrics(|_| true, "membership snapshot")
            .await
        {
            let membership = m.membership_config.membership();
            if membership.nodes().next().is_some()
                && let Some(_current) = self.guard_node(node)
            {
                self.update_membership_cache(
                    membership
                        .nodes()
                        .map(|(id, basic)| (basic.addr.clone(), *id)),
                    membership.voter_ids(),
                );
            }
        }
    }

    async fn on_superseded(&self, dir: ControlDir, newer: LineageId) {
        let (cluster_to_save, membership_watcher, peer_sync_watcher) = {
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
            (
                rt.cluster.clone(),
                rt.membership_watcher.take(),
                rt.peer_sync_watcher.take(),
            )
        };
        if let Some(watcher) = membership_watcher {
            watcher.abort();
        }
        if let Some(watcher) = peer_sync_watcher {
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
        self.shutdown_tx.send_replace(true);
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

    /// Install the live Pen role, device and watch policy before Pen starts.
    pub fn set_auto_peer_policy(
        &self,
        check: impl Fn(&str) -> Option<watch::Receiver<BTreeSet<String>>> + Send + Sync + 'static,
    ) {
        self.dialer.policy.get_or_init(|| Box::new(check));
        self.dialer.invalidate();
    }

    pub fn attach_transport(&self, dialer: Arc<dyn RaftDialer>, bindings: Option<Arc<Bindings>>) {
        self.dialer.set(dialer);
        self.set_bindings(bindings);
    }

    pub fn set_bindings(&self, bindings: Option<Arc<Bindings>>) {
        self.dialer
            .set_binding_watch(bindings.as_ref().map(|b| b.watch_changes()));
        if self.is_auto() && bindings.is_some() && !self.voter_node_ids().is_empty() {
            self.peers.clear_endpoints();
        }
        *self.bindings.write().unwrap_or_else(|p| p.into_inner()) = bindings;
    }

    pub fn detach_transport(&self) {
        self.dialer.clear();
        *self.bindings.write().unwrap_or_else(|p| p.into_inner()) = None;
        self.peers.clear_snapshot_members();
    }

    pub fn sync_pen_snapshot(&self, members: &[SnapshotMember], bindings: &Bindings) {
        if self.peers.sync_snapshot_members(members, bindings) {
            self.dialer.invalidate();
        }
    }

    pub fn clear_pen_snapshot(&self) {
        self.dialer.invalidate();
        self.peers.clear_snapshot_members();
    }

    pub(super) fn active_node(&self) -> Result<Arc<ControlNode>, ControlPlaneError> {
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
        let _admission = self
            .lifecycle
            .try_read()
            .map_err(|_| ControlPlaneError::Inactive("control record changing"))?;
        let node = self.active_node()?;
        node.propose(cmd).await.map_err(map_propose_error)
    }

    pub async fn add_learner(&self, id: NodeId, machine: &str) -> Result<(), ControlPlaneError> {
        let _admission = self
            .lifecycle
            .try_read()
            .map_err(|_| ControlPlaneError::Inactive("control record changing"))?;
        let node = self.active_node()?;
        if node.lineage().is_auto() {
            if id == node.id()
                || id == 0
                || !auto::valid_machine(machine)
                || !node
                    .read(|s| {
                        s.hub
                            .as_ref()
                            .is_none_or(|h| h.reservations.get(machine) == Some(&id))
                    })
                    .await
            {
                return Err(ControlPlaneError::Inactive("invalid learner reservation"));
            }
            let members = self
                .membership_by_machine
                .read()
                .unwrap_or_else(|p| p.into_inner());
            if members
                .iter()
                .any(|(name, assigned)| (name == machine) != (*assigned == id))
            {
                return Err(ControlPlaneError::Inactive("ambiguous learner identity"));
            }
        }
        let mut stop = self.shutdown_tx.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopped| *stopped) => return Err(ControlPlaneError::Inactive("stopped")),
            result = node.add_learner(id, machine) => result.map_err(map_propose_error)?,
        }
        let changed = {
            let mut map = self
                .membership_by_machine
                .write()
                .unwrap_or_else(|p| p.into_inner());
            map.insert(machine.to_owned(), id) != Some(id)
        };
        if changed {
            self.membership_version
                .send_modify(|v| *v = v.saturating_add(1));
        }
        Ok(())
    }

    pub async fn set_voters(&self, voters: BTreeSet<NodeId>) -> Result<(), ControlPlaneError> {
        let _admission = self
            .lifecycle
            .try_read()
            .map_err(|_| ControlPlaneError::Inactive("control record changing"))?;
        let node = self.active_node()?;
        node.set_voters(voters.clone())
            .await
            .map_err(map_propose_error)?;
        let changed = {
            let mut set = self.voter_ids.write().unwrap_or_else(|p| p.into_inner());
            let diff = *set != voters;
            if diff {
                *set = voters;
            }
            diff
        };
        if changed {
            self.membership_version
                .send_modify(|v| *v = v.saturating_add(1));
        }
        Ok(())
    }

    /// Synchronizes a configured cluster peer set on an active leader: registers peer endpoints,
    /// records voter transport paths, adds missing learners, and promotes an odd voter set.
    pub async fn sync_configured_peers(
        &self,
        peers: &[ClusterPeerConfig],
    ) -> Result<(), ControlPlaneError> {
        if self.is_auto() {
            return Err(ControlPlaneError::Inactive(
                "automatic membership requires reservations",
            ));
        }
        let node = self.active_node()?;
        let self_id = node.id();
        for peer in peers {
            if peer.node_id != self_id {
                self.peers.upsert_peer(PeerEndpoint {
                    node_id: peer.node_id,
                    machine_id: peer.machine_id.clone(),
                    pen_node_id: peer.pen_node_id.clone(),
                    noise_pub: peer.noise_pub.clone(),
                });
            }
            if peer.voter {
                self.set_voter_path(peer.node_id, peer.path);
            }
        }

        let metrics = node
            .raft()
            .wait(None)
            .metrics(|_| true, "sync configured peers")
            .await
            .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?;
        let membership = metrics.membership_config.membership();
        let existing_nodes: BTreeSet<NodeId> = membership.nodes().map(|(id, _)| *id).collect();
        let current_voters: BTreeSet<NodeId> = membership.voter_ids().collect();

        for peer in peers {
            if peer.node_id != self_id && !existing_nodes.contains(&peer.node_id) {
                self.add_learner(peer.node_id, &peer.machine_id).await?;
            }
        }

        let mut target_voters = BTreeSet::new();
        target_voters.insert(self_id);
        for peer in peers {
            if peer.voter {
                target_voters.insert(peer.node_id);
            }
        }
        if !target_voters.len().is_multiple_of(2) && target_voters != current_voters {
            self.set_voters(target_voters).await?;
        }
        self.refresh_membership(&node).await;
        Ok(())
    }

    /// Subscribes to live Raft membership changes (voter/learner additions, promotions, removals).
    pub fn watch_membership(&self) -> watch::Receiver<u64> {
        self.membership_version.subscribe()
    }

    /// Returns the current set of Raft voting node ids.
    pub fn voter_node_ids(&self) -> BTreeSet<NodeId> {
        self.voter_ids
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Resolves all remote Raft voter node ids to their Pen 2 node ids (using `PeerDirectory` and
    /// `bindings`) for membership inspection and voter-path telemetry.
    pub fn voter_pen_node_ids(&self, bindings: Option<&Bindings>) -> BTreeSet<String> {
        let self_node_id = self.node().map(|n| n.id());
        let voters = self.voter_node_ids();
        let machines_by_node: HashMap<NodeId, String> = self
            .membership_by_machine
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|(machine, id)| (*id, machine.clone()))
            .collect();
        let mut out = BTreeSet::new();
        for node_id in voters {
            if self_node_id == Some(node_id) {
                continue;
            }
            if let Some(pen_id) = self.peers.pen_node_id_for(node_id) {
                out.insert(pen_id);
                continue;
            }
            let machine = machines_by_node
                .get(&node_id)
                .cloned()
                .or_else(|| self.peers.machine_id_for(node_id));
            if let Some(machine_id) = machine
                && let Some(pen_id) = bindings.and_then(|b| b.node_of(&machine_id))
            {
                out.insert(pen_id);
            }
        }
        out
    }

    /// Records the observed transport path (`Direct` vs `Relay`) for a Raft node.
    pub fn set_voter_path(&self, node_id: NodeId, path: VoterPath) {
        self.observed_voter_paths
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(node_id, path);
    }

    /// Updates observed voter transport paths from Pen 2 peer path measurements (`pen_node_id -> VoterPath`).
    pub fn observe_peer_paths(&self, paths: impl IntoIterator<Item = (String, VoterPath)>) {
        let mut updates = Vec::new();
        for (pen_node_id, path) in paths {
            if let Some(node_id) = self.resolve_caller_node_id(&pen_node_id) {
                updates.push((node_id, path));
            }
        }
        if updates.is_empty() {
            return;
        }
        let mut map = self
            .observed_voter_paths
            .write()
            .unwrap_or_else(|p| p.into_inner());
        for (node_id, path) in updates {
            map.insert(node_id, path);
        }
    }

    /// Returns the [`ControlTimings`] that the running node was started with.
    pub fn configured_timings(&self) -> ControlTimings {
        self.configured_timings
    }

    /// Computes recommended [`ControlTimings`] from [`ControlTransportMode`] and live observed
    /// voter paths using [`ControlTimings::for_voter_paths`].
    pub fn recommended_timings(&self) -> ControlTimings {
        let voter_ids = self.voter_node_ids();
        let observed = self
            .observed_voter_paths
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let paths: Vec<VoterPath> = if voter_ids.is_empty() {
            observed.values().copied().collect()
        } else {
            voter_ids
                .iter()
                .filter_map(|id| observed.get(id).copied())
                .collect()
        };
        resolve_control_timings(self.transport_mode, paths)
    }

    /// Returns true if observed voter paths recommend a different timing preset than the running
    /// node's configured timings (a node restart applies the new timings).
    pub fn restart_required_for_timings(&self) -> bool {
        self.recommended_timings() != self.configured_timings
    }

    /// Records the current Pen `goat2-raft` service registration/reconnect health.
    pub fn set_raft_service_health(&self, health: Option<RaftServiceHealth>) {
        *self
            .raft_service_health
            .write()
            .unwrap_or_else(|p| p.into_inner()) = health;
    }

    /// Reads the current Pen `goat2-raft` service registration/reconnect health.
    pub fn raft_service_health(&self) -> Option<RaftServiceHealth> {
        self.raft_service_health
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Reads the applied Fleet Home machine ID (`home_node_id`) when the control plane is active.
    pub fn fleet_home_device_id(&self) -> Option<String> {
        let (state, node) = {
            let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
            (rt.state, rt.node.clone())
        };
        if state != ControlPlaneState::Active {
            return None;
        }
        let node = node?;
        let _current = self.guard_node(&node)?;
        let mut cached = self.fleet_home.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(read) = node.try_read(|s| s.home.clone()) {
            *cached = read;
        }
        cached
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }

    /// The fleet snapshot's `controlPlane` and `home` (P4-15), read without waiting: the node's
    /// own Raft metrics and its applied Home (the last one read while an apply holds the state).
    pub fn fleet_metadata(
        &self,
    ) -> (
        Option<goat2_contracts::FleetControlPlane>,
        Option<goat2_contracts::FleetHome>,
    ) {
        let (state, error, node) = {
            let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
            (rt.state, rt.error.clone(), rt.node.clone())
        };
        let node = node.filter(|_| state == ControlPlaneState::Active);
        let home = node.as_ref().map(|n| {
            let _current = self.guard_node(n)?;
            let mut cached = self.fleet_home.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(read) = n.try_read(|s| s.home.clone()) {
                *cached = read;
            }
            cached.clone()
        });
        crate::control_plane::status::fleet_control(
            &crate::control_plane::status::FleetControlInput {
                state,
                error,
                metrics: node.as_ref().map(|n| n.metrics_view()),
                home: home.flatten(),
                superseded: node
                    .as_ref()
                    .is_some_and(|n| n.superseded().borrow().is_some()),
                raft_service: self.raft_service_health(),
            },
        )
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
                let voter_set: BTreeSet<NodeId> = membership.voter_ids().collect();
                if membership.nodes().next().is_some()
                    && let Some(_current) = self.guard_node(&node)
                {
                    self.update_membership_cache(
                        membership
                            .nodes()
                            .map(|(id, basic)| (basic.addr.clone(), *id)),
                        voter_set.iter().copied(),
                    );
                }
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
                let effective_preset = timings_preset(self.configured_timings);
                let recommended_preset = timings_preset(self.recommended_timings());
                let raft_service = self.raft_service_health();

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
                    timings_preset: Some(effective_preset),
                    recommended_timings_preset: Some(recommended_preset),
                    raft_service,
                    control_status,
                }
            }
        }
    }

    pub fn resolve_caller_node_id(&self, pen_node_id: &str) -> Option<NodeId> {
        let (self_node_id, self_machine_id, bootstrap_leader) = {
            let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
            if rt.state != ControlPlaneState::Active {
                return None;
            }
            (
                rt.node.as_ref().map(|n| n.id())?,
                rt.cluster.as_ref().map(|c| c.machine.clone()),
                rt.bootstrap_leader.clone(),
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
        if self.is_auto() {
            let machine = if let Some(b) = &bindings {
                let device = b.device_of(pen_node_id)?;
                if self
                    .dialer
                    .policy
                    .get()
                    .is_some_and(|check| check(&device).is_none())
                    || b.node_of(&device).as_deref() != Some(pen_node_id)
                    || !self.peers.live_member(pen_node_id)
                {
                    return None;
                }
                device
            } else {
                // Explicit in-process test transports have no Pen snapshot.
                self.peers.machine_id_for(resolved)?
            };
            let members = self
                .membership_by_machine
                .read()
                .unwrap_or_else(|p| p.into_inner());
            let pending = members.len() == 1
                && members.values().next() == Some(&self_node_id)
                && self.voter_node_ids().is_empty()
                && bootstrap_leader.is_some_and(|leader| {
                    leader.node_id == resolved
                        && leader.machine_id == machine
                        && leader.pen_node_id == pen_node_id
                });
            if self_machine_id.as_ref() == Some(&machine)
                || (!pending && members.get(&machine) != Some(&resolved))
            {
                return None;
            }
        }
        if resolved == self_node_id {
            return None;
        }
        Some(resolved)
    }

    /// Serves one verified incoming `goat2-raft` stream until EOF, sender spoofing, peer
    /// revocation, or control-plane shutdown.
    pub async fn serve_verified_stream<S, R>(
        self: &Arc<Self>,
        caller_pen_node_id: String,
        mut stream: S,
        revoked: R,
    ) where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        R: Future<Output = ()> + Send,
    {
        let bound = self
            .bindings
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|b| b.device_of(&caller_pen_node_id));
        if self.dialer.policy.get().is_some() && bound.is_none() {
            return;
        }
        let Ok(mut invalidated) = self.dialer.route_watch(bound.as_deref()) else {
            return;
        };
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

        let auto = node.lineage().is_auto();
        tokio::pin!(revoked);
        let routes = invalidated.invalidated();
        tokio::pin!(routes);
        if auto {
            tokio::select! {
                biased;
                _ = &mut revoked => return,
                _ = &mut routes => return,
                result = crate::control_plane::transport::bind_auto(&mut stream, node.lineage(), node.id(), expected_node_id, false) => {
                    if result.is_err() { return; }
                }
            }
        }
        let (mismatch_tx, mismatch_rx) = oneshot::channel::<()>();
        let mismatch_tx = Arc::new(Mutex::new(Some(mismatch_tx)));
        let (ended_tx, ended_rx) = watch::channel(false);

        let caller_for_log = caller_pen_node_id;
        let node_for_handler = node.clone();
        let weak = Arc::downgrade(self);
        let handler = move |req: RaftRequest| {
            let weak = weak.clone();
            let node = node_for_handler.clone();
            let mismatch_tx = mismatch_tx.clone();
            let caller = caller_for_log.clone();
            let mut ended_rx = ended_rx.clone();
            async move {
                let claimed = req.sender();
                if claimed != expected_node_id
                    || (auto
                        && (req.lineage != *node.lineage()
                            || !weak.upgrade().is_some_and(|cp| {
                                cp.resolve_caller_node_id(&caller) == Some(expected_node_id)
                                    && cp.guard_node(&node).is_some()
                            })))
                {
                    tracing::warn!(
                        caller_pen_node_id = %caller,
                        expected_node_id,
                        claimed_node_id = claimed,
                        "dropping raft stream: sender or control record mismatch"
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
                    tokio::select! {
                        biased;
                        _ = ended_rx.wait_for(|v| *v) => RaftResponse::OtherLineage {current:node.lineage().clone()},
                        response = node.handle(req) => response,
                    }
                }
            }
        };

        let wait_shutdown = async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
        };

        {
            let serve = goat2_control::wire::serve_line(stream, handler);
            tokio::select! {
                biased;
                _ = wait_shutdown => {}
                _ = &mut revoked => {}
                _ = &mut routes, if auto => {}
                _ = mismatch_rx => {}
                () = serve => {}
            }
        }
        let _ = ended_tx.send(true);
    }

    /// Gracefully and idempotently stops the control-plane node and closes all active streams.
    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        let _exclusive = self.lifecycle.write().await;
        self.dialer.clear();
        self.peers.clear_snapshot_members();
        self.set_raft_service_health(None);
        let node = {
            let mut rt = self.runtime.write().unwrap_or_else(|p| p.into_inner());
            rt.state = ControlPlaneState::Stopped;
            rt.abort_watchers();
            rt.node.take()
        };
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

impl ControlPlaneHandle {
    /// Install the live, revocable desktop policy before exposing an automatic node to Pen.
    pub async fn start_for_host(
        config: ControlPlaneConfig,
        links: &Arc<Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
        memory: &Arc<goat2_host_memory::MemoryService>,
    ) -> Arc<Self> {
        let control_plane = match Box::pin(Self::start(config)).await {
            Ok(cp) => cp,
            Err(err) => {
                tracing::error!(
                    %err,
                    "control plane failed to start; continuing host with fail-closed control-plane state"
                );
                Self::failed(err.to_string())
            }
        };
        if control_plane.is_auto() {
            let current = Arc::downgrade(links);
            let memory = Arc::downgrade(memory);
            control_plane.set_auto_peer_policy(move |machine| {
                let links = current.upgrade()?.lock().ok()?.clone()?;
                let access = memory.upgrade()?.peer_access()?;
                let watch = access.subscribe_members();
                let pen = links.resolve_bound_device(machine)?;
                access.fleet_hub_mesh(&pen)?;
                (links.is_authorized_bound_peer(&pen)
                    && links.bound_device_for_node(&pen).as_deref() == Some(machine)
                    && links.machine_enabled(machine) == Some(true)
                    && links.machine_drain_state(machine)
                        == goat2_fleet::admission::DrainState::Active
                    && !links
                        .alerts()
                        .iter()
                        .any(|a| a.holder.as_ref().is_some_and(|h| h.node_id == machine)))
                .then_some(watch)
            });
        }

        control_plane
    }
}
