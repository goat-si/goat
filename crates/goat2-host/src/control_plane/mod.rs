//! Host wiring for the replicated control plane (`goat2-control`) over Pen 2 service streams
//! (`goat2-raft`).
//!
//! Manages node lifecycle, disk persistence under `<data dir>/control/`, peer addressing and
//! verified sender enforcement, and health reporting.

pub mod handle;
pub mod status;
pub mod transport;

#[cfg(test)]
mod tests;

pub use goat2_control::state::LineageId;
pub use goat2_control::wire::SERVICE as RAFT_SERVICE;
pub use goat2_control::{
    Command, ControlEntry, ControlNode, ControlState, ControlTimings, MachineId, NodeConfig,
    NodeId, RaftRequest, RaftResponse, Response,
};
pub use handle::{
    CONTROL_PLANE_ENV, ControlPlaneConfig, ControlPlaneError, ControlPlaneHandle, ControlPlaneMode,
};
pub use status::{ControlPlaneHealth, ControlPlaneState, RaftMemberView};
pub use transport::{
    BoxedRaftStream, PeerDirectory, PeerEndpoint, PenRaftDialer, RaftDialFuture, RaftDialer,
    RaftIo, SwappableRaftDialer,
};
