//! Transport abstractions and Pen 2 peer addressing for the control plane.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use goat2_control::NodeId;
use goat2_mesh::pen::{PenNode, ServiceTarget, SnapshotMember};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::pen_links::Bindings;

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

/// Explicit addressing record associating a Raft node id, machine id, and Pen 2 node id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerEndpoint {
    pub node_id: NodeId,
    pub machine_id: String,
    pub pen_node_id: String,
    pub noise_pub: Option<String>,
}

#[derive(Debug, Default)]
struct PeerDirectoryInner {
    by_node_id: HashMap<NodeId, PeerEndpoint>,
    by_pen_node_id: HashMap<String, NodeId>,
    by_machine_id: HashMap<String, NodeId>,
    snapshot_members: HashMap<String, SnapshotMember>,
    snapshot_attached: bool,
}

impl PeerDirectoryInner {
    fn remove_node_id(&mut self, node_id: NodeId) {
        if let Some(old) = self.by_node_id.remove(&node_id) {
            if self.by_pen_node_id.get(&old.pen_node_id) == Some(&node_id) {
                self.by_pen_node_id.remove(&old.pen_node_id);
            }
            if self.by_machine_id.get(&old.machine_id) == Some(&node_id) {
                self.by_machine_id.remove(&old.machine_id);
            }
        }
    }
}

/// Thread-safe directory mapping Raft node ids, machine ids, Pen node ids, and live Pen
/// snapshot membership.
#[derive(Debug, Default)]
pub struct PeerDirectory {
    inner: RwLock<PeerDirectoryInner>,
}

impl PeerDirectory {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Inserts or replaces an explicit peer endpoint, removing any stale secondary index
    /// mappings for its `node_id`, `pen_node_id`, or `machine_id`.
    pub fn upsert_peer(&self, endpoint: PeerEndpoint) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.remove_node_id(endpoint.node_id);
        if let Some(prev) = inner.by_pen_node_id.get(&endpoint.pen_node_id).copied() {
            inner.remove_node_id(prev);
        }
        if let Some(prev) = inner.by_machine_id.get(&endpoint.machine_id).copied() {
            inner.remove_node_id(prev);
        }
        if !endpoint.pen_node_id.is_empty() {
            inner
                .by_pen_node_id
                .insert(endpoint.pen_node_id.clone(), endpoint.node_id);
        }
        if !endpoint.machine_id.is_empty() {
            inner
                .by_machine_id
                .insert(endpoint.machine_id.clone(), endpoint.node_id);
        }
        inner.by_node_id.insert(endpoint.node_id, endpoint);
    }

    /// Removes any explicit peer endpoint indexed by `pen_node_id`.
    pub fn remove_pen_node(&self, pen_node_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        if let Some(node_id) = inner.by_pen_node_id.get(pen_node_id).copied() {
            inner.remove_node_id(node_id);
        }
    }

    /// Replaces the live Pen snapshot member set so target resolution always uses fresh Noise
    /// keys and fails closed for departed members.
    pub fn sync_snapshot_members(&self, members: &[SnapshotMember], bindings: &Bindings) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.snapshot_members.clear();
        for member in members {
            inner
                .snapshot_members
                .insert(member.node_id.clone(), member.clone());
        }
        inner.snapshot_attached = true;

        // Refresh cached Noise keys on matching explicit endpoints while preserving bindings.
        let mut updates: Vec<(NodeId, String, String)> = Vec::new();
        for (&node_id, endpoint) in &inner.by_node_id {
            if let Some(member) = inner.snapshot_members.get(&endpoint.pen_node_id) {
                updates.push((node_id, member.node_id.clone(), member.noise_pub.clone()));
            } else if endpoint.pen_node_id.is_empty()
                && let Some(pen_id) = bindings.node_of(&endpoint.machine_id)
                && let Some(member) = inner.snapshot_members.get(&pen_id)
            {
                updates.push((node_id, member.node_id.clone(), member.noise_pub.clone()));
            }
        }
        for (node_id, pen_id, noise_pub) in updates {
            let mut insert_pen_index = false;
            if let Some(endpoint) = inner.by_node_id.get_mut(&node_id) {
                if endpoint.pen_node_id.is_empty() {
                    endpoint.pen_node_id = pen_id.clone();
                    insert_pen_index = true;
                }
                endpoint.noise_pub = Some(noise_pub);
            }
            if insert_pen_index {
                inner.by_pen_node_id.insert(pen_id, node_id);
            }
        }
    }

    /// Clears the live Pen snapshot member set and detaches snapshot enforcement.
    pub fn clear_snapshot_members(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.snapshot_members.clear();
        inner.snapshot_attached = false;
    }

    /// Resolves a Raft target `(target, addr)` into a dialable Pen 2 [`ServiceTarget`].
    ///
    /// When a live Pen snapshot is attached, the resolved Pen node MUST be present in the active
    /// snapshot (fail closed if departed) and its current `noise_pub` from the snapshot is used.
    /// When no snapshot is attached, falls back to `PeerEndpoint.noise_pub`.
    pub fn resolve_target(
        &self,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> Option<ServiceTarget> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        let endpoint = inner
            .by_node_id
            .get(&target)
            .or_else(|| {
                inner
                    .by_machine_id
                    .get(addr)
                    .and_then(|id| inner.by_node_id.get(id))
            })
            .or_else(|| {
                inner
                    .by_pen_node_id
                    .get(addr)
                    .and_then(|id| inner.by_node_id.get(id))
            });

        let pen_node_id = endpoint
            .map(|e| e.pen_node_id.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| bindings.and_then(|b| b.node_of(addr)))?;

        let noise_pub = if inner.snapshot_attached {
            inner.snapshot_members.get(&pen_node_id)?.noise_pub.clone()
        } else {
            endpoint.and_then(|e| e.noise_pub.clone())?
        };

        Some(ServiceTarget {
            node_id: pen_node_id,
            noise_pub,
        })
    }

    /// Look up the Pen 2 node id associated with a Raft [`NodeId`], if known.
    pub fn pen_node_id_for(&self, node_id: NodeId) -> Option<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .by_node_id
            .get(&node_id)
            .map(|e| e.pen_node_id.clone())
            .filter(|s| !s.is_empty())
    }

    /// Look up the machine id associated with a Raft [`NodeId`], if known.
    pub fn machine_id_for(&self, node_id: NodeId) -> Option<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .by_node_id
            .get(&node_id)
            .map(|e| e.machine_id.clone())
            .filter(|s| !s.is_empty())
    }

    /// Resolves a verified incoming Pen node id to its Raft [`NodeId`], failing closed (`None`)
    /// when no authoritative mapping exists.
    pub fn resolve_sender_node_id<F>(
        &self,
        pen_node_id: &str,
        bindings: Option<&Bindings>,
        membership_lookup: F,
    ) -> Option<NodeId>
    where
        F: FnOnce(&str) -> Option<NodeId>,
    {
        {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            if let Some(&node_id) = inner.by_pen_node_id.get(pen_node_id) {
                return Some(node_id);
            }
        }
        let device_id = bindings.and_then(|b| b.device_of(pen_node_id))?;
        membership_lookup(&device_id)
    }
}

