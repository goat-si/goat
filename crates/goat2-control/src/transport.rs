//! The control record's network seam.
//!
//! openraft talks to peers through [`RaftNetworkV2`]; this module implements it once, over a
//! small [`ControlTransport`] that only moves [`RaftRpc`] / [`RaftReply`] messages. The host backs
//! the transport with goat2-mesh (the Pen service stream `goat2.raft`, PRD home.md "전송");
//! tests back it with turmoil. The receiving side hands each request to [`serve`] (or
//! [`crate::ControlNode::handle`], which maintains chunked snapshot reassembly and serves
//! non-voter control forwarding / watch RPCs).
//!
//! openraft's defaults would make `pre_vote` always grant (PreVote useless) and `transfer_leader`
//! always fail (Home would wait out a lease to take over); both are carried here
//! (PRD home.md "전송").

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openraft::errors::{
    Fatal, NetworkError, RPCError, RaftError, ReplicationClosed, StreamingError, Timeout,
    Unreachable,
};
use openraft::network::{RPCOption, RPCTypes, RaftNetworkFactory, v2::RaftNetworkV2};
use openraft::raft::{
    AppendEntriesRequest, AppendError, AppendResult, ConflictHint, SnapshotResponse,
    TransferLeaderRequest, TransferLeaderResponse, VoteRequest, VoteResponse,
};
use openraft::type_config::TypeConfigExt;
use openraft::type_config::alias::{SnapshotMetaOf, SnapshotOf, VoteOf};
use openraft::vote::RaftLeaderId;
use openraft::{BasicNode, Snapshot, StorageError};
use serde::{Deserialize, Serialize};

use crate::state::{
    Command, ControlState, LineageId, MAX_SNAPSHOT_CHUNKS, MAX_SNAPSHOT_COMPRESSED_BYTES, Response,
    SNAPSHOT_CHUNK_BYTES, decode_snapshot,
};
use crate::types::{NodeId, Raft, SnapshotData, TypeConfig};

type C = TypeConfig;
type LogId = openraft::type_config::alias::LogIdOf<C>;

/// Maximum concurrent in-flight chunked snapshot transfers kept per receiver.
pub const MAX_CONCURRENT_SNAPSHOT_TRANSFERS: usize = 4;

/// Time after which an incomplete chunked snapshot transfer expires and is purged.
pub const SNAPSHOT_TRANSFER_TTL: Duration = Duration::from_secs(60);

/// Maximum leader redirects followed when forwarding a control proposal from a non-voter/follower.
pub const MAX_FORWARD_REDIRECTS: usize = 3;

/// Process-wide monotonic seed mixed with wall-clock nanoseconds so leader restarts never
/// collide on chunked snapshot `transfer_id` starting at 0.
static NEXT_TRANSFER_SEED: AtomicU64 = AtomicU64::new(1);

fn initial_transfer_id(from: NodeId) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    let seq = NEXT_TRANSFER_SEED.fetch_add(1, Ordering::Relaxed);
    let mut z = nanos.wrapping_add(seq.wrapping_mul(0x9e37_79b9_7f4a_7c15))
        ^ from.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    let mixed = z ^ (z >> 31);
    if mixed == 0 { 1 } else { mixed }
}

/// One request between cluster peers. JSON on the wire (`goat2-raft` frames).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "camelCase")]
pub enum RaftRpc {
    Append(AppendEntriesRequest<C>),
    Vote(VoteRequest<C>),
    PreVote(VoteRequest<C>),
    /// Single-frame snapshot retained for wire compatibility; new sends use [`Self::SnapshotChunk`].
    Snapshot {
        vote: VoteOf<C>,
        meta: SnapshotMetaOf<C>,
        #[serde(with = "hex_bytes")]
        data: Vec<u8>,
    },
    /// One chunk of a bounded, zstd-compressed binary snapshot transfer.
    SnapshotChunk {
        vote: VoteOf<C>,
        meta: SnapshotMetaOf<C>,
        transfer_id: u64,
        chunk_index: u32,
        total_chunks: u32,
        total_bytes: u64,
        #[serde(with = "b64_bytes")]
        data: Vec<u8>,
    },
    TransferLeader(TransferLeaderRequest<C>),
    /// Non-voter or follower forwards a command to be proposed on the leader.
    ControlPropose {
        from: NodeId,
        origin: LineageId,
        cmd: Command,
    },
    /// Non-voter watches control state changes since `since_index`.
    ControlWatch {
        from: NodeId,
        since_index: u64,
    },
}

/// Reply to a single [`RaftRpc::SnapshotChunk`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SnapshotChunkReply {
    /// Chunk accepted; waiting for remaining chunks before installing.
    Accepted {
        transfer_id: u64,
        received_chunks: u32,
    },
    /// Final chunk received, verified, and installed into the state machine.
    Installed(SnapshotResponse<C>),
    /// Chunk or reassembled snapshot was invalid or exceeded bounds.
    Rejected { reason: String },
}

/// Reply to [`RaftRpc::ControlPropose`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ControlProposeReply {
    Committed {
        index: u64,
        response: Response,
    },
    ForwardToLeader {
        leader_id: Option<NodeId>,
        leader_addr: Option<String>,
    },
    Rejected {
        reason: String,
    },
}

/// Reply to [`RaftRpc::ControlWatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlWatchReply {
    pub applied_index: u64,
    pub leader_id: Option<NodeId>,
    pub leader_addr: Option<String>,
    /// Bounded binary zstd snapshot bytes when `applied_index > since_index`, `None` when unchanged.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_b64_bytes"
    )]
    pub snapshot: Option<Vec<u8>>,
    /// Explicit server-side error (e.g. unauthorized caller or snapshot encoding failure).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Bytes as a lowercase hex string in JSON frames.
mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    const DIGITS: &[u8; 16] = b"0123456789abcdef";

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        let mut out = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            out.push(DIGITS[(b >> 4) as usize] as char);
            out.push(DIGITS[(b & 0xf) as usize] as char);
        }
        s.serialize_str(&out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        let nibble = |c: u8| match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            _ => Err(D::Error::custom("snapshot data is not lowercase hex")),
        };
        let text = text.as_bytes();
        if text.len() % 2 != 0 {
            return Err(D::Error::custom("snapshot data has an odd hex length"));
        }
        text.chunks(2)
            .map(|p| Ok(nibble(p[0])? << 4 | nibble(p[1])?))
            .collect()
    }

    #[cfg(test)]
    mod tests {
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct W(#[serde(with = "super")] Vec<u8>);

        #[test]
        fn round_trips_every_byte_as_two_hex_digits() {
            let all: Vec<u8> = (0..=255).collect();
            let json = serde_json::to_string(&W(all.clone())).expect("json");
            assert_eq!(json.len(), 2 + 512);
            assert_eq!(serde_json::from_str::<W>(&json).expect("back"), W(all));
            assert!(serde_json::from_str::<W>("\"0g\"").is_err());
            assert!(serde_json::from_str::<W>("\"abc\"").is_err());
        }
    }
}

/// Compact standard RFC 4648 base64 encoding for binary payloads inside JSON frames (~1.33x).
mod b64_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        let mut i = 0;
        while i + 3 <= bytes.len() {
            let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | bytes[i + 2] as u32;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push(TABLE[(n & 0x3f) as usize] as char);
            i += 3;
        }
        match bytes.len() - i {
            1 => {
                let n = (bytes[i] as u32) << 16;
                out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
                out.push('=');
                out.push('=');
            }
            2 => {
                let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
                out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
                out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
                out.push('=');
            }
            _ => {}
        }
        out
    }

    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    pub fn decode(text: &str) -> Result<Vec<u8>, &'static str> {
        let bytes = text.as_bytes();
        if !bytes.len().is_multiple_of(4) {
            return Err("base64 payload length is not a multiple of 4");
        }
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
        let chunks = bytes.len() / 4;
        for (idx, q) in bytes.chunks_exact(4).enumerate() {
            let last = idx + 1 == chunks;
            let a = val(q[0]).ok_or("invalid base64 character")?;
            let b = val(q[1]).ok_or("invalid base64 character")?;
            if q[2] == b'=' {
                if !last || q[3] != b'=' {
                    return Err("invalid base64 padding");
                }
                if (b & 0x0f) != 0 {
                    return Err("non-zero trailing base64 bits");
                }
                out.push((a << 2) | (b >> 4));
            } else if q[3] == b'=' {
                if !last {
                    return Err("invalid base64 padding");
                }
                let c = val(q[2]).ok_or("invalid base64 character")?;
                if (c & 0x03) != 0 {
                    return Err("non-zero trailing base64 bits");
                }
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            } else {
                let c = val(q[2]).ok_or("invalid base64 character")?;
                let d = val(q[3]).ok_or("invalid base64 character")?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
        Ok(out)
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        decode(&text).map_err(D::Error::custom)
    }

    #[cfg(test)]
    mod tests {
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct W(#[serde(with = "super")] Vec<u8>);

        #[test]
        fn round_trips_all_byte_values_and_padding_lengths() {
            for sample in [
                vec![],
                vec![0u8],
                vec![0u8, 255u8],
                vec![1u8, 2u8, 3u8],
                (0..=255u8).collect(),
            ] {
                let json = serde_json::to_string(&W(sample.clone())).expect("json");
                assert_eq!(serde_json::from_str::<W>(&json).expect("back"), W(sample));
            }
            assert!(serde_json::from_str::<W>("\"abc\"").is_err());
            assert!(serde_json::from_str::<W>("\"!!!!\"").is_err());
            assert!(serde_json::from_str::<W>("\"AA=A\"").is_err());
            assert!(serde_json::from_str::<W>("\"AB==\"").is_err());
        }
    }
}

/// Optional base64 bytes for JSON wire fields.
mod opt_b64_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(b) => s.serialize_some(&super::b64_bytes::encode(b)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        let opt = Option::<std::borrow::Cow<'de, str>>::deserialize(d)?;
        opt.map(|text| super::b64_bytes::decode(&text).map_err(D::Error::custom))
            .transpose()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "camelCase")]
pub enum RaftReply {
    Append(Result<AppendReply, RaftError<C>>),
    /// Answers both `vote` and `preVote`.
    Vote(Result<VoteResponse<C>, RaftError<C>>),
    Snapshot(Result<SnapshotResponse<C>, RaftError<C>>),
    SnapshotChunk(Result<SnapshotChunkReply, RaftError<C>>),
    TransferLeader(Result<TransferLeaderResponse<C>, RaftError<C>>),
    ControlPropose(ControlProposeReply),
    ControlWatch(ControlWatchReply),
}

/// [`AppendResult`] as data (openraft 0.10.1 `examples/utils/append_reply.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppendReply {
    Accepted(Option<LogId>),
    Conflict {
        log_id: LogId,
        hint: Option<Vec<LogId>>,
    },
    HigherVote(VoteOf<C>),
}

impl From<AppendResult<C>> for AppendReply {
    fn from(r: AppendResult<C>) -> Self {
        match r {
            Ok(id) => Self::Accepted(id),
            Err(AppendError::Conflict { log_id, hint }) => Self::Conflict {
                log_id,
                hint: hint.map(|h| h.log_ids),
            },
            Err(AppendError::HigherVote(v)) => Self::HigherVote(v),
        }
    }
}

