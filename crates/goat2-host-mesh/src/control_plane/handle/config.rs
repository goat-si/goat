//! Control-plane startup configuration: environment variables, transport mode, peers and modes.

use super::*;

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
    /// Derive from voter paths. Automatic formation starts before Pen observes paths.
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
                tracing::warn!(target: "goat2_host_mesh::control_plane::handle", entry = %trimmed, "ignoring malformed GOAT2_CONTROL_PLANE_PEERS entry");
                continue;
            }
            let Ok(node_id) = parts[0].parse::<NodeId>() else {
                tracing::warn!(target: "goat2_host_mesh::control_plane::handle", entry = %trimmed, "ignoring peer entry with invalid node_id");
                continue;
            };
            if node_id == 0 || parts[1].is_empty() {
                tracing::warn!(target: "goat2_host_mesh::control_plane::handle", entry = %trimmed, "ignoring peer entry with zero node_id or empty machine_id");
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
                        tracing::warn!(target: "goat2_host_mesh::control_plane::handle", entry = %trimmed, token = %other, "ignoring unknown peer attribute");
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
    Auto,
    Standalone,
    ClusterMember {
        node_id: NodeId,
        cluster_id: String,
        bootstrap_single_voter: bool,
    },
}

impl ControlPlaneMode {
    fn startup_timings(
        &self,
        transport: ControlTransportMode,
        paths: impl IntoIterator<Item = VoterPath>,
    ) -> ControlTimings {
        let mut paths = paths.into_iter().peekable();
        // Auto forbids static peers and the founder can gain voters without
        // restarting. An empty list here is not evidence of a direct fleet.
        if *self == Self::Auto && transport == ControlTransportMode::Auto && paths.peek().is_none()
        {
            return ControlTimings::relay();
        }
        resolve_control_timings(transport, paths)
    }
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
    /// Production default. Injectable and fake hosts use [Self::for_host] instead.
    pub fn from_env(data_dir: PathBuf, machine_id: String) -> Self {
        Self::for_host(data_dir, machine_id, true)
    }

    pub fn for_host(data_dir: PathBuf, machine_id: String, real_engine: bool) -> Self {
        let setting = std::env::var(CONTROL_PLANE_ENV);
        let mode_name = setting.as_ref().map(|s| s.trim().to_ascii_lowercase()).ok();
        if matches!(mode_name.as_deref(), Some("0" | "false" | "off")) {
            return Self::disabled(data_dir, machine_id);
        }

        // Reading configuration must never create a control directory. During a
        // cutover cluster.json may still name the old node or be between renames.
        let mut config_error = None;
        let existing_cluster = match auto::read_cluster(&data_dir) {
            Ok(info) => info,
            Err(e) => {
                config_error = Some(format!("unreadable control record: {e}"));
                None
            }
        };
        let transition = match auto::read_adoption(&data_dir) {
            Ok(value) => value.is_some(),
            Err(e) => {
                config_error = Some(format!("unreadable learner journal: {e}"));
                false
            }
        };
        let automatic = transition || existing_cluster.as_ref().is_some_and(auto::is_auto);
        if !real_engine && matches!(setting, Err(std::env::VarError::NotPresent)) {
            return Self {
                config_error,
                ..Self::disabled(data_dir, machine_id)
            };
        }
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
        let mode = match mode_name.as_deref() {
            Some(raw) => match raw {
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
                "auto" => ControlPlaneMode::Auto,
                _ => {
                    config_error = Some("invalid control plane mode".into());
                    ControlPlaneMode::Disabled
                }
            },
            None if matches!(setting, Err(std::env::VarError::NotUnicode(_))) => {
                config_error = Some("invalid control plane mode".into());
                ControlPlaneMode::Disabled
            }
            None if existing_cluster.is_some() && !automatic => ControlPlaneMode::Standalone,
            None => ControlPlaneMode::Auto,
        };
        if automatic && mode != ControlPlaneMode::Auto {
            config_error = Some("manual configuration conflicts with an automatic record".into());
        }
        if mode == ControlPlaneMode::Auto
            && (!initial_peers.is_empty()
                || [
                    CONTROL_PLANE_NODE_ID_ENV,
                    CONTROL_PLANE_CLUSTER_ID_ENV,
                    CONTROL_PLANE_BOOTSTRAP_ENV,
                ]
                .iter()
                .any(|k| std::env::var_os(k).is_some()))
        {
            config_error = Some("automatic startup conflicts with static cluster settings".into());
        }

        let voter_paths = initial_peers
            .iter()
            .filter(|peer| peer.voter)
            .map(|peer| peer.path);
        let timings = mode.startup_timings(transport_mode, voter_paths);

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
            self.timings = self
                .mode
                .startup_timings(self.transport_mode, self.voter_paths());
        }
        self
    }

    /// Sets [`ControlTransportMode`] and updates `timings` accordingly.
    pub fn with_transport_mode(mut self, mode: ControlTransportMode) -> Self {
        self.transport_mode = mode;
        self.timings = self.mode.startup_timings(mode, self.voter_paths());
        self
    }

    /// Selects `timings` dynamically via [`ControlTimings::for_voter_paths`].
    pub fn with_voter_paths(mut self, paths: impl IntoIterator<Item = VoterPath>) -> Self {
        self.timings = self.mode.startup_timings(self.transport_mode, paths);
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
