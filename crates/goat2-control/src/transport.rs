//! The control record's network seam.
//!
//! openraft talks to peers through [`RaftNetworkV2`]; this module implements it once, over a
//! small [`ControlTransport`] that only moves [`RaftRpc`] / [`RaftReply`] messages. The host backs
//! the transport with goat2-mesh (the Pen service stream `goat2.raft`, PRD home.md "전송");
//! tests back it with turmoil. The receiving side hands each request to [`serve`].
//!
//! openraft's defaults would make `pre_vote` always grant (PreVote useless) and `transfer_leader`
//! always fail (Home would wait out a lease to take over); both are carried here
//! (PRD home.md "전송").

use std::future::Future;
use std::time::Duration;

use openraft::errors::{
    NetworkError, RPCError, RaftError, ReplicationClosed, StreamingError, Timeout, Unreachable,
};
use openraft::network::{RPCOption, RPCTypes, RaftNetworkFactory, v2::RaftNetworkV2};
use openraft::raft::{
    AppendEntriesRequest, AppendError, AppendResult, ConflictHint, SnapshotResponse,
    TransferLeaderRequest, TransferLeaderResponse, VoteRequest, VoteResponse,
};
use openraft::type_config::alias::{SnapshotMetaOf, SnapshotOf, VoteOf};
use openraft::{BasicNode, Snapshot};
use serde::{Deserialize, Serialize};

use crate::state::LineageId;
use crate::types::{NodeId, Raft, SnapshotData, TypeConfig};

type C = TypeConfig;
type LogId = openraft::type_config::alias::LogIdOf<C>;

/// One request between voters. JSON on the wire (`goat2.raft` frames).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "camelCase")]
pub enum RaftRpc {
    Append(AppendEntriesRequest<C>),
    Vote(VoteRequest<C>),
    PreVote(VoteRequest<C>),
    Snapshot {
        vote: VoteOf<C>,
        meta: SnapshotMetaOf<C>,
        /// Hex on the wire: a JSON number array would be ~3.6 bytes per byte, hex is 2.
        #[serde(with = "hex_bytes")]
        data: Vec<u8>,
    },
    TransferLeader(TransferLeaderRequest<C>),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "camelCase")]
pub enum RaftReply {
    Append(Result<AppendReply, RaftError<C>>),
    /// Answers both `vote` and `preVote`.
    Vote(Result<VoteResponse<C>, RaftError<C>>),
    Snapshot(Result<SnapshotResponse<C>, RaftError<C>>),
    TransferLeader(Result<TransferLeaderResponse<C>, RaftError<C>>),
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
    /// the candidate of a vote. Nothing in the request proves it, so the host compares it with
    /// the identity goat2-mesh verified for the line (the delivery's Pen node, mapped to its
    /// voter id) and drops the line on a mismatch; otherwise one member could vote or append as
    /// another.
    pub fn sender(&self) -> NodeId {
        use openraft::vote::RaftLeaderId;
        let vote = match &self.rpc {
            RaftRpc::Append(r) => &r.vote,
            RaftRpc::Vote(r) | RaftRpc::PreVote(r) => &r.vote,
            RaftRpc::Snapshot { vote, .. } => vote,
            RaftRpc::TransferLeader(r) => r.from_leader(),
        };
        *vote.leader_id().node_id()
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

/// Answers one request from a peer on this node's [`Raft`].
pub async fn serve(raft: &Raft, rpc: RaftRpc) -> RaftReply {
    match rpc {
        RaftRpc::Append(req) => {
            RaftReply::Append(raft.append_entries(req).await.map(AppendReply::from))
        }
        RaftRpc::Vote(req) => RaftReply::Vote(raft.vote(req).await),
        RaftRpc::PreVote(req) => RaftReply::Vote(raft.pre_vote(req).await),
        RaftRpc::Snapshot { vote, meta, data } => {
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
        RaftRpc::TransferLeader(req) => RaftReply::TransferLeader(
            raft.handle_transfer_leader(req)
                .await
                .map_err(RaftError::Fatal),
        ),
    }
}

pub struct ControlNetworkFactory<T> {
    pub(crate) from: NodeId,
    pub(crate) lineage: LineageId,
    pub(crate) superseded: std::sync::Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
    pub(crate) transport: std::sync::Arc<T>,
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
        }
    }
}

pub struct ControlNetwork<T> {
    from: NodeId,
    lineage: LineageId,
    superseded: std::sync::Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
    target: NodeId,
    addr: String,
    transport: std::sync::Arc<T>,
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
        let rpc = RaftRpc::Snapshot {
            vote,
            meta: snapshot.meta,
            data: snapshot.snapshot.into_inner(),
        };
        let send = self.send(RPCTypes::InstallSnapshot, rpc, option.hard_ttl());
        tokio::select! {
            closed = cancel => Err(StreamingError::Closed(closed)),
            reply = send => match reply? {
                RaftReply::Snapshot(r) => r.map_err(|e| remote(e).into()),
                other => Err(mismatch(&other).into()),
            },
        }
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