impl From<AppendReply> for AppendResult<C> {
    fn from(r: AppendReply) -> Self {
        match r {
            AppendReply::Accepted(id) => Ok(id),
            AppendReply::Conflict { log_id, hint } => Err(AppendError::Conflict {
                log_id,
                hint: hint.map(ConflictHint::new),
            }),
            AppendReply::HigherVote(v) => Err(AppendError::HigherVote(v)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// No path to the peer now (offline, refused, no route); openraft backs off.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The path broke mid-request; openraft retries soon.
    #[error("network: {0}")]
    Network(String),
}

/// One request on the wire: the sender's lineage and the RPC. A peer of another lineage refuses
/// it (PRD home.md: after "새 Home" an old member sees the changed lineage and follows).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaftRequest {
    pub lineage: LineageId,
    pub rpc: RaftRpc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "camelCase")]
pub enum RaftResponse {
    Reply(RaftReply),
    /// Refused: the receiver belongs to lineage `current`.
    OtherLineage {
        current: LineageId,
    },
}

impl RaftRequest {
    /// The node this request says it comes from: the leader of an append, snapshot or hand-over,
    /// the candidate of a vote, or the caller of a control propose/watch RPC. Nothing in the
    /// request proves it, so the host compares it with the identity goat2-mesh verified for the
    /// line (the delivery's Pen node, mapped to its member id) and drops the line on a mismatch;
    /// otherwise one member could impersonate another.
    pub fn sender(&self) -> NodeId {
        match &self.rpc {
            RaftRpc::Append(r) => *r.vote.leader_id().node_id(),
            RaftRpc::Vote(r) | RaftRpc::PreVote(r) => *r.vote.leader_id().node_id(),
            RaftRpc::Snapshot { vote, .. } | RaftRpc::SnapshotChunk { vote, .. } => {
                *vote.leader_id().node_id()
            }
            RaftRpc::TransferLeader(r) => *r.from_leader().leader_id().node_id(),
            RaftRpc::ControlPropose { from, .. } | RaftRpc::ControlWatch { from, .. } => *from,
        }
    }
}

/// Moves one request to a peer and brings back its response. `addr` is the peer's machine id
/// (`BasicNode.addr`); the mesh resolves it to a Pen node and path.
pub trait ControlTransport: Send + Sync + 'static {
    fn call(
        &self,
        target: NodeId,
        addr: &str,
        request: RaftRequest,
    ) -> impl Future<Output = Result<RaftResponse, TransportError>> + Send;
}

/// Type-erased transport stored inside [`crate::ControlNode`] so forwarding and watch helpers
/// work without making [`crate::ControlNode`] generic over the transport.
pub(crate) trait DynTransport: Send + Sync + 'static {
    fn call_boxed<'a>(
        &'a self,
        target: NodeId,
        addr: &'a str,
        request: RaftRequest,
    ) -> Pin<Box<dyn Future<Output = Result<RaftResponse, TransportError>> + Send + 'a>>;
}

impl<T: ControlTransport> DynTransport for T {
    fn call_boxed<'a>(
        &'a self,
        target: NodeId,
        addr: &'a str,
        request: RaftRequest,
    ) -> Pin<Box<dyn Future<Output = Result<RaftResponse, TransportError>> + Send + 'a>> {
        Box::pin(self.call(target, addr, request))
    }
}

/// Bounded in-memory reassembly table for incoming [`RaftRpc::SnapshotChunk`] streams.
#[derive(Debug, Default)]
pub struct SnapshotReceiver {
    inner: Mutex<ReceiverInner>,
}

#[derive(Debug, Default)]
struct ReceiverInner {
    seq: u64,
    transfers: HashMap<(NodeId, u64), PendingTransfer>,
}

#[derive(Debug)]
struct PendingTransfer {
    vote: VoteOf<C>,
    meta: SnapshotMetaOf<C>,
    total_chunks: u32,
    total_bytes: u64,
    chunks: Vec<Option<Vec<u8>>>,
    received_chunks: u32,
    received_bytes: usize,
    last_touched: u64,
    updated_at: Instant,
}

pub(crate) enum ChunkIngest {
    Accepted {
        transfer_id: u64,
        received_chunks: u32,
    },
    Ready {
        vote: VoteOf<C>,
        meta: SnapshotMetaOf<C>,
        data: Vec<u8>,
    },
    Rejected(String),
}

