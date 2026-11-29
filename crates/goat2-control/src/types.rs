//! openraft type configuration for the control record.

use std::io::Cursor;

use crate::state::{ControlEntry, Response};

/// A voter or learner in the control record. Assigned once when a machine joins and never
/// reused (openraft "Node IDs must not be reused"); the machine's own id is its `BasicNode` addr.
pub type NodeId = u64;

/// Snapshot bytes: the serialized [`crate::ControlState`] (a few MB at most, PRD home.md).
pub type SnapshotData = Cursor<Vec<u8>>;

openraft::declare_raft_types!(
    /// Control record types: payload [`ControlEntry`], response [`Response`], default u64 ids,
    /// `BasicNode` and the tokio runtime.
    pub TypeConfig:
        D = ControlEntry,
        R = Response,
);

pub type Raft = openraft::Raft<TypeConfig, crate::store::StateMachineStore>;
