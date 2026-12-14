use std::collections::HashSet;
use std::sync::Arc;

use super::{
    ControlProposeReply, ControlTransport, DynTransport, MAX_FORWARD_REDIRECTS, RaftReply,
    RaftRequest, RaftResponse, RaftRpc, TransportError, mark_superseded,
};
use crate::state::{Command, ControlState, LineageId, Response, decode_snapshot};
use crate::types::NodeId;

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
#[allow(clippy::too_many_arguments)] // reason: forwarding preserves the caller and lineage context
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
            RaftResponse::Unauthorized => {
                return Err(TransportError::Unreachable("unauthorized".into()).into());
            }
            RaftResponse::OtherLineage { .. } if lineage.is_auto() => {
                return Err(TransportError::Unreachable("auto lineage mismatch".into()).into());
            }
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
        RaftResponse::Unauthorized => {
            Err(TransportError::Unreachable("unauthorized".into()).into())
        }
        RaftResponse::OtherLineage { .. } if lineage.is_auto() => {
            Err(TransportError::Unreachable("auto lineage mismatch".into()).into())
        }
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
            if lineage.is_auto() && state.as_ref().is_some_and(|s| &s.lineage != lineage) {
                return Err(WatchError::InvalidSnapshot(
                    "auto lineage mismatch".to_owned(),
                ));
            }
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
