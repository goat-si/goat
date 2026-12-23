//! Runs an in-memory test network under the host's paced transport.

use std::io;
use std::sync::Arc;

use goat2_control::wire::{Dialer, StreamTransport, serve_line};
use goat2_control::{
    ControlTimings, ControlTransport, NodeId, PeerRoles, RaftRequest, RaftResponse, TransportError,
};
use tokio::io::DuplexStream;

/// `network` as it is, or behind `StreamTransport::gated`.
pub enum Network<T: ControlTransport> {
    Plain(Arc<T>),
    Gated(Box<StreamTransport<Lines<T>>>),
}

impl<T: ControlTransport> Network<T> {
    /// Gated when the calling file ("module_path!()") runs as a module of tests/gated.rs.
    pub fn new(network: Arc<T>, timings: ControlTimings, module: &str) -> Arc<Self> {
        Arc::new(if module.contains("::") {
            let lines = StreamTransport::gated(Lines(network), timings, |_| {});
            Self::Gated(Box::new(lines))
        } else {
            Self::Plain(network)
        })
    }
}

impl<T: ControlTransport> ControlTransport for Network<T> {
    async fn call(
        &self,
        target: NodeId,
        addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        match self {
            Self::Plain(network) => network.call(target, addr, request).await,
            Self::Gated(lines) => lines.call(target, addr, request).await,
        }
    }

    fn set_peers(&self, roles: &PeerRoles) {
        if let Self::Gated(lines) = self {
            lines.set_peers(roles);
        }
    }

    fn retry_now(&self, target: NodeId) {
        if let Self::Gated(lines) = self {
            lines.retry_now(target);
        }
    }
}

/// Lines into a network that knows only calls. A call it cannot deliver ends the line.
pub struct Lines<T>(Arc<T>);

impl<T: ControlTransport> Dialer for Lines<T> {
    type Stream = DuplexStream;

    async fn dial(&self, target: NodeId, addr: &str) -> io::Result<DuplexStream> {
        let (near, far) = tokio::io::duplex(1 << 20);
        let (network, addr) = (self.0.clone(), addr.to_owned());
        let broken = Arc::new(tokio::sync::Notify::new());
        let breaks = broken.clone();
        let served = serve_line(far, move |request| {
            let (network, addr, breaks) = (network.clone(), addr.clone(), breaks.clone());
            async move {
                match network.call(target, &addr, request).await {
                    Ok(response) => response,
                    Err(_) => {
                        breaks.notify_one();
                        std::future::pending().await
                    }
                }
            }
        });
        tokio::spawn(async move {
            tokio::select! {
                () = served => {}
                () = broken.notified() => {}
            }
        });
        Ok(near)
    }
}
