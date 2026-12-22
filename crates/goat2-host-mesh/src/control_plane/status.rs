//! Control-plane health and membership snapshots reported by the host.

use goat2_control::state::LineageId;
use goat2_control::{MachineId, NodeId};
use serde::{Deserialize, Serialize};

/// Lifecycle state of the host's local control-plane node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlPlaneState {
    Disabled,
    Active,
    Superseded,
    Failed,
    Stopped,
}

/// Registration and reconnect state of the Pen `goat2-raft` service listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RaftServiceState {
    Unregistered,
    Registered,
    Reconnecting,
    Failed,
}

/// Point-in-time health of the Pen `goat2-raft` service registration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaftServiceHealth {
    pub state: RaftServiceState,
    pub reconnect_attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

impl RaftServiceHealth {
    pub fn unregistered() -> Self {
        Self {
            state: RaftServiceState::Unregistered,
            reconnect_attempts: 0,
            last_error: None,
        }
    }

    pub fn registered(reconnect_attempts: u32) -> Self {
        Self {
            state: RaftServiceState::Registered,
            reconnect_attempts,
            last_error: None,
        }
    }

    pub fn reconnecting(reconnect_attempts: u32, error: impl Into<String>) -> Self {
        Self {
            state: RaftServiceState::Reconnecting,
            reconnect_attempts,
            last_error: Some(error.into()),
        }
    }

    pub fn failed(reconnect_attempts: u32, error: impl Into<String>) -> Self {
        Self {
            state: RaftServiceState::Failed,
            reconnect_attempts,
            last_error: Some(error.into()),
        }
    }
}

/// Effective Raft timing preset derived from `ControlTimings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlTimingsPreset {
    Direct,
    Relay,
    Custom,
}

/// Summary view of a single Raft member in the control-plane cluster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaftMemberView {
    pub node_id: NodeId,
    pub machine: MachineId,
    pub voter: bool,
    pub leading: bool,
}

/// Point-in-time health snapshot of the host's control-plane node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPlaneHealth {
    pub state: ControlPlaneState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<LineageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<LineageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_machine: Option<String>,
    pub is_leader: bool,
    pub voters: usize,
    pub learners: usize,
    #[serde(default)]
    pub members: Vec<RaftMemberView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_applied_index: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings_preset: Option<ControlTimingsPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_timings_preset: Option<ControlTimingsPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raft_service: Option<RaftServiceHealth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_status: Option<goat2_control::status::ControlStatus>,
}

impl ControlPlaneHealth {
    pub fn disabled() -> Self {
        Self {
            state: ControlPlaneState::Disabled,
            cluster_id: None,
            node_id: None,
            machine_id: None,
            lineage: None,
            superseded_by: None,
            term: None,
            leader_node_id: None,
            leader_machine: None,
            is_leader: false,
            voters: 0,
            learners: 0,
            members: Vec::new(),
            last_applied_index: None,
            error: None,
            timings_preset: None,
            recommended_timings_preset: None,
            raft_service: None,
            control_status: None,
        }
    }

    pub fn stopped() -> Self {
        Self {
            state: ControlPlaneState::Stopped,
            cluster_id: None,
            node_id: None,
            machine_id: None,
            lineage: None,
            superseded_by: None,
            term: None,
            leader_node_id: None,
            leader_machine: None,
            is_leader: false,
            voters: 0,
            learners: 0,
            members: Vec::new(),
            last_applied_index: None,
            error: None,
            timings_preset: None,
            recommended_timings_preset: None,
            raft_service: None,
            control_status: None,
        }
    }

    pub fn failed(reason: String) -> Self {
        Self {
            state: ControlPlaneState::Failed,
            cluster_id: None,
            node_id: None,
            machine_id: None,
            lineage: None,
            superseded_by: None,
            term: None,
            leader_node_id: None,
            leader_machine: None,
            is_leader: false,
            voters: 0,
            learners: 0,
            members: Vec::new(),
            last_applied_index: None,
            error: Some(reason),
            timings_preset: None,
            recommended_timings_preset: None,
            raft_service: None,
            control_status: None,
        }
    }

    pub fn superseded(
        cluster_id: String,
        node_id: NodeId,
        machine_id: String,
        lineage: LineageId,
        superseded_by: LineageId,
    ) -> Self {
        Self {
            state: ControlPlaneState::Superseded,
            cluster_id: Some(cluster_id),
            node_id: Some(node_id),
            machine_id: Some(machine_id),
            lineage: Some(lineage),
            superseded_by: Some(superseded_by),
            term: None,
            leader_node_id: None,
            leader_machine: None,
            is_leader: false,
            voters: 0,
            learners: 0,
            members: Vec::new(),
            last_applied_index: None,
            error: None,
            timings_preset: None,
            recommended_timings_preset: None,
            raft_service: None,
            control_status: None,
        }
    }
}