impl SnapshotReceiver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of currently active incomplete snapshot transfers (bounded by
    /// [`MAX_CONCURRENT_SNAPSHOT_TRANSFERS`]).
    pub fn active_transfers(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .transfers
            .len()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_chunk(
        &self,
        vote: VoteOf<C>,
        meta: SnapshotMetaOf<C>,
        transfer_id: u64,
        chunk_index: u32,
        total_chunks: u32,
        total_bytes: u64,
        data: Vec<u8>,
    ) -> ChunkIngest {
        self.push_chunk_at(
            vote,
            meta,
            transfer_id,
            chunk_index,
            total_chunks,
            total_bytes,
            data,
            Instant::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_chunk_at(
        &self,
        vote: VoteOf<C>,
        meta: SnapshotMetaOf<C>,
        transfer_id: u64,
        chunk_index: u32,
        total_chunks: u32,
        total_bytes: u64,
        data: Vec<u8>,
        now: Instant,
    ) -> ChunkIngest {
        if total_bytes == 0 || total_bytes > MAX_SNAPSHOT_COMPRESSED_BYTES as u64 {
            return ChunkIngest::Rejected(format!(
                "snapshot total_bytes ({total_bytes}) out of bounds (1..={MAX_SNAPSHOT_COMPRESSED_BYTES})"
            ));
        }
        if total_chunks == 0 || total_chunks > MAX_SNAPSHOT_CHUNKS {
            return ChunkIngest::Rejected(format!(
                "snapshot total_chunks ({total_chunks}) out of bounds (1..={MAX_SNAPSHOT_CHUNKS})"
            ));
        }
        if chunk_index >= total_chunks {
            return ChunkIngest::Rejected(format!(
                "snapshot chunk_index ({chunk_index}) >= total_chunks ({total_chunks})"
            ));
        }
        if data.is_empty() || data.len() > SNAPSHOT_CHUNK_BYTES {
            return ChunkIngest::Rejected(format!(
                "snapshot chunk length ({}) out of bounds (1..={SNAPSHOT_CHUNK_BYTES})",
                data.len()
            ));
        }
        if total_bytes.div_ceil(SNAPSHOT_CHUNK_BYTES as u64) > u64::from(total_chunks) {
            return ChunkIngest::Rejected(
                "snapshot total_chunks too small for declared total_bytes".to_owned(),
            );
        }

        let sender = *vote.leader_id().node_id();
        let key = (sender, transfer_id);
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner
            .transfers
            .retain(|_, t| now.saturating_duration_since(t.updated_at) < SNAPSHOT_TRANSFER_TTL);
        inner.seq += 1;
        let touched = inner.seq;

        if let Some(existing) = inner.transfers.get(&key)
            && (existing.vote != vote
                || existing.meta != meta
                || existing.total_chunks != total_chunks
                || existing.total_bytes != total_bytes)
        {
            inner.transfers.remove(&key);
            return ChunkIngest::Rejected(
                "snapshot chunk metadata mismatch for active transfer".to_owned(),
            );
        }

        if !inner.transfers.contains_key(&key) {
            if inner.transfers.len() >= MAX_CONCURRENT_SNAPSHOT_TRANSFERS
                && let Some(evict_key) = inner
                    .transfers
                    .iter()
                    .min_by_key(|(_, t)| t.last_touched)
                    .map(|(k, _)| *k)
            {
                inner.transfers.remove(&evict_key);
            }
            inner.transfers.insert(
                key,
                PendingTransfer {
                    vote,
                    meta,
                    total_chunks,
                    total_bytes,
                    chunks: vec![None; total_chunks as usize],
                    received_chunks: 0,
                    received_bytes: 0,
                    last_touched: touched,
                    updated_at: now,
                },
            );
        }

        let entry = inner.transfers.get_mut(&key).expect("transfer inserted");
        entry.last_touched = touched;
        entry.updated_at = now;
        let idx = chunk_index as usize;
        if let Some(existing_chunk) = &entry.chunks[idx] {
            if existing_chunk != &data {
                inner.transfers.remove(&key);
                return ChunkIngest::Rejected(
                    "conflicting duplicate chunk for active transfer".to_owned(),
                );
            }
        } else {
            let next_bytes = entry.received_bytes.saturating_add(data.len());
            if next_bytes > entry.total_bytes as usize {
                inner.transfers.remove(&key);
                return ChunkIngest::Rejected(
                    "received snapshot bytes exceed declared total_bytes".to_owned(),
                );
            }
            entry.received_bytes = next_bytes;
            entry.received_chunks += 1;
            entry.chunks[idx] = Some(data);
        }

        if entry.received_chunks < entry.total_chunks {
            return ChunkIngest::Accepted {
                transfer_id,
                received_chunks: entry.received_chunks,
            };
        }

        let completed = inner.transfers.remove(&key).expect("transfer present");
        if completed.received_bytes != completed.total_bytes as usize {
            return ChunkIngest::Rejected(format!(
                "assembled snapshot size ({}) does not match declared total_bytes ({})",
                completed.received_bytes, completed.total_bytes
            ));
        }
        let mut assembled = Vec::with_capacity(completed.received_bytes);
        for chunk in completed.chunks {
            match chunk {
                Some(part) => assembled.extend_from_slice(&part),
                None => {
                    return ChunkIngest::Rejected(
                        "missing snapshot chunk during reassembly".to_owned(),
                    );
                }
            }
        }
        ChunkIngest::Ready {
            vote: completed.vote,
            meta: completed.meta,
            data: assembled,
        }
    }
}

/// Answers one Raft RPC using `receiver` to reassemble streamed [`RaftRpc::SnapshotChunk`] frames.
pub async fn serve(raft: &Raft, receiver: &SnapshotReceiver, rpc: RaftRpc) -> RaftReply {
    match rpc {
        RaftRpc::Append(req) => {
            RaftReply::Append(raft.append_entries(req).await.map(AppendReply::from))
        }
        RaftRpc::Vote(req) => RaftReply::Vote(raft.vote(req).await),
        RaftRpc::PreVote(req) => RaftReply::Vote(raft.pre_vote(req).await),
        RaftRpc::Snapshot { vote, meta, data } => {
            if data.len() > MAX_SNAPSHOT_COMPRESSED_BYTES {
                let err = io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "snapshot size ({}) exceeds limit ({MAX_SNAPSHOT_COMPRESSED_BYTES})",
                        data.len()
                    ),
                );
                return RaftReply::Snapshot(Err(RaftError::Fatal(Fatal::StorageError(
                    StorageError::read(C::err_from_error(&err)),
                ))));
            }
            // Pre-validate snapshot format and bounded decompression off the async worker pool
            // before touching the local Raft state machine so corrupt/oversized legacy snapshots
            // never crash or stall the receiver.
            let check_bytes = data.clone();
            let decoded = tokio::task::spawn_blocking(move || decode_snapshot(&check_bytes))
                .await
                .map_err(io::Error::other)
                .and_then(|res| res);
            if let Err(err) = decoded {
                return RaftReply::Snapshot(Err(RaftError::Fatal(Fatal::StorageError(
                    StorageError::read(C::err_from_error(&err)),
                ))));
            }
            let snapshot = Snapshot {
                meta,
                snapshot: SnapshotData::new(data),
            };
            RaftReply::Snapshot(
                raft.install_full_snapshot(vote, snapshot)
                    .await
                    .map_err(RaftError::Fatal),
            )
        }
        RaftRpc::SnapshotChunk {
            vote,
            meta,
            transfer_id,
            chunk_index,
            total_chunks,
            total_bytes,
            data,
        } => match receiver.push_chunk(
            vote,
            meta,
            transfer_id,
            chunk_index,
            total_chunks,
            total_bytes,
            data,
        ) {
            ChunkIngest::Accepted {
                transfer_id,
                received_chunks,
            } => RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Accepted {
                transfer_id,
                received_chunks,
            })),
            ChunkIngest::Rejected(reason) => {
                RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Rejected { reason }))
            }
            ChunkIngest::Ready { vote, meta, data } => {
                // Validate header, version, and bounded decompression off the async worker pool
                // BEFORE touching the local Raft engine so a corrupt or oversized snapshot from a
                // peer is cleanly rejected without triggering a fatal storage error on the receiver.
                let check_bytes = data.clone();
                let decoded = tokio::task::spawn_blocking(move || decode_snapshot(&check_bytes))
                    .await
                    .map_err(io::Error::other)
                    .and_then(|res| res);
                if let Err(err) = decoded {
                    return RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Rejected {
                        reason: err.to_string(),
                    }));
                }
                let snapshot = Snapshot {
                    meta,
                    snapshot: SnapshotData::new(data),
                };
                RaftReply::SnapshotChunk(
                    raft.install_full_snapshot(vote, snapshot)
                        .await
                        .map(SnapshotChunkReply::Installed)
                        .map_err(RaftError::Fatal),
                )
            }
        },
        RaftRpc::TransferLeader(req) => RaftReply::TransferLeader(
            raft.handle_transfer_leader(req)
                .await
                .map_err(RaftError::Fatal),
        ),
        RaftRpc::ControlPropose { .. } => {
            RaftReply::ControlPropose(ControlProposeReply::Rejected {
                reason: "control propose must be served by ControlNode::handle".to_owned(),
            })
        }
        RaftRpc::ControlWatch { .. } => RaftReply::ControlWatch(ControlWatchReply {
            applied_index: 0,
            leader_id: None,
            leader_addr: None,
            snapshot: None,
            error: Some("control watch must be served by ControlNode::handle".to_owned()),
        }),
    }
}