/// Cloneable dialer handle whose underlying [`RaftDialer`] can be attached and detached at runtime
/// as Pen 2 service sessions start and stop.
#[derive(Clone, Default)]
pub struct SwappableRaftDialer {
    inner: Arc<RwLock<Option<Arc<dyn RaftDialer>>>>,
}

impl SwappableRaftDialer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_dialer(dialer: Arc<dyn RaftDialer>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Some(dialer))),
        }
    }

    pub fn set(&self, dialer: Arc<dyn RaftDialer>) {
        *self.inner.write().unwrap_or_else(|p| p.into_inner()) = Some(dialer);
    }

    pub fn clear(&self) {
        *self.inner.write().unwrap_or_else(|p| p.into_inner()) = None;
    }

    pub fn is_attached(&self) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }
}

impl goat2_control::wire::Dialer for SwappableRaftDialer {
    type Stream = BoxedRaftStream;

    fn dial(
        &self,
        target: NodeId,
        addr: &str,
    ) -> impl Future<Output = io::Result<Self::Stream>> + Send {
        let dialer = self.inner.read().unwrap_or_else(|p| p.into_inner()).clone();
        let addr = addr.to_owned();
        async move {
            let Some(dialer) = dialer else {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "raft transport not attached",
                ));
            };
            dialer.dial(target, &addr).await
        }
    }
}

/// Production Pen 2 dialer opening `goat2-raft` streams via [crate::pen_dial::open_pen_service] (the Pen node's
/// `service.dial`, else `goat2-pen pipe`).
pub struct PenRaftDialer {
    pen_node: PenNode,
    pen_binary: PathBuf,
    peers: Arc<PeerDirectory>,
    bindings: Arc<Bindings>,
}

impl PenRaftDialer {
    pub fn new(
        pen_node: PenNode,
        pen_binary: PathBuf,
        peers: Arc<PeerDirectory>,
        bindings: Arc<Bindings>,
    ) -> Self {
        Self {
            pen_node,
            pen_binary,
            peers,
            bindings,
        }
    }
}

impl RaftDialer for PenRaftDialer {
    fn dial(&self, target: NodeId, addr: &str) -> RaftDialFuture {
        let resolved = self
            .peers
            .resolve_target(target, addr, Some(&self.bindings));
        let pen_node = self.pen_node.clone();
        let pen_binary = self.pen_binary.clone();
        let addr = addr.to_owned();
        Box::pin(async move {
            let Some(service_target) = resolved else {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    format!("no active Pen peer route for raft node {target} ({addr})"),
                ));
            };
            let stream = crate::pen_dial::open_pen_service(
                &pen_node,
                &pen_binary,
                &service_target,
                goat2_control::wire::SERVICE,
            )
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(Box::pin(stream) as BoxedRaftStream)
        })
    }
}
