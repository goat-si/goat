//! The control record's network seam.
//!
//! openraft talks to peers through [`openraft::network::v2::RaftNetworkV2`]; this module implements it once, over a
//! small [`ControlTransport`] that only moves [`RaftRpc`] / [`RaftReply`] messages. The host backs
//! the transport with goat2-mesh (the Pen service stream `goat2.raft`, PRD home.md "전송");
//! tests back it with turmoil. The receiving side hands each request to [`serve`] (or
//! [`crate::ControlNode::handle`], which maintains chunked snapshot reassembly and serves
//! non-voter control forwarding / watch RPCs).
//!
//! openraft's defaults would make `pre_vote` always grant (PreVote useless) and `transfer_leader`
//! always fail (Home would wait out a lease to take over); both are carried here
//! (PRD home.md "전송").

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openraft::errors::{Fatal, RaftError};
use openraft::raft::{
    AppendEntriesRequest, AppendError, AppendResult, ConflictHint, SnapshotResponse,
    TransferLeaderRequest, TransferLeaderResponse, VoteRequest, VoteResponse,
};
use openraft::type_config::TypeConfigExt;
use openraft::type_config::alias::{SnapshotMetaOf, VoteOf};
use openraft::vote::RaftLeaderId;
use openraft::{Snapshot, StorageError};
use serde::{Deserialize, Serialize};

use crate::state::{
    Command, LineageId, MAX_SNAPSHOT_CHUNKS, MAX_SNAPSHOT_COMPRESSED_BYTES, Response,
    SNAPSHOT_CHUNK_BYTES, decode_snapshot,
};
use crate::types::{NodeId, Raft, SnapshotData, TypeConfig};

/// Compact standard RFC 4648 base64 encoding for binary payloads inside JSON frames (~1.33x).
mod b64_bytes;
mod client;
/// Bytes as a lowercase hex string in JSON frames.
mod hex_bytes;
mod network;
/// Optional base64 bytes for JSON wire fields.
mod opt_b64_bytes;

pub use client::{ControlClient, ForwardError, WatchError, WatchUpdate};
pub(crate) use client::{forward_propose_via, watch_peer_via};
pub(crate) use network::mark_superseded;
pub use network::{ControlNetwork, ControlNetworkFactory};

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
    /// Auto records only. The sender is not permitted to originate this RPC.
    Unauthorized,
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

    /// The members of the effective configuration changed. A transport that paces its dials
    /// forgets what it held against them and lets go of machines that left.
    fn set_peers(&self, _roles: &PeerRoles) {}

    /// The machine may answer again (it called us, came online, or its route changed): the next
    /// call to it dials without waiting. Open lines stay.
    fn retry_now(&self, _target: NodeId) {}
}

/// Who votes and who only learns, from this node's effective configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerRoles {
    /// Every voter. During a joint change, those of both sets.
    pub voters: BTreeSet<NodeId>,
    pub learners: BTreeSet<NodeId>,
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

    fn peers_changed(&self, roles: &PeerRoles);

    fn peer_returned(&self, target: NodeId);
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

    fn peers_changed(&self, roles: &PeerRoles) {
        self.set_peers(roles);
    }

    fn peer_returned(&self, target: NodeId) {
        self.retry_now(target);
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

        if !inner.transfers.contains_key(&key)
            && inner.transfers.len() >= MAX_CONCURRENT_SNAPSHOT_TRANSFERS
            && let Some(evict_key) = inner
                .transfers
                .iter()
                .min_by_key(|(_, t)| t.last_touched)
                .map(|(k, _)| *k)
        {
            inner.transfers.remove(&evict_key);
        }

        let entry = inner
            .transfers
            .entry(key)
            .or_insert_with(|| PendingTransfer {
                vote,
                meta,
                total_chunks,
                total_bytes,
                chunks: vec![None; total_chunks as usize],
                received_chunks: 0,
                received_bytes: 0,
                last_touched: touched,
                updated_at: now,
            });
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

        let Some(completed) = inner.transfers.remove(&key) else {
            return ChunkIngest::Rejected(
                "snapshot transfer disappeared during assembly".to_owned(),
            );
        };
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
    serve_bound(raft, receiver, rpc, None).await
}

async fn check_snapshot(data: Vec<u8>, lineage: Option<&LineageId>) -> io::Result<()> {
    let state = tokio::task::spawn_blocking(move || decode_snapshot(&data))
        .await
        .map_err(io::Error::other)??;
    if lineage.is_some_and(|l| l.is_auto() && *l != state.lineage) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "auto snapshot lineage mismatch",
        ));
    }
    Ok(())
}

pub(crate) async fn serve_bound(
    raft: &Raft,
    receiver: &SnapshotReceiver,
    rpc: RaftRpc,
    lineage: Option<&LineageId>,
) -> RaftReply {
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
            if let Err(err) = check_snapshot(data.clone(), lineage).await {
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
                if let Err(err) = check_snapshot(data.clone(), lineage).await {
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

#[cfg(test)]
mod tests;