pub struct ControlNetworkFactory<T> {
    pub(crate) from: NodeId,
    pub(crate) lineage: LineageId,
    pub(crate) superseded: Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
    pub(crate) transport: Arc<T>,
    pub(crate) next_transfer_id: Arc<AtomicU64>,
}

impl<T> ControlNetworkFactory<T> {
    pub fn new(
        from: NodeId,
        lineage: LineageId,
        superseded: Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
        transport: Arc<T>,
    ) -> Self {
        Self {
            from,
            lineage,
            superseded,
            transport,
            next_transfer_id: Arc::new(AtomicU64::new(initial_transfer_id(from))),
        }
    }
}

impl<T: ControlTransport> RaftNetworkFactory<C> for ControlNetworkFactory<T> {
    type Network = ControlNetwork<T>;

    async fn new_client(&mut self, target: NodeId, node: &BasicNode) -> Self::Network {
        ControlNetwork {
            from: self.from,
            lineage: self.lineage.clone(),
            superseded: self.superseded.clone(),
            target,
            addr: node.addr.clone(),
            transport: self.transport.clone(),
            next_transfer_id: self.next_transfer_id.clone(),
        }
    }
}

pub struct ControlNetwork<T> {
    from: NodeId,
    lineage: LineageId,
    superseded: Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
    target: NodeId,
    addr: String,
    transport: Arc<T>,
    next_transfer_id: Arc<AtomicU64>,
}

impl<T: ControlTransport> ControlNetwork<T> {
    /// Sends with openraft's soft deadline; the transport does not need its own timer.
    async fn send(
        &self,
        action: RPCTypes,
        rpc: RaftRpc,
        ttl: Duration,
    ) -> Result<RaftReply, RPCError<C>> {
        let request = RaftRequest {
            lineage: self.lineage.clone(),
            rpc,
        };
        let call = self.transport.call(self.target, &self.addr, request);
        match tokio::time::timeout(ttl, call).await {
            Err(_) => Err(RPCError::Timeout(Timeout {
                action,
                id: self.from,
                target: self.target,
                timeout: ttl,
            })),
            Ok(Err(TransportError::Unreachable(m))) => {
                Err(RPCError::Unreachable(Unreachable::from_string(m)))
            }
            Ok(Err(TransportError::Network(m))) => {
                Err(RPCError::Network(NetworkError::from_string(m)))
            }
            Ok(Ok(RaftResponse::Reply(reply))) => Ok(reply),
            Ok(Ok(RaftResponse::OtherLineage { current })) => {
                if current > self.lineage {
                    mark_superseded(&self.superseded, &current);
                }
                Err(RPCError::Unreachable(Unreachable::from_string(format!(
                    "peer is on lineage {current:?}, this node on {:?}",
                    self.lineage
                ))))
            }
        }
    }
}

/// Records that a newer lineage exists (keeps the highest seen).
pub(crate) fn mark_superseded(
    tx: &tokio::sync::watch::Sender<Option<LineageId>>,
    lineage: &LineageId,
) {
    tx.send_if_modified(|seen| {
        let newer = seen.as_ref().is_none_or(|s| s < lineage);
        if newer {
            *seen = Some(lineage.clone());
        }
        newer
    });
}

fn mismatch(reply: &RaftReply) -> RPCError<C> {
    RPCError::Network(NetworkError::from_string(format!(
        "unexpected reply {reply:?}"
    )))
}

/// A peer that answers with an error is shutting down or not ready: treat it as unreachable
/// (openraft 0.10.1 `examples/network-v2-http/src/client.rs` does the same).
fn remote(e: RaftError<C>) -> RPCError<C> {
    RPCError::Unreachable(Unreachable::new(&e))
}

