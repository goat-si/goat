//! Authenticated automatic Raft preface (`bind_auto`), route-invalidated `ClusterDialer`, and
//! `ClusterTransport` with policy-denial parking.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

use goat2_control::wire::{LocalRefusal, PeerReport, PeerReportKind};
use goat2_control::{ControlTimings, ControlTransport, NodeId};
use tokio::io::{AsyncRead, AsyncWrite};

use super::BoxedRaftStream;
use super::swappable::{
    DENIED_INITIAL_BACKOFF, DENIED_MAX_BACKOFF, RouteWatch, SwappableRaftDialer,
};

/// Auto streams start with a fixed-size, versioned preface in each direction.
/// Pen authenticates the channel. Both ends must agree on the cluster and on
/// both Raft IDs before the first request or reply can use that channel.
pub(in crate::control_plane) async fn bind_auto<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    lineage: &goat2_control::state::LineageId,
    local: NodeId,
    remote: NodeId,
    initiator: bool,
) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let cluster = uuid::Uuid::parse_str(&lineage.id).map_err(io::Error::other)?;
    let preface = |from: NodeId, to: NodeId| {
        let mut bytes = [0u8; 48];
        bytes[..8].copy_from_slice(b"GOAT2RA1");
        bytes[8..24].copy_from_slice(cluster.as_bytes());
        bytes[24..32].copy_from_slice(&lineage.n.to_be_bytes());
        bytes[32..40].copy_from_slice(&from.to_be_bytes());
        bytes[40..].copy_from_slice(&to.to_be_bytes());
        bytes
    };
    tokio::time::timeout(goat2_control::wire::DEFAULT_STALL, async {
        let ours = preface(local, remote);
        if initiator {
            stream.write_all(&ours).await?;
            stream.flush().await?;
        }
        let mut theirs = [0u8; 48];
        stream.read_exact(&mut theirs).await?;
        if theirs != preface(remote, local) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "wrong Raft stream identity",
            ));
        }
        if !initiator {
            stream.write_all(&ours).await?;
            stream.flush().await?;
        }
        Ok(())
    })
    .await?
}

type AutoIdentity = (NodeId, goat2_control::state::LineageId);

struct ClusterDialer {
    inner: SwappableRaftDialer,
    identity: Option<AutoIdentity>,
}

impl goat2_control::wire::Dialer for ClusterDialer {
    type Stream = BoxedRaftStream;
    async fn dial(&self, target: NodeId, addr: &str) -> io::Result<Self::Stream> {
        let mut invalidated = self
            .inner
            .route_watch(self.identity.as_ref().map(|_| addr))?;
        let connect = async {
            let mut stream = self.inner.dial(target, addr).await?;
            if let Some((id, lineage)) = &self.identity {
                bind_auto(&mut stream, lineage, *id, target, true).await?;
            }
            io::Result::Ok(stream)
        };
        let mut stream = tokio::select! {
            biased;
            _ = invalidated.invalidated() => {
                return Err(LocalRefusal::error(io::ErrorKind::ConnectionAborted, "Raft route changed"));
            }
            stream = connect => stream?,
        };
        if self.identity.is_some() {
            // Dropping the bridge also drops the wire client's outstanding
            // request IDs. Its next call opens a newly authenticated line.
            let (local, mut remote) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                tokio::select! {
                    biased;
                    _ = invalidated.invalidated() => {}
                    _ = tokio::io::copy_bidirectional(&mut remote, &mut stream) => {}
                }
            });
            return Ok(Box::pin(local) as BoxedRaftStream);
        }
        Ok(stream)
    }
}

struct DeniedRoute {
    addr: String,
    why: Arc<str>,
    watch: RouteWatch,
    retry_after: tokio::time::Instant,
    backoff: std::time::Duration,
}

pub(in crate::control_plane) struct ClusterTransport {
    routes: SwappableRaftDialer,
    inner: goat2_control::wire::StreamTransport<ClusterDialer>,
    identity: Option<AutoIdentity>,
    /// The route of the last call to each peer.
    seen: Mutex<HashMap<NodeId, RouteWatch>>,
    /// Peers currently parked after `PermissionDenied` until a policy/binding/route watch fires
    /// or the capped recheck backoff expires.
    denied: Mutex<HashMap<NodeId, DeniedRoute>>,
}

impl ClusterTransport {
    pub(in crate::control_plane) fn new(
        inner: SwappableRaftDialer,
        identity: Option<AutoIdentity>,
        timings: ControlTimings,
    ) -> Self {
        let dialer = ClusterDialer {
            inner: inner.clone(),
            identity: identity.clone(),
        };
        Self {
            routes: inner,
            inner: goat2_control::wire::StreamTransport::gated(dialer, timings, log_peer),
            identity,
            seen: Mutex::default(),
            denied: Mutex::default(),
        }
    }

    /// The route a call takes now. A peer whose route is another one than at the last call is
    /// dialled without waiting. Returns `Some(RouteWatch)` only when an automatic identity guard
    /// needs to race route invalidation during the RPC.
    fn route(
        &self,
        target: NodeId,
        addr: &str,
    ) -> Result<Option<RouteWatch>, (io::Error, Option<RouteWatch>)> {
        let machine = self.identity.as_ref().map(|_| addr);
        let now = self.routes.route_watch_for_call(machine)?;
        let guard = self.identity.is_some().then(|| now.clone());
        let last = self
            .seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(target, now);
        if last.is_some_and(|last| last.is_invalidated()) {
            self.inner.retry_now(target);
        }
        Ok(guard)
    }
}