/// What the fleet snapshot's control-record fields are built from (P4-15): the handle's lifecycle
/// state and, while the record runs, the node's own metrics and the applied Home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetControlInput {
    pub state: ControlPlaneState,
    pub error: Option<String>,
    /// The node's metrics; None unless the record runs.
    pub metrics: Option<goat2_control::node::MetricsView>,
    pub home: Option<MachineId>,
    /// A peer of a newer lineage was seen (the node's superseded watch).
    pub superseded: bool,
    pub raft_service: Option<RaftServiceHealth>,
}

/// The fleet snapshot's `controlPlane` and `home` (P4-15). Neither is sent while the record is
/// disabled or stopped, and `home` only once the record has set Home and still runs. The state
/// follows the web's reading order (fleetControlMeta.ts): superseded, failed, quorum lost, the
/// service stream down, no leader, then healthy.
pub fn fleet_control(
    input: &FleetControlInput,
) -> (
    Option<goat2_contracts::FleetControlPlane>,
    Option<goat2_contracts::FleetHome>,
) {
    use goat2_contracts::{
        FleetControlPlane, FleetControlPlaneState as S, FleetControlRole, FleetHome,
    };
    use goat2_control::status::MemberRole;
    let service_healthy = input.raft_service.as_ref().and_then(|s| match s.state {
        RaftServiceState::Registered => Some(true),
        RaftServiceState::Reconnecting | RaftServiceState::Failed => Some(false),
        RaftServiceState::Unregistered => None,
    });
    let base = |state: S| FleetControlPlane {
        state,
        term: None,
        leader_node_id: None,
        home_node_id: None,
        voter_node_ids: Vec::new(),
        learner_node_ids: Vec::new(),
        switchable_node_ids: None,
        standby_copy_node_ids: None,
        role: None,
        has_quorum: None,
        raft_service_healthy: service_healthy,
        superseded: false,
        error: None,
    };
    let cp = match input.state {
        ControlPlaneState::Disabled | ControlPlaneState::Stopped => return (None, None),
        ControlPlaneState::Failed => FleetControlPlane {
            error: Some(goat2_contracts::fleet_control_error(
                input
                    .error
                    .as_deref()
                    .unwrap_or("control plane startup failed"),
            )),
            ..base(S::Failed)
        },
        ControlPlaneState::Superseded => FleetControlPlane {
            superseded: true,
            ..base(S::Superseded)
        },
        ControlPlaneState::Active => {
            let Some(m) = input.metrics.as_ref() else {
                return (None, None);
            };
            let service = input.raft_service.as_ref();
            let state = if input.superseded {
                S::Superseded
            } else if m.leading && !m.quorum_fresh {
                S::QuorumLost
            } else if service.is_some_and(|s| s.state == RaftServiceState::Failed) {
                S::Failed
            } else if service.is_some_and(|s| s.state == RaftServiceState::Reconnecting) {
                S::Reconnecting
            } else if m.leader.is_none() {
                S::NoLeader
            } else {
                S::Healthy
            };
            let error = service
                .filter(|s| s.state == RaftServiceState::Failed)
                .and_then(|s| s.last_error.as_deref())
                .map(goat2_contracts::fleet_control_error);
            let voter_node_ids = fleet_voters(&m.voters);
            let learner_node_ids: Vec<String> = fleet_voters(&m.learners)
                .into_iter()
                .filter(|id| !voter_node_ids.contains(id))
                .collect();
            FleetControlPlane {
                term: Some(m.term),
                leader_node_id: m.leader.clone().filter(|id| fleet_id_ok(id)),
                home_node_id: input.home.clone().filter(|id| fleet_id_ok(id)),
                voter_node_ids,
                learner_node_ids,
                role: m.role.map(|role| match role {
                    MemberRole::Voter => FleetControlRole::Voter,
                    MemberRole::Witness => FleetControlRole::Witness,
                    MemberRole::Learner => FleetControlRole::Learner,
                }),
                has_quorum: m.leading.then_some(m.quorum_fresh),
                superseded: input.superseded,
                error,
                ..base(state)
            }
        }
    };
    let home = cp.home_node_id.clone().map(|node_id| FleetHome {
        node_id,
        voter_count: cp.voter_node_ids.len() as u32,
        voter_node_ids: cp.voter_node_ids.clone(),
        healthy: Some(cp.state == S::Healthy),
    });
    (Some(cp), home)
}

/// A machine id the contract can carry (it refuses the snapshot otherwise).
fn fleet_id_ok(id: &str) -> bool {
    goat2_contracts::fleet_voters_ok(std::slice::from_ref(&id.to_owned()))
}

/// Sorted, unique, well formed and bounded, as the contract requires.
fn fleet_voters(ids: &[MachineId]) -> Vec<String> {
    let mut out: Vec<String> = ids.iter().filter(|id| fleet_id_ok(id)).cloned().collect();
    out.sort();
    out.dedup();
    out.truncate(goat2_contracts::MAX_FLEET_CONTROL_VOTERS);
    out
}
