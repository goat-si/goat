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

/// Environment variable selecting the host's control-plane startup mode.
pub const CONTROL_PLANE_ENV: &str = "GOAT2_CONTROL_PLANE";
/// Environment variable naming the Raft cluster id when `GOAT2_CONTROL_PLANE=cluster`.
pub const CONTROL_PLANE_CLUSTER_ID_ENV: &str = "GOAT2_CONTROL_PLANE_CLUSTER_ID";
/// Environment variable naming this host's numeric Raft node id when `GOAT2_CONTROL_PLANE=cluster`.
pub const CONTROL_PLANE_NODE_ID_ENV: &str = "GOAT2_CONTROL_PLANE_NODE_ID";
/// Environment variable selecting cluster bootstrap behavior (`single` | `cluster` | `none`).
pub const CONTROL_PLANE_BOOTSTRAP_ENV: &str = "GOAT2_CONTROL_PLANE_BOOTSTRAP";
/// Environment variable listing static cluster peers (`node_id:machine_id[:pen_node_id[:direct|relay[:voter|learner]]]`).
pub const CONTROL_PLANE_PEERS_ENV: &str = "GOAT2_CONTROL_PLANE_PEERS";
/// Environment variable selecting direct vs relay Raft timings (`auto` | `direct` | `relay`).
pub const CONTROL_PLANE_TRANSPORT_ENV: &str = "GOAT2_CONTROL_PLANE_TRANSPORT";
/// Environment variable controlling whether this node campaigns in elections (`0`/`false`/`witness` disables campaigning).
pub const CONTROL_PLANE_CAMPAIGN_ENV: &str = "GOAT2_CONTROL_PLANE_CAMPAIGN";

/// Transport path preference for selecting Raft [`ControlTimings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlTransportMode {
    /// Derive from voter peer paths via [`ControlTimings::for_voter_paths`] (defaults to direct).
    #[default]
    Auto,
    /// Force direct (LAN / Tailscale) timings.
    Direct,
    /// Force relay-safe timings.
    Relay,
}

impl ControlTransportMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "direct" => Some(Self::Direct),
            "relay" => Some(Self::Relay),
            _ => None,
        }
    }
}

/// Resolves effective [`ControlTimings`] from a [`ControlTransportMode`] and voter peer paths.
pub fn resolve_control_timings(
    transport: ControlTransportMode,
    voter_paths: impl IntoIterator<Item = VoterPath>,
) -> ControlTimings {
    match transport {
        ControlTransportMode::Direct => ControlTimings::direct(),
        ControlTransportMode::Relay => ControlTimings::relay(),
        ControlTransportMode::Auto => ControlTimings::for_voter_paths(voter_paths),
    }
}

/// Classifies a [`ControlTimings`] value into its [`ControlTimingsPreset`].
pub fn timings_preset(timings: ControlTimings) -> ControlTimingsPreset {
    if timings == ControlTimings::direct() {
        ControlTimingsPreset::Direct
    } else if timings == ControlTimings::relay() {
        ControlTimingsPreset::Relay
    } else {
        ControlTimingsPreset::Custom
    }
}

/// Static peer configuration for a multi-node Raft cluster member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterPeerConfig {
    pub node_id: NodeId,
    pub machine_id: String,
    pub pen_node_id: String,
    pub noise_pub: Option<String>,
    pub voter: bool,
    pub path: VoterPath,
}

impl ClusterPeerConfig {
    pub fn new(node_id: NodeId, machine_id: impl Into<String>) -> Self {
        Self {
            node_id,
            machine_id: machine_id.into(),
            pen_node_id: String::new(),
            noise_pub: None,
            voter: true,
            path: VoterPath::Direct,
        }
    }

    pub fn with_pen_node_id(mut self, pen_node_id: impl Into<String>) -> Self {
        self.pen_node_id = pen_node_id.into();
        self
    }

    pub fn with_noise_pub(mut self, noise_pub: impl Into<String>) -> Self {
        self.noise_pub = Some(noise_pub.into());
        self
    }

    pub fn with_voter(mut self, voter: bool) -> Self {
        self.voter = voter;
        self
    }

    pub fn with_path(mut self, path: VoterPath) -> Self {
        self.path = path;
        self
    }