/// The one place that says a control peer does not answer: the host's log leaves out openraft's
/// line for every failed call (goat2-host src/logging.rs).
fn log_peer(report: PeerReport) {
    let PeerReport {
        target: node_id,
        addr: machine,
        kind,
        silent_for,
        failed_calls,
        unreported_outages,
        error,
    } = report;
    let silent_s = silent_for.as_secs();
    match kind {
        PeerReportKind::Unreachable => tracing::warn!(
            node_id, %machine, %error, silent_s, unreported_outages,
            "control peer unreachable; next report in 5 minutes"
        ),
        PeerReportKind::StillUnreachable => tracing::warn!(
            node_id, %machine, %error, silent_s, failed_calls,
            "control peer still unreachable"
        ),
        PeerReportKind::Recovered => tracing::warn!(
            node_id, %machine, silent_s, failed_calls,
            "control peer answers again"
        ),
        PeerReportKind::NotReplicating | PeerReportKind::StillNotReplicating => tracing::warn!(
            node_id, %machine, %error, silent_s, failed_calls, unreported_outages,
            "control peer answers but takes no entries"
        ),
        PeerReportKind::ReplicatingAgain => tracing::warn!(
            node_id, %machine, silent_s, failed_calls,
            "control peer takes entries again"
        ),
    }
}

impl ControlTransport for ClusterTransport {
    async fn call(
        &self,
        target: NodeId,
        addr: &str,
        request: goat2_control::RaftRequest,
    ) -> Result<goat2_control::RaftResponse, goat2_control::TransportError> {
        if let Some((id, lineage)) = &self.identity
            && (*id == target
                || target == 0
                || request.sender() != *id
                || &request.lineage != lineage)
        {
            return Err(goat2_control::TransportError::Unreachable(
                "invalid automatic Raft route".into(),
            ));
        }
        let (parked, wake_gate) = {
            let mut denied = self.denied.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = denied.get(&target) {
                let same_addr = entry.addr == addr;
                let invalidated = entry.watch.is_invalidated();
                let due = tokio::time::Instant::now() >= entry.retry_after;
                if same_addr && !invalidated && !due {
                    (Some(Arc::clone(&entry.why)), false)
                } else {
                    let wake = invalidated || !same_addr;
                    if wake {
                        denied.remove(&target);
                    }
                    (None, wake)
                }
            } else {
                (None, false)
            }
        };
        if wake_gate {
            self.inner.retry_now(target);
        }
        if let Some(why) = parked {
            return Err(goat2_control::TransportError::Unreachable(why.to_string()));
        }
        let guard = match self.route(target, addr) {
            Ok(guard) => {
                if self
                    .denied
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&target)
                    .is_some()
                {
                    self.inner.retry_now(target);
                    tracing::info!(
                        node_id = target,
                        machine = %addr,
                        "control peer authorized again"
                    );
                }
                guard
            }
            Err((e, denied_watch)) if e.kind() == io::ErrorKind::PermissionDenied => {
                let why_str = e.to_string();
                self.seen
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&target);
                if let Some(watch) = denied_watch {
                    let now = tokio::time::Instant::now();
                    let why_arc: Arc<str> = Arc::from(why_str.as_str());
                    let (first_denial, backoff) = {
                        let mut denied = self.denied.lock().unwrap_or_else(|p| p.into_inner());
                        match denied.get_mut(&target) {
                            Some(existing) if existing.addr == addr => {
                                let next =
                                    existing.backoff.saturating_mul(2).min(DENIED_MAX_BACKOFF);
                                if existing.why.as_ref() != why_arc.as_ref() {
                                    existing.why = why_arc;
                                }
                                existing.watch = watch;
                                existing.backoff = next;
                                existing.retry_after = now + next;
                                (false, next)
                            }
                            _ => {
                                let next = DENIED_INITIAL_BACKOFF;
                                denied.insert(
                                    target,
                                    DeniedRoute {
                                        addr: addr.to_owned(),
                                        why: why_arc,
                                        watch,
                                        retry_after: now + next,
                                        backoff: next,
                                    },
                                );
                                (true, next)
                            }
                        }
                    };
                    if first_denial {
                        tracing::warn!(
                            node_id = target,
                            machine = %addr,
                            error = %why_str,
                            recheck_s = backoff.as_secs(),
                            "control peer not authorized; parking retries until policy changes"
                        );
                    }
                }
                return Err(goat2_control::TransportError::Unreachable(why_str));
            }
            Err((e, _)) => {
                let why = e.to_string();
                self.inner.note_refused(target, addr, &request.rpc, &why);
                return Err(goat2_control::TransportError::Unreachable(why));
            }
        };
        let Some(mut guard) = guard else {
            return self.inner.call(target, addr, request).await;
        };
        let response = tokio::select! {
            biased;
            _ = guard.invalidated() => return Err(goat2_control::TransportError::Network("Raft route changed".into())),
            response = self.inner.call(target, addr, request) => response?,
        };
        if matches!(response, goat2_control::RaftResponse::OtherLineage { .. }) {
            return Err(goat2_control::TransportError::Network(
                "automatic Raft lineage mismatch".into(),
            ));
        }
        Ok(response)
    }

    fn set_peers(&self, roles: &goat2_control::PeerRoles) {
        self.seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|id, _| roles.voters.contains(id) || roles.learners.contains(id));
        self.denied
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|id, _| roles.voters.contains(id) || roles.learners.contains(id));
        self.inner.set_peers(roles);
    }

    fn retry_now(&self, target: NodeId) {
        self.denied
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&target);
        self.inner.retry_now(target);
    }
}
