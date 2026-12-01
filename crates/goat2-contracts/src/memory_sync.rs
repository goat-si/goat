//! Wire and storage contracts for Pen 2 multi-device memory synchronization.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Hybrid logical clock timestamp ordering memory operations across devices.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHlc {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub ms: u64,
    pub c: u32,
}

/// Per-origin causal sequence watermark map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryVersionVector {
    #[serde(default, with = "safe_u64_map")]
    #[ts(as = "BTreeMap<String, u64>")]
    #[schemars(with = "BTreeMap<String, u64>")]
    pub entries: BTreeMap<String, u64>,
}

impl MemoryVersionVector {
    /// Returns the highest known sequence for `origin`, or `0` if unseen.
    pub fn get(&self, origin: &str) -> u64 {
        self.entries.get(origin).copied().unwrap_or(0)
    }

    /// Monotonically advances `origin`'s sequence number.
    pub fn advance(&mut self, origin: &str, seq: u64) {
        let current = self.entries.entry(origin.to_owned()).or_insert(0);
        if seq > *current {
            *current = seq;
        }
    }

    /// Pointwise maximum merge with another version vector.
    pub fn merge(&mut self, other: &Self) {
        for (origin, &seq) in &other.entries {
            self.advance(origin, seq);
        }
    }

    /// Returns `true` if any origin in `floor` has a sequence strictly greater than `self`.
    pub fn is_behind(&self, floor: &Self) -> bool {
        floor
            .entries
            .iter()
            .any(|(origin, &floor_seq)| self.get(origin) < floor_seq)
    }
}

mod safe_u64_map {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

    use crate::limits::MAX_SAFE_WIRE_INTEGER;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<String, u64>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        for &seq in map.values() {
            if seq > MAX_SAFE_WIRE_INTEGER {
                return Err(<S::Error as ser::Error>::custom(format!(
                    "{seq} is above the safe wire integer {MAX_SAFE_WIRE_INTEGER}"
                )));
            }
        }
        map.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, u64>, D::Error> {
        let map = BTreeMap::<String, u64>::deserialize(deserializer)?;
        for &seq in map.values() {
            if seq > MAX_SAFE_WIRE_INTEGER {
                return Err(<D::Error as de::Error>::custom(format!(
                    "{seq} is above the safe wire integer {MAX_SAFE_WIRE_INTEGER}"
                )));
            }
        }
        Ok(map)
    }
}

/// Kind of replicated memory journal operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOpKind {
    Put,
    AppendEpisodic,
    Delete,
    Forget,
    Conflict,
}

/// Target selector carried by a replicated forget tombstone operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryForgetTarget {
    pub tombstone_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sentence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
}

/// One replicated memory operation carried over Pen and stored in the sync journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySyncOp {
    pub op_id: String,
    pub origin: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    pub hlc: MemoryHlc,
    pub path: String,
    pub kind: MemoryOpKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub content_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub forget_target: Option<MemoryForgetTarget>,
    /// Causal predecessor HLC on `path` observed before this local write, so sequential edits
    /// across devices do not emit spurious conflict files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_hlc: Option<MemoryHlc>,
    /// Causal predecessor origin on `path` observed before this local write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_origin: Option<String>,
}

/// Current synchronization state for one Pen peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemorySyncPeerState {
    Idle,
    Connecting,
    Syncing,
    CaughtUp,
    SnapshotRequired,
    Error,
    Disabled,
}

/// Status summary for one known memory sync peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySyncPeerStatus {
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    pub state: MemorySyncPeerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_seen_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_synced_at: Option<String>,
    pub pending_ops: u32,
    pub snapshot_needed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
}

/// Aggregate status of the local memory sync engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySyncStatusSnapshot {
    pub enabled: bool,
    pub protocol_version: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub local_seq: u64,
    pub journal_ops: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub journal_bytes: u64,
    pub inbox_ops: u32,
    pub snapshot_needed: bool,
    #[serde(default)]
    pub peers: Vec<MemorySyncPeerStatus>,
}

/// One file carried inside a full memory sync snapshot chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySnapshotFile {
    pub path: String,
    pub hlc: MemoryHlc,
    pub origin: String,
    pub revision: String,
    pub content: String,
}

/// Wire frame exchanged on the Pen 2 memory sync stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MemorySyncFrame {
    Hello {
        protocol_version: u32,
        device_id: String,
        vector: MemoryVersionVector,
        floor_vector: MemoryVersionVector,
        snapshot_needed: bool,
    },
    Ops {
        batch_id: String,
        ops: Vec<MemorySyncOp>,
        has_more: bool,
    },
    Ack {
        batch_id: String,
        vector: MemoryVersionVector,
    },
    SnapshotRequest {
        since_vector: MemoryVersionVector,
    },
    SnapshotChunk {
        snapshot_id: String,
        seq: u32,
        total_chunks: u32,
        files: Vec<MemorySnapshotFile>,
        forgotten_lines: Vec<String>,
        vector: MemoryVersionVector,
    },
    SnapshotAck {
        snapshot_id: String,
        vector: MemoryVersionVector,
    },
    SyncError {
        code: String,
        message: String,
    },
}