impl<T: ControlTransport> RaftNetworkV2<C> for ControlNetwork<T> {
    type SnapshotData = SnapshotData;

    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<C>,
        option: RPCOption,
    ) -> Result<AppendResult<C>, RPCError<C>> {
        match self
            .send(
                RPCTypes::AppendEntries,
                RaftRpc::Append(rpc),
                option.soft_ttl(),
            )
            .await?
        {
            RaftReply::Append(r) => r.map(Into::into).map_err(remote),
            other => Err(mismatch(&other)),
        }
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<C>,
        option: RPCOption,
    ) -> Result<VoteResponse<C>, RPCError<C>> {
        match self
            .send(RPCTypes::Vote, RaftRpc::Vote(rpc), option.soft_ttl())
            .await?
        {
            RaftReply::Vote(r) => r.map_err(remote),
            other => Err(mismatch(&other)),
        }
    }

    async fn pre_vote(
        &mut self,
        rpc: VoteRequest<C>,
        option: RPCOption,
    ) -> Result<VoteResponse<C>, RPCError<C>> {
        match self
            .send(RPCTypes::Vote, RaftRpc::PreVote(rpc), option.soft_ttl())
            .await?
        {
            RaftReply::Vote(r) => r.map_err(remote),
            other => Err(mismatch(&other)),
        }
    }

    async fn full_snapshot(
        &mut self,
        vote: VoteOf<C>,
        snapshot: SnapshotOf<C, SnapshotData>,
        cancel: impl Future<Output = ReplicationClosed> + Send + 'static,
        option: RPCOption,
    ) -> Result<SnapshotResponse<C>, StreamingError<C>> {
        let data = snapshot.snapshot.into_inner();
        if data.is_empty() || data.len() > MAX_SNAPSHOT_COMPRESSED_BYTES {
            return Err(StreamingError::Network(NetworkError::from_string(format!(
                "snapshot size ({} bytes) out of bounds (1..={MAX_SNAPSHOT_COMPRESSED_BYTES})",
                data.len()
            ))));
        }

        let transfer_id = self.next_transfer_id.fetch_add(1, Ordering::Relaxed) + 1;
        let total_bytes = data.len() as u64;
        let total_chunks = data.len().div_ceil(SNAPSHOT_CHUNK_BYTES) as u32;
        let deadline = tokio::time::Instant::now() + option.hard_ttl();
        tokio::pin!(cancel);

        for (idx, chunk) in data.chunks(SNAPSHOT_CHUNK_BYTES).enumerate() {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(StreamingError::Timeout(Timeout {
                    action: RPCTypes::InstallSnapshot,
                    id: self.from,
                    target: self.target,
                    timeout: option.hard_ttl(),
                }));
            }
            let rpc = RaftRpc::SnapshotChunk {
                vote,
                meta: snapshot.meta.clone(),
                transfer_id,
                chunk_index: idx as u32,
                total_chunks,
                total_bytes,
                data: chunk.to_vec(),
            };
            let send = self.send(RPCTypes::InstallSnapshot, rpc, remaining);
            let reply = tokio::select! {
                biased;
                closed = &mut cancel => return Err(StreamingError::Closed(closed)),
                reply = send => reply?,
            };
            match reply {
                RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Accepted { .. })) => {
                    if idx as u32 + 1 == total_chunks {
                        return Err(StreamingError::Network(NetworkError::from_string(
                            "peer accepted final snapshot chunk without installing".to_owned(),
                        )));
                    }
                }
                RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Installed(resp))) => {
                    return Ok(resp);
                }
                RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Rejected { reason })) => {
                    return Err(StreamingError::Network(NetworkError::from_string(format!(
                        "snapshot chunk rejected by peer: {reason}"
                    ))));
                }
                RaftReply::SnapshotChunk(Err(e)) => return Err(remote(e).into()),
                other => return Err(mismatch(&other).into()),
            }
        }

        Err(StreamingError::Network(NetworkError::from_string(
            "snapshot transfer finished without installation confirmation".to_owned(),
        )))
    }

    async fn transfer_leader(
        &mut self,
        req: TransferLeaderRequest<C>,
        option: RPCOption,
    ) -> Result<TransferLeaderResponse<C>, RPCError<C>> {
        match self
            .send(
                RPCTypes::TransferLeader,
                RaftRpc::TransferLeader(req),
                option.soft_ttl(),
            )
            .await?
        {
            RaftReply::TransferLeader(r) => r.map_err(remote),
            other => Err(mismatch(&other)),
        }
    }
}

/// Errors returned when forwarding a control proposal from a non-voter or follower.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForwardError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("peer is on lineage {current:?}, this node on {local:?}")]
    OtherLineage {
        local: LineageId,
        current: LineageId,
    },
    #[error("peer {peer} has no known leader")]
    NoLeader { peer: NodeId },
    #[error("leader redirect loop detected via node {peer}")]
    RedirectLoop { peer: NodeId },
    #[error("forward redirect limit ({max_hops}) exceeded")]
    TooManyRedirects { max_hops: usize },
    #[error("proposal rejected by peer: {reason}")]
    Rejected { reason: String },
    #[error("unexpected reply from peer")]
    UnexpectedReply,
}

/// Errors returned when watching control state from a peer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WatchError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("peer is on lineage {current:?}, this node on {local:?}")]
    OtherLineage {
        local: LineageId,
        current: LineageId,
    },
    #[error("watch rejected by peer: {reason}")]
    Rejected { reason: String },
    #[error("invalid snapshot from peer: {0}")]
    InvalidSnapshot(String),
    #[error("unexpected reply from peer")]
    UnexpectedReply,
}

/// Decoded result of a [`RaftRpc::ControlWatch`] poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchUpdate {
    pub applied_index: u64,
    pub leader_id: Option<NodeId>,
    pub leader_addr: Option<String>,
    /// Present only when `applied_index > since_index`.
    pub state: Option<ControlState>,
}