    /// Parses comma-separated peer entries of the form:
    /// `node_id:machine_id[:pen_node_id[:direct|relay[:voter|learner]]]`.
    pub fn parse_list(raw: &str) -> Vec<Self> {
        let mut peers = Vec::new();
        for item in raw.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parts: Vec<&str> = trimmed.split(':').map(str::trim).collect();
            if parts.len() < 2 {
                tracing::warn!(entry = %trimmed, "ignoring malformed GOAT2_CONTROL_PLANE_PEERS entry");
                continue;
            }
            let Ok(node_id) = parts[0].parse::<NodeId>() else {
                tracing::warn!(entry = %trimmed, "ignoring peer entry with invalid node_id");
                continue;
            };
            if node_id == 0 || parts[1].is_empty() {
                tracing::warn!(entry = %trimmed, "ignoring peer entry with zero node_id or empty machine_id");
                continue;
            }
            let machine_id = parts[1].to_owned();
            let pen_node_id = parts.get(2).copied().unwrap_or_default().to_owned();
            let mut path = VoterPath::Direct;
            let mut voter = true;
            for token in parts.iter().skip(3) {
                match token.to_ascii_lowercase().as_str() {
                    "" => {}
                    "direct" => path = VoterPath::Direct,
                    "relay" => path = VoterPath::Relay,
                    "voter" => voter = true,
                    "learner" => voter = false,
                    other => {
                        tracing::warn!(entry = %trimmed, token = %other, "ignoring unknown peer attribute");
                    }
                }
            }
            peers.push(Self {
                node_id,
                machine_id,
                pen_node_id,
                noise_pub: None,
                voter,
                path,
            });
        }
        peers
    }
}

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
    pub transport_mode: ControlTransportMode,
    pub initial_peers: Vec<ClusterPeerConfig>,
    pub bootstrap_initial_voters: bool,
    pub campaign: bool,
    pub clock: Option<Clock>,
    /// Deferred configuration validation error surfaced fail-closed by [`ControlPlaneHandle::start`].
    pub config_error: Option<String>,
}

impl fmt::Debug for ControlPlaneConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlPlaneConfig")
            .field("data_dir", &self.data_dir)
            .field("machine_id", &self.machine_id)
            .field("mode", &self.mode)
            .field("timings", &self.timings)
            .field("transport_mode", &self.transport_mode)
            .field("initial_peers", &self.initial_peers)
            .field("bootstrap_initial_voters", &self.bootstrap_initial_voters)
            .field("campaign", &self.campaign)
            .field("clock", &self.clock.as_ref().map(|_| "<custom>"))
            .field("config_error", &self.config_error)
            .finish()
    }
}

impl ControlPlaneConfig {
    /// Builds a config from `GOAT2_CONTROL_PLANE*` environment variables, falling back to resuming
    /// an existing `<data_dir>/control/cluster.json` as [`ControlPlaneMode::Standalone`] or
    /// staying [`ControlPlaneMode::Disabled`] when unset.
    pub fn from_env(data_dir: PathBuf, machine_id: String) -> Self {
        let existing_cluster = ControlDir::open(&data_dir)
            .ok()
            .and_then(|dir| dir.cluster().ok().flatten());
        let cluster_exists =
            existing_cluster.is_some() || data_dir.join("control").join("cluster.json").exists();

        let transport_mode = std::env::var(CONTROL_PLANE_TRANSPORT_ENV)
            .ok()
            .and_then(|raw| ControlTransportMode::parse(&raw))
            .unwrap_or(ControlTransportMode::Auto);

        let initial_peers = std::env::var(CONTROL_PLANE_PEERS_ENV)
            .ok()
            .map(|raw| ClusterPeerConfig::parse_list(&raw))
            .unwrap_or_default();

        let campaign = std::env::var(CONTROL_PLANE_CAMPAIGN_ENV)
            .ok()
            .map(|raw| {
                !matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "witness" | "off"
                )
            })
            .unwrap_or(true);

