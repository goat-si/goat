//! GOAT 2 control record (PRD home.md "실제 스택", part4/plan.md goat2-control row).
//!
//! A small replicated log, run by openraft 0.10, holding only what must exist once across the
//! device mesh: bot owner leases with fencing tokens, placement attempts and desired state,
//! schedule fire receipts, the inbox index (ids and order only) and the Home machine.
//! Conversations, terminals and results stay on each machine (Part 1).
//!
//! The crate knows no network: peers are reached through [`transport::ControlTransport`], which
//! the host backs with goat2-mesh (Pen service stream `goat2.raft`) and tests back with turmoil.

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