/// Shared forwarding helper used by both [`ControlClient`] and [`crate::ControlNode`].
#[allow(clippy::too_many_arguments)]
pub(crate) async fn forward_propose_via(
    transport: &dyn DynTransport,
    from: NodeId,
    lineage: &LineageId,
    superseded: Option<&tokio::sync::watch::Sender<Option<LineageId>>>,
    initial_peer: NodeId,
    initial_addr: &str,
    origin: LineageId,
    cmd: Command,
) -> Result<(u64, Response), ForwardError> {
    let mut target = initial_peer;
    let mut addr = initial_addr.to_owned();
    let mut visited = HashSet::new();

    for _hop in 0..=MAX_FORWARD_REDIRECTS {
        visited.insert(target);
        let req = RaftRequest {
            lineage: lineage.clone(),
            rpc: RaftRpc::ControlPropose {
                from,
                origin: origin.clone(),
                cmd: cmd.clone(),
            },
        };
        let resp = transport.call_boxed(target, &addr, req).await?;
        match resp {
            RaftResponse::OtherLineage { current } => {
                if let Some(tx) = superseded
                    && current > *lineage
                {
                    mark_superseded(tx, &current);
                }
                return Err(ForwardError::OtherLineage {
                    local: lineage.clone(),
                    current,
                });
            }
            RaftResponse::Reply(RaftReply::ControlPropose(reply)) => match reply {
                ControlProposeReply::Committed { index, response } => return Ok((index, response)),
                ControlProposeReply::Rejected { reason } => {
                    return Err(ForwardError::Rejected { reason });
                }
                ControlProposeReply::ForwardToLeader {
                    leader_id: Some(next_id),
                    leader_addr: Some(next_addr),
                } => {
                    if visited.contains(&next_id) {
                        return Err(ForwardError::RedirectLoop { peer: next_id });
                    }
                    target = next_id;
                    addr = next_addr;
                }
                ControlProposeReply::ForwardToLeader { .. } => {
                    return Err(ForwardError::NoLeader { peer: target });
                }
            },
            RaftResponse::Reply(_) => return Err(ForwardError::UnexpectedReply),
        }
    }

    Err(ForwardError::TooManyRedirects {
        max_hops: MAX_FORWARD_REDIRECTS,
    })
}

/// Shared watch helper used by both [`ControlClient`] and [`crate::ControlNode`].
pub(crate) async fn watch_peer_via(
    transport: &dyn DynTransport,
    from: NodeId,
    lineage: &LineageId,
    superseded: Option<&tokio::sync::watch::Sender<Option<LineageId>>>,
    peer_id: NodeId,
    peer_addr: &str,
    since_index: u64,
) -> Result<WatchUpdate, WatchError> {
    let req = RaftRequest {
        lineage: lineage.clone(),
        rpc: RaftRpc::ControlWatch { from, since_index },
    };
    let resp = transport.call_boxed(peer_id, peer_addr, req).await?;
    match resp {
        RaftResponse::OtherLineage { current } => {
            if let Some(tx) = superseded
                && current > *lineage
            {
                mark_superseded(tx, &current);
            }
            Err(WatchError::OtherLineage {
                local: lineage.clone(),
                current,
            })
        }
        RaftResponse::Reply(RaftReply::ControlWatch(reply)) => {
            if let Some(reason) = reply.error {
                return Err(WatchError::Rejected { reason });
            }
            let state = match reply.snapshot {
                Some(bytes) => Some(
                    decode_snapshot(&bytes)
                        .map_err(|e| WatchError::InvalidSnapshot(e.to_string()))?,
                ),
                None => None,
            };
            Ok(WatchUpdate {
                applied_index: reply.applied_index,
                leader_id: reply.leader_id,
                leader_addr: reply.leader_addr,
                state,
            })
        }
        RaftResponse::Reply(_) => Err(WatchError::UnexpectedReply),
    }
}

/// Client for non-voter machines (which do not run a local Raft voter) to forward control
/// proposals and watch compressed state updates from any peer in the cluster.
pub struct ControlClient<T> {
    from: NodeId,
    lineage: LineageId,
    transport: Arc<T>,
}

impl<T: ControlTransport> ControlClient<T> {
    pub fn new(from: NodeId, lineage: LineageId, transport: Arc<T>) -> Self {
        Self {
            from,
            lineage,
            transport,
        }
    }

    /// Proposes `cmd` via `peer_id` / `peer_addr`, following leader redirects up to
    /// [`MAX_FORWARD_REDIRECTS`] hops.
    pub async fn propose(
        &self,
        peer_id: NodeId,
        peer_addr: &str,
        cmd: Command,
    ) -> Result<(u64, Response), ForwardError> {
        self.propose_from(peer_id, peer_addr, self.lineage.clone(), cmd)
            .await
    }

    /// Like [`Self::propose`], explicitly naming the token `origin` lineage.
    pub async fn propose_from(
        &self,
        peer_id: NodeId,
        peer_addr: &str,
        origin: LineageId,
        cmd: Command,
    ) -> Result<(u64, Response), ForwardError> {
        forward_propose_via(
            self.transport.as_ref(),
            self.from,
            &self.lineage,
            None,
            peer_id,
            peer_addr,
            origin,
            cmd,
        )
        .await
    }