        let mut bootstrap_initial_voters = false;
        let mut config_error: Option<String> = None;
        let mode = match std::env::var(CONTROL_PLANE_ENV) {
            Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "standalone" | "on" => ControlPlaneMode::Standalone,
                "0" | "false" | "off" => ControlPlaneMode::Disabled,
                "cluster" | "cluster_member" | "member" => {
                    let parsed_node_id = std::env::var(CONTROL_PLANE_NODE_ID_ENV)
                        .ok()
                        .and_then(|v| v.trim().parse::<NodeId>().ok())
                        .filter(|&id| id > 0)
                        .or_else(|| existing_cluster.as_ref().map(|c| c.node_id));
                    let node_id = match parsed_node_id {
                        Some(id) => id,
                        None => {
                            config_error = Some(format!(
                                "{CONTROL_PLANE_NODE_ID_ENV} is required in cluster mode when no existing cluster.json is present"
                            ));
                            0
                        }
                    };
                    let cluster_id = std::env::var(CONTROL_PLANE_CLUSTER_ID_ENV)
                        .ok()
                        .map(|v| v.trim().to_owned())
                        .filter(|v| !v.is_empty())
                        .or_else(|| existing_cluster.as_ref().map(|c| c.cluster_id.clone()))
                        .unwrap_or_else(|| "goat2-cluster".to_owned());
                    let bootstrap_single_voter = match std::env::var(CONTROL_PLANE_BOOTSTRAP_ENV) {
                        Ok(b) => match b.trim().to_ascii_lowercase().as_str() {
                            "1" | "true" | "single" => true,
                            "cluster" | "multi" | "voters" => {
                                bootstrap_initial_voters = true;
                                false
                            }
                            _ => false,
                        },
                        Err(_) => false,
                    };
                    ControlPlaneMode::ClusterMember {
                        node_id,
                        cluster_id,
                        bootstrap_single_voter,
                    }
                }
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

        let voter_paths = initial_peers
            .iter()
            .filter(|peer| peer.voter)
            .map(|peer| peer.path);
        let timings = resolve_control_timings(transport_mode, voter_paths);

        Self {
            data_dir,
            machine_id,
            mode,
            timings,
            transport_mode,
            initial_peers,
            bootstrap_initial_voters,
            campaign,
            clock: None,
            config_error,
        }
    }

    pub fn disabled(data_dir: PathBuf, machine_id: String) -> Self {
        Self {
            data_dir,
            machine_id,
            mode: ControlPlaneMode::Disabled,
            timings: ControlTimings::direct(),
            transport_mode: ControlTransportMode::Auto,
            initial_peers: Vec::new(),
            bootstrap_initial_voters: false,
            campaign: true,
            clock: None,
            config_error: None,
        }
    }

    pub fn standalone(data_dir: PathBuf, machine_id: String) -> Self {
        Self {
            data_dir,
            machine_id,
            mode: ControlPlaneMode::Standalone,
            timings: ControlTimings::direct(),
            transport_mode: ControlTransportMode::Auto,
            initial_peers: Vec::new(),
            bootstrap_initial_voters: false,
            campaign: true,
            clock: None,
            config_error: None,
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
            transport_mode: ControlTransportMode::Auto,
            initial_peers: Vec::new(),
            bootstrap_initial_voters: false,
            campaign: true,
            clock: None,
            config_error: None,
        }
    }

    /// Configures static peers and refreshes standard `timings` from voter paths when in `Auto` mode.
    pub fn with_peers(mut self, peers: Vec<ClusterPeerConfig>) -> Self {
        self.initial_peers = peers;
        if self.transport_mode == ControlTransportMode::Auto
            && matches!(
                timings_preset(self.timings),
                ControlTimingsPreset::Direct | ControlTimingsPreset::Relay
            )
        {
            self.timings = resolve_control_timings(self.transport_mode, self.voter_paths());
        }
        self
    }

    /// Sets [`ControlTransportMode`] and updates `timings` accordingly.
    pub fn with_transport_mode(mut self, mode: ControlTransportMode) -> Self {
        self.transport_mode = mode;
        self.timings = resolve_control_timings(mode, self.voter_paths());
        self
    }

    /// Selects `timings` dynamically via [`ControlTimings::for_voter_paths`].
    pub fn with_voter_paths(mut self, paths: impl IntoIterator<Item = VoterPath>) -> Self {
        self.timings = ControlTimings::for_voter_paths(paths);
        self
    }

    /// Enables or disables bootstrapping all configured initial voters (including self) on an
    /// uninitialized node.
    pub fn with_bootstrap_initial_voters(mut self, bootstrap: bool) -> Self {
        self.bootstrap_initial_voters = bootstrap;
        self
    }

    /// Configures whether this node campaigns in elections (`false` for witness nodes).
    pub fn with_campaign(mut self, campaign: bool) -> Self {
        self.campaign = campaign;
        self
    }

    /// Returns the [`VoterPath`] entries of all configured voting peers.
    pub fn voter_paths(&self) -> Vec<VoterPath> {
        self.initial_peers
            .iter()
            .filter(|peer| peer.voter)
            .map(|peer| peer.path)
            .collect()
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
    peer_sync_watcher: Option<tokio::task::AbortHandle>,
}

/// Host handle owning the local `goat2-control` Raft node, its swappable transport, peer
/// directory, and fail-closed lifecycle state.
pub struct ControlPlaneHandle {
    runtime: RwLock<RuntimeState>,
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
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Disabled,
                cluster: None,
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
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Failed,
                cluster: None,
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

