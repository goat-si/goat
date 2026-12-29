//! The mesh replicates leases, placements, desired state, fire receipts, inbox order
//! and Home through [`transport::ControlTransport`]. Conversations, terminals and
//! results stay on their machines.

pub mod disk;
pub mod lease_client;
pub mod node;
pub mod reclaim;
pub mod state;
pub mod status;
pub mod store;
pub mod transport;
pub mod types;
pub mod wire;

pub use node::{
    ControlAccess, ControlAuthorizer, ControlNode, ControlTimings, NodeConfig, VOTER_STANDBY_KEY,
    VoterPath, encode_voter_standby_machines, voter_standby_machines,
};
pub use state::{
    Command, ControlEntry, ControlState, MAX_ENTRY_BYTES, MAX_INLINE_PAYLOAD_BYTES,
    MAX_METADATA_STRING_BYTES, MAX_SNAPSHOT_CHUNKS, MAX_SNAPSHOT_COMPRESSED_BYTES,
    MAX_SNAPSHOT_UNCOMPRESSED_BYTES, MAX_STATE_BUDGET_BYTES, MachineId, Response,
    SNAPSHOT_CHUNK_BYTES,
};
pub use transport::{
    ControlClient, ControlProposeReply, ControlTransport, ControlWatchReply, ForwardError,
    PeerRoles, RaftReply, RaftRequest, RaftResponse, RaftRpc, SnapshotChunkReply, SnapshotReceiver,
    TransportError, WatchError, WatchUpdate,
};
pub use types::{NodeId, TypeConfig};
