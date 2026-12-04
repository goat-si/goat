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
