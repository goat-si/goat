//! Transport abstractions and Pen 2 peer addressing for the control plane.

use std::future::Future;
use std::io;
use std::pin::Pin;

use goat2_control::NodeId;
use tokio::io::{AsyncRead, AsyncWrite};

mod cluster;
mod directory;
mod swappable;

pub(super) use cluster::{ClusterTransport, bind_auto};
#[cfg(test)]
pub(super) use directory::OFFLINE_PROBE_INTERVAL;
pub use directory::{DialTarget, PeerDirectory, PeerEndpoint, SnapshotChange};
pub use swappable::{PenRaftDialer, SwappableRaftDialer};

/// Marker trait for bidirectional async byte streams carrying Raft RPC frames.
pub trait RaftIo: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> RaftIo for T {}

/// Type-erased Raft stream.
pub type BoxedRaftStream = Pin<Box<dyn RaftIo>>;

/// Future returned by [`RaftDialer::dial`].
pub type RaftDialFuture = Pin<Box<dyn Future<Output = io::Result<BoxedRaftStream>> + Send>>;

/// Object-safe dialer for opening a Raft byte stream to a peer node.
pub trait RaftDialer: Send + Sync + 'static {
    fn dial(&self, target: NodeId, addr: &str) -> RaftDialFuture;
}