    /// Watches control state from `peer_id` / `peer_addr`, decoding a bounded compressed snapshot
    /// only when `applied_index > since_index`.
    pub async fn watch(
        &self,
        peer_id: NodeId,
        peer_addr: &str,
        since_index: u64,
    ) -> Result<WatchUpdate, WatchError> {
        watch_peer_via(
            self.transport.as_ref(),
            self.from,
            &self.lineage,
            None,
            peer_id,
            peer_addr,
            since_index,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::encode_snapshot;
    use openraft::Vote;

    fn dummy_meta() -> SnapshotMetaOf<C> {
        SnapshotMetaOf::<C>::default()
    }

    #[test]
    fn snapshot_receiver_reassembles_multi_chunk_transfer_and_cleans_up() {
        let receiver = SnapshotReceiver::new();
        let state = ControlState {
            home: Some("home".to_owned()),
            ..ControlState::default()
        };
        let encoded = encode_snapshot(&state);
        assert!(encoded.len() > 8);
        let mid = encoded.len() / 2;
        let vote = Vote::new(1, 1);
        let meta = dummy_meta();

        match receiver.push_chunk(
            vote,
            meta.clone(),
            42,
            0,
            2,
            encoded.len() as u64,
            encoded[..mid].to_vec(),
        ) {
            ChunkIngest::Accepted {
                transfer_id: 42,
                received_chunks: 1,
            } => {}
            _ => panic!("expected Accepted for chunk 0"),
        }
        assert_eq!(receiver.active_transfers(), 1);

        // Idempotent duplicate of chunk 0 is accepted without corrupting state.
        match receiver.push_chunk(
            vote,
            meta.clone(),
            42,
            0,
            2,
            encoded.len() as u64,
            encoded[..mid].to_vec(),
        ) {
            ChunkIngest::Accepted {
                transfer_id: 42,
                received_chunks: 1,
            } => {}
            _ => panic!("expected idempotent Accepted for duplicate chunk 0"),
        }

        match receiver.push_chunk(
            vote,
            meta,
            42,
            1,
            2,
            encoded.len() as u64,
            encoded[mid..].to_vec(),
        ) {
            ChunkIngest::Ready { data, .. } => {
                assert_eq!(data, encoded);
                assert_eq!(decode_snapshot(&data).expect("decode"), state);
            }
            _ => panic!("expected Ready for final chunk"),
        }
        assert_eq!(receiver.active_transfers(), 0);
    }

    #[test]
    fn snapshot_receiver_rejects_oversized_out_of_bounds_and_conflicting_chunks() {
        let receiver = SnapshotReceiver::new();
        let vote = Vote::new(1, 1);
        let meta = dummy_meta();

        // Exceeds MAX_SNAPSHOT_COMPRESSED_BYTES
        assert!(matches!(
            receiver.push_chunk(
                vote,
                meta.clone(),
                1,
                0,
                1,
                MAX_SNAPSHOT_COMPRESSED_BYTES as u64 + 1,
                vec![1, 2, 3],
            ),
            ChunkIngest::Rejected(_)
        ));
        // Exceeds MAX_SNAPSHOT_CHUNKS
        assert!(matches!(
            receiver.push_chunk(
                vote,
                meta.clone(),
                2,
                0,
                MAX_SNAPSHOT_CHUNKS + 1,
                10,
                vec![1, 2, 3],
            ),
            ChunkIngest::Rejected(_)
        ));
        // Out-of-bounds chunk_index
        assert!(matches!(
            receiver.push_chunk(vote, meta.clone(), 3, 2, 2, 10, vec![1, 2, 3]),
            ChunkIngest::Rejected(_)
        ));
        // Oversized chunk payload
        assert!(matches!(
            receiver.push_chunk(
                vote,
                meta.clone(),
                4,
                0,
                1,
                (SNAPSHOT_CHUNK_BYTES + 1) as u64,
                vec![0u8; SNAPSHOT_CHUNK_BYTES + 1],
            ),
            ChunkIngest::Rejected(_)
        ));
        // Conflicting duplicate chunk cleans up transfer
        assert!(matches!(
            receiver.push_chunk(vote, meta.clone(), 5, 0, 2, 6, vec![1, 2, 3]),
            ChunkIngest::Accepted { .. }
        ));
        assert!(matches!(
            receiver.push_chunk(vote, meta.clone(), 5, 0, 2, 6, vec![9, 9, 9]),
            ChunkIngest::Rejected(_)
        ));
        assert_eq!(receiver.active_transfers(), 0);
    }

    #[test]
    fn snapshot_receiver_evicts_oldest_when_concurrent_limit_reached() {
        let receiver = SnapshotReceiver::new();
        let vote = Vote::new(1, 1);
        let meta = dummy_meta();
        for tid in 1..=(MAX_CONCURRENT_SNAPSHOT_TRANSFERS as u64 + 2) {
            assert!(matches!(
                receiver.push_chunk(vote, meta.clone(), tid, 0, 2, 8, vec![1, 2, 3, 4]),
                ChunkIngest::Accepted { .. }
            ));
        }
        assert_eq!(
            receiver.active_transfers(),
            MAX_CONCURRENT_SNAPSHOT_TRANSFERS
        );
    }

    #[test]
    fn snapshot_receiver_expires_stale_partial_transfers_and_seeds_nonzero_transfer_ids() {
        let receiver = SnapshotReceiver::new();
        let vote = Vote::new(1, 1);
        let meta = dummy_meta();
        let t0 = Instant::now();
        assert!(matches!(
            receiver.push_chunk_at(vote, meta.clone(), 10, 0, 2, 8, vec![1, 2, 3, 4], t0),
            ChunkIngest::Accepted {
                transfer_id: 10,
                received_chunks: 1
            }
        ));
        assert_eq!(receiver.active_transfers(), 1);
        // 61 seconds later, transfer 10 is expired when another chunk arrives.
        let t1 = t0 + SNAPSHOT_TRANSFER_TTL + Duration::from_secs(1);
        assert!(matches!(
            receiver.push_chunk_at(vote, meta, 11, 0, 2, 8, vec![5, 6, 7, 8], t1),
            ChunkIngest::Accepted {
                transfer_id: 11,
                received_chunks: 1
            }
        ));
        assert_eq!(receiver.active_transfers(), 1);

        let a = initial_transfer_id(1);
        let b = initial_transfer_id(1);
        assert_ne!(a, 0);
        assert_ne!(b, 0);
        assert_ne!(a, b);
    }
}
