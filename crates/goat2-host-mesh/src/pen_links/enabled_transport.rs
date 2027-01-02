//! The transport a resolved peer carries (`PenLinks::resolve_peer`). A resolved peer may be retained by callers, so
//! both future opens and already-open outbound streams are fenced against disable, forget, membership replacement and
//! session stop. Every open keeps what the inner transport learned about the stream's path (P15-9).

use super::*;

/// What one fenced open yields besides the stream: nothing, the path watch, or a confirmed direct path.
type Fenced<T> = Pin<Box<dyn Future<Output = Result<(PeerIo, T), LinkError>> + Send>>;
type Opener<T> = fn(&dyn PeerTransport, ServiceTarget) -> Fenced<T>;

pub(super) struct EnabledPeerTransport {
    pub(super) links: Weak<PenLinks>,
    pub(super) inner: Arc<dyn PeerTransport>,
    pub(super) device: String,
    pub(super) node: String,
    pub(super) member_gen: u64,
}

impl EnabledPeerTransport {
    /// Opens with `opener` only while the member is still this incarnation (nothing is dialed otherwise), and bridges
    /// the stream so it ends when the member stops being one.
    fn fenced<T: Send + 'static>(&self, target: ServiceTarget, opener: Opener<T>) -> Fenced<T> {
        let weak = self.links.clone();
        let inner = self.inner.clone();
        let device = self.device.clone();
        let node = self.node.clone();
        let generation = self.member_gen;
        Box::pin(async move {
            let links = weak.upgrade().ok_or(LinkError::Refused)?;
            let mut changed = links.state_tx.subscribe();
            if target.node_id != node || !links.is_valid_rpc_incarnation(&node, &device, generation)
            {
                return Err(LinkError::Refused);
            }
            let opening = opener(&*inner, target);
            tokio::pin!(opening);
            let (mut stream, learned) = loop {
                tokio::select! {
                    result = &mut opening => break result?,
                    result = changed.changed() => if result.is_err() || !links.is_valid_rpc_incarnation(&node, &device, generation) { return Err(LinkError::Refused); },
                }
            };
            if !links.is_valid_rpc_incarnation(&node, &device, generation) {
                return Err(LinkError::Refused);
            }
            let (client, mut bridge) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let copy = tokio::io::copy_bidirectional(&mut bridge, &mut stream);
                tokio::pin!(copy);
                loop {
                    tokio::select! {
                        _ = &mut copy => break,
                        result = changed.changed() => if result.is_err() || !links.is_valid_rpc_incarnation(&node, &device, generation) { break; },
                    }
                }
            });
            Ok((Box::pin(client) as PeerIo, learned))
        })
    }
}

impl PeerTransport for EnabledPeerTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let open = self.fenced(target, |inner, target| {
            let open = inner.open(target);
            Box::pin(async move { open.await.map(|io| (io, ())) })
        });
        Box::pin(async move { open.await.map(|(io, ())| io) })
    }

    fn open_with_path(&self, target: ServiceTarget) -> PathTransportFuture {
        self.fenced(target, |inner, target| inner.open_with_path(target))
    }

    fn open_direct(&self, target: ServiceTarget) -> DirectTransportFuture {
        let open = self.fenced(target, |inner, target| {
            let open = inner.open_direct(target);
            Box::pin(async move { open.await.ok_or(LinkError::Unreachable) })
        });
        Box::pin(async move { open.await.ok() })
    }

    fn open_direct_diagnosed(&self, target: ServiceTarget) -> DiagnosedDirectTransportFuture {
        let weak = self.links.clone();
        let inner = self.inner.clone();
        let device = self.device.clone();
        let node = self.node.clone();
        let generation = self.member_gen;
        Box::pin(async move {
            let links = weak.upgrade().ok_or(DirectFailureReason::CommitRejected)?;
            let mut changed = links.state_tx.subscribe();
            if target.node_id != node || !links.is_valid_rpc_incarnation(&node, &device, generation)
            {
                return Err(DirectFailureReason::CommitRejected);
            }
            let opening = inner.open_direct_diagnosed(target);
            tokio::pin!(opening);
            let (mut stream, path) = loop {
                tokio::select! {
                    result = &mut opening => break result?,
                    result = changed.changed() => {
                        if result.is_err()
                            || !links.is_valid_rpc_incarnation(&node, &device, generation)
                        {
                            return Err(DirectFailureReason::CommitRejected);
                        }
                    }
                }
            };
            if !links.is_valid_rpc_incarnation(&node, &device, generation) {
                return Err(DirectFailureReason::CommitRejected);
            }
            let (client, mut bridge) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let copy = tokio::io::copy_bidirectional(&mut bridge, &mut stream);
                tokio::pin!(copy);
                loop {
                    tokio::select! {
                        _ = &mut copy => break,
                        result = changed.changed() => {
                            if result.is_err()
                                || !links.is_valid_rpc_incarnation(&node, &device, generation)
                            {
                                break;
                            }
                        }
                    }
                }
            });
            Ok((Box::pin(client) as PeerIo, path))
        })
    }
}
