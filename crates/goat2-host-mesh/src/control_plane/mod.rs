//! Host wiring for the replicated control plane (`goat2-control`) over Pen 2 service streams
//! (`goat2-raft`).
//!
//! Manages node lifecycle, disk persistence under `<data dir>/control/`, peer addressing and
//! verified sender enforcement, and health reporting.

pub mod handle;
pub mod hub_ops;
pub mod roster;
pub mod status;
pub mod transport;
pub mod voter_ops;

#[cfg(test)]
mod fleet_failover_tests;
#[cfg(test)]
mod test_cluster;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transport_tests;

pub use goat2_control::state::LineageId;
pub use goat2_control::wire::SERVICE as RAFT_SERVICE;
pub use goat2_control::{
    Command, ControlEntry, ControlNode, ControlState, ControlTimings, MachineId, NodeConfig,
    NodeId, RaftRequest, RaftResponse, Response, VoterPath,
};
pub use handle::{
    CONTROL_PLANE_BOOTSTRAP_ENV, CONTROL_PLANE_CAMPAIGN_ENV, CONTROL_PLANE_CLUSTER_ID_ENV,
    CONTROL_PLANE_ENV, CONTROL_PLANE_NODE_ID_ENV, CONTROL_PLANE_PEERS_ENV,
    CONTROL_PLANE_TRANSPORT_ENV, ClusterPeerConfig, ControlPlaneConfig, ControlPlaneError,
    ControlPlaneHandle, ControlPlaneMode, ControlTransportMode, LearnerRemoval,
    resolve_control_timings, timings_preset,
};
pub use hub_ops::{
    HubMutationOutcome, HubOpError, HubOpErrorKind, SetHubRequest, StepDownHubRequest,
};
pub use status::{
    ControlPlaneHealth, ControlPlaneState, ControlTimingsPreset, RaftMemberView, RaftServiceHealth,
    RaftServiceState,
};
pub use transport::{
    BoxedRaftStream, PeerDirectory, PeerEndpoint, PenRaftDialer, RaftDialFuture, RaftDialer,
    RaftIo, SwappableRaftDialer,
};
pub use voter_ops::{SetVotersRequest, VoterMutationOutcome};
