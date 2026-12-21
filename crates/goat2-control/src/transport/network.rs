use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use openraft::BasicNode;
use openraft::errors::{
    NetworkError, RPCError, RaftError, ReplicationClosed, StreamingError, Timeout, Unreachable,
};
use openraft::network::{Backoff, RPCOption, RPCTypes, RaftNetworkFactory, v2::RaftNetworkV2};
use openraft::raft::{
    AppendEntriesRequest, AppendResult, SnapshotResponse, TransferLeaderRequest,
    TransferLeaderResponse, VoteRequest, VoteResponse,
};
use openraft::type_config::alias::{SnapshotOf, VoteOf};

use super::{
    C, ControlTransport, RaftReply, RaftRequest, RaftResponse, RaftRpc, SnapshotChunkReply,
    TransportError, initial_transfer_id,
};
use crate::state::{LineageId, MAX_SNAPSHOT_COMPRESSED_BYTES, SNAPSHOT_CHUNK_BYTES};
use crate::types::{NodeId, SnapshotData};

pub struct ControlNetworkFactory<T> {
    pub(crate) from: NodeId,
    pub(crate) lineage: LineageId,
    pub(crate) superseded: Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
    pub(crate) transport: Arc<T>,
    pub(crate) next_transfer_id: Arc<AtomicU64>,
    pub(crate) backoff_cap: Option<Duration>,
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
            backoff_cap: None,
        }
    }

    /// Back off replication to a peer that keeps failing exponentially, from openraft's 200 ms up
    /// to `cap`, instead of retrying every 200 ms. An unreachable peer was dialed and logged about
    /// five times a second (devlog 2026-12-21-host-cpu-autohub-livelock). Heartbeats are not
    /// affected, so a returning follower keeps its leader; it catches up within `cap`.
    pub fn with_replication_backoff_cap(mut self, cap: Duration) -> Self {
        self.backoff_cap = Some(cap);
        self
    }
}

/// openraft 0.10.1's default replication backoff (`Config::backoff`), the first step here.
pub(crate) const FIRST_REPLICATION_BACKOFF: Duration = Duration::from_millis(200);

/// 200 ms, 400 ms, 800 ms, ... capped at `cap`.
pub(crate) fn replication_backoff(
    cap: Duration,
) -> impl Iterator<Item = Duration> + Send + 'static {
    std::iter::successors(Some(FIRST_REPLICATION_BACKOFF.min(cap)), move |delay| {
        Some(delay.saturating_mul(2).min(cap))
    })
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
            backoff_cap: self.backoff_cap,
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
    backoff_cap: Option<Duration>,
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
            Ok(Ok(RaftResponse::Unauthorized)) => Err(RPCError::Unreachable(
                Unreachable::from_string("unauthorized Raft sender".to_owned()),
            )),
            Ok(Ok(RaftResponse::Reply(reply))) => Ok(reply),
            Ok(Ok(RaftResponse::OtherLineage { current })) => {
                if self.lineage.is_auto() {
                    return Err(RPCError::Unreachable(Unreachable::from_string(
                        "auto lineage mismatch".to_owned(),
                    )));
                }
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

    fn backoff(&self) -> Option<Backoff> {
        self.backoff_cap
            .map(|cap| Backoff::new(replication_backoff(cap)))
    }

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