    async fn start_inner(
        config: ControlPlaneConfig,
        initial_dialer: Option<Arc<dyn RaftDialer>>,
    ) -> Result<Arc<Self>, ControlPlaneError> {
        if config.mode == ControlPlaneMode::Disabled {
            return Ok(Self::disabled());
        }
        if let Some(err) = config.config_error {
            return Err(ControlPlaneError::Initialize(err));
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
                    let (membership_version, _) = watch::channel(0);
                    return Ok(Arc::new(Self {
                        runtime: RwLock::new(RuntimeState {
                            state: ControlPlaneState::Superseded,
                            cluster: Some(existing),
                            superseded_by: Some(newer),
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
                        configured_timings: config.timings,
                        transport_mode: config.transport_mode,
                        observed_voter_paths: RwLock::new(BTreeMap::new()),
                        raft_service_health: RwLock::new(None),
                        fleet_home: Mutex::new(None),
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
                    } => {
                        if *node_id == 0 {
                            return Err(ControlPlaneError::Initialize(
                                "cluster node_id must be >= 1 when no existing cluster.json is present".to_owned(),
                            ));
                        }
                        (*node_id, cluster_id.clone())
                    }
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

        let peers = PeerDirectory::new();
        let mut initial_voter_paths = BTreeMap::new();
        for peer in &config.initial_peers {
            if peer.node_id != info.node_id {
                peers.upsert_peer(PeerEndpoint {
                    node_id: peer.node_id,
                    machine_id: peer.machine_id.clone(),
                    pen_node_id: peer.pen_node_id.clone(),
                    noise_pub: peer.noise_pub.clone(),
                });
            }
            if peer.voter {
                initial_voter_paths.insert(peer.node_id, peer.path);
            }
        }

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

        let should_bootstrap_single = matches!(
            config.mode,
            ControlPlaneMode::Standalone
                | ControlPlaneMode::ClusterMember {
                    bootstrap_single_voter: true,
                    ..
                }
        );
        if config.bootstrap_initial_voters || should_bootstrap_single {
            let initialized = node
                .raft()
                .is_initialized()
                .await
                .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?;
            if !initialized {
                let mut voters = BTreeMap::new();
                let self_basic = serde_json::from_value(serde_json::json!({
                    "addr": info.machine,
                }))
                .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                voters.insert(info.node_id, self_basic);
                if config.bootstrap_initial_voters {
                    for peer in &config.initial_peers {
                        if peer.voter && peer.node_id != info.node_id {
                            let peer_basic = serde_json::from_value(serde_json::json!({
                                "addr": peer.machine_id,
                            }))
                            .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                            voters.insert(peer.node_id, peer_basic);
                        }
                    }
                    if voters.len().is_multiple_of(2) {
                        return Err(ControlPlaneError::Initialize(format!(
                            "{} initial voters: cluster bootstrap requires an odd voter count (1, 3, or 5)",
                            voters.len()
                        )));
                    }
                }
                node.initialize(voters)
                    .await
                    .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                // Wait briefly for openraft's core loop to publish the real initialized membership
                // config into metrics (never fabricate voter_ids from unjoined env config).
                let _ = node
                    .raft()
                    .wait(Some(Duration::from_secs(2)))
                    .metrics(
                        |m| m.membership_config.membership().nodes().next().is_some(),
                        "initialized membership",
                    )
                    .await;
            }
        }

        let (shutdown_tx, _) = watch::channel(false);
        let (membership_version, _) = watch::channel(0);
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
                peer_sync_watcher: None,
            }),
            dialer,
            peers,
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(initial_members),
            voter_ids: RwLock::new(BTreeSet::new()),
            membership_version,
            configured_timings: config.timings,
            transport_mode: config.transport_mode,
            observed_voter_paths: RwLock::new(initial_voter_paths),
            raft_service_health: RwLock::new(None),
            fleet_home: Mutex::new(None),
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
                let membership = m.membership_config.membership();
                handle.update_membership_cache(
                    membership
                        .nodes()
                        .map(|(id, basic)| (basic.addr.clone(), *id)),
                    membership.voter_ids(),
                );
            }
        })
        .abort_handle();

        let peer_sync_watcher = if !config.initial_peers.is_empty() {
            let weak_sync = Arc::downgrade(&handle);
            let node_for_sync = node.clone();
            let configured_peers = config.initial_peers.clone();
            let mut sync_shutdown_rx = handle.shutdown_tx.subscribe();
            Some(
                tokio::spawn(async move {
                    let mut backoff = Duration::from_millis(200);
                    let max_backoff = Duration::from_secs(5);
                    loop {
                        if *sync_shutdown_rx.borrow() {
                            return;
                        }
                        let leader_waiter = node_for_sync.raft().wait(None);
                        let metrics = tokio::select! {
                            biased;
                            _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                            res = leader_waiter.metrics(|m| m.state.is_leader(), "leader for peer sync") => match res {
                                Ok(m) => m,
                                Err(_) => return,
                            },
                        };
                        let Some(handle) = weak_sync.upgrade() else {
                            return;
                        };
                        let self_id = node_for_sync.id();
                        let membership = metrics.membership_config.membership();
                        let existing_nodes: BTreeSet<NodeId> =
                            membership.nodes().map(|(id, _)| *id).collect();
                        let current_voters: BTreeSet<NodeId> = membership.voter_ids().collect();
                        let mut target_voters = BTreeSet::new();
                        target_voters.insert(self_id);
                        for peer in &configured_peers {
                            if peer.voter {
                                target_voters.insert(peer.node_id);
                            }
                        }
                        let missing_peer = configured_peers
                            .iter()
                            .any(|p| p.node_id != self_id && !existing_nodes.contains(&p.node_id));
                        let needs_voter_update = !target_voters.len().is_multiple_of(2)
                            && target_voters != current_voters;
                        if !missing_peer && !needs_voter_update {
                            backoff = Duration::from_millis(200);
                            let seen_log_id = *metrics.membership_config.log_id();
                            let change_waiter = node_for_sync.raft().wait(None);
                            tokio::select! {
                                biased;
                                _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                                res = change_waiter.metrics(
                                    |m| {
                                        !m.state.is_leader()
                                            || *m.membership_config.log_id() != seen_log_id
                                    },
                                    "leader or membership change",
                                ) => {
                                    if res.is_err() {
                                        return;
                                    }
                                }
                            }
                            continue;
                        }
                        let sync_res = tokio::select! {
                            biased;
                            _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                            res = handle.sync_configured_peers(&configured_peers) => res,
                        };
                        match sync_res {
                            Ok(()) => {
                                backoff = Duration::from_millis(200);
                            }
                            Err(err) => {
                                tracing::debug!(
                                    %err,
                                    wait_ms = backoff.as_millis() as u64,
                                    "leader peer sync retry scheduled"
                                );
                                tokio::select! {
                                    biased;
                                    _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                                    () = tokio::time::sleep(backoff) => {}
                                }
                                backoff = (backoff * 2).min(max_backoff);
                            }
                        }
                    }
                })
                .abort_handle(),
            )
        } else {
            None
        };

        {
            let mut rt = handle.runtime.write().unwrap_or_else(|p| p.into_inner());
            if rt.state == ControlPlaneState::Active {
                rt.superseded_watcher = Some(watcher);
                rt.membership_watcher = Some(membership_watcher);
                rt.peer_sync_watcher = peer_sync_watcher;
            } else {
                // Only abort the superseded watcher if shutdown won; if `on_superseded` inside
                // `watcher` itself moved `state` to `Superseded`, let it finish saving and
                // clearing the dialer/shutdown watch.
                if rt.state == ControlPlaneState::Stopped {
                    watcher.abort();
                }
                membership_watcher.abort();
                if let Some(sync_watcher) = peer_sync_watcher {
                    sync_watcher.abort();
                }
            }
        }

        Ok(handle)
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
            self.membership_version.send_modify(|v| {
                *v = v.saturating_add(1);
            });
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
            if membership.nodes().next().is_some() {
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
        let node = self.active_node()?;
        node.propose(cmd).await.map_err(map_propose_error)
    }

    pub async fn add_learner(&self, id: NodeId, machine: &str) -> Result<(), ControlPlaneError> {
        let node = self.active_node()?;
        node.add_learner(id, machine)
            .await
            .map_err(map_propose_error)?;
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
                if membership.nodes().next().is_some() {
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
        self.set_raft_service_health(None);
        let (node, watcher, membership_watcher, peer_sync_watcher) = {
            let mut rt = self.runtime.write().unwrap_or_else(|p| p.into_inner());
            rt.state = ControlPlaneState::Stopped;
            (
                rt.node.take(),
                rt.superseded_watcher.take(),
                rt.membership_watcher.take(),
                rt.peer_sync_watcher.take(),
            )
        };
        if let Some(watcher) = watcher {
            watcher.abort();
        }
        if let Some(watcher) = membership_watcher {
            watcher.abort();
        }
        if let Some(watcher) = peer_sync_watcher {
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
