//! Transport abstractions and Pen 2 peer addressing for the control plane.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};

use goat2_control::wire::{LocalRefusal, PeerReport, PeerReportKind};
use goat2_control::{ControlTimings, ControlTransport, NodeId};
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

    /// Read-only fast-fail check when the peer is already known to be offline inside its bounded
    /// probe interval, avoiding spawning a dial task on every heartbeat.
    fn fast_fail_offline(&self, _target: NodeId, _addr: &str) -> Option<String> {
        None
    }
}

/// Explicit addressing record associating a Raft node id, machine id, and Pen 2 node id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerEndpoint {
    pub node_id: NodeId,
    pub machine_id: String,
    pub pen_node_id: String,
    pub noise_pub: Option<String>,
}

/// What a new Pen snapshot changed.
#[derive(Debug, PartialEq, Eq)]
pub struct SnapshotChange {
    /// Members or their keys: routes made from the last snapshot no longer hold.
    pub routes: bool,
    /// Pen node ids that were offline or unknown. Their open lines, if any, stay good.
    pub came_online: Vec<String>,
}

/// Minimum interval between outbound Pen probes for a peer marked `online == false` in the live
/// Pen snapshot. As long as `LEARNER_WAIT` / `VOTER_WAIT` (15 s) so offline peers are not hammered
/// while cold starts, direct-only LANs, `add_learner`, and unannounced returning learners still
/// recover within the control-plane budget.
///
/// A dial refused inside the interval is a [`LocalRefusal`] and starts no wait in the gate. Were it
/// counted as a failed dial, the gate would wait up to 15 s again, and the next probe could come
/// almost two waits after the last one. A probe that does reach Pen and fails still starts that wait.
pub(crate) const OFFLINE_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// Result of resolving a Raft dial target against [`PeerDirectory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialTarget {
    /// No active route exists (unmapped, departed from live Pen snapshot, or unauthorized).
    NoRoute,
    /// The live Pen snapshot marks the peer `online == false` and a bounded recovery probe was
    /// already attempted within [`OFFLINE_PROBE_INTERVAL`]; fast-fail without touching Pen.
    OfflineFastFail { pen_node_id: String },
    /// Route is ready to dial over Pen.
    Ready(ServiceTarget),
}

impl DialTarget {
    /// The service to dial, or why this machine does not dial now. Neither reason says anything
    /// about the peer, so neither makes the gate wait longer (see [`OFFLINE_PROBE_INTERVAL`]).
    pub(super) fn ready(self, target: NodeId, addr: &str) -> io::Result<ServiceTarget> {
        let why = match self {
            Self::Ready(service_target) => return Ok(service_target),
            Self::NoRoute => format!("no active Pen peer route for raft node {target} ({addr})"),
            Self::OfflineFastFail { pen_node_id } => format!(
                "Pen snapshot marks peer {pen_node_id} offline for raft node {target} ({addr})"
            ),
        };
        Err(LocalRefusal::error(io::ErrorKind::NotConnected, why))
    }
}

#[derive(Debug, Default)]
struct PeerDirectoryInner {
    by_node_id: HashMap<NodeId, PeerEndpoint>,
    by_pen_node_id: HashMap<String, NodeId>,
    by_machine_id: HashMap<String, NodeId>,
    snapshot_members: HashMap<String, SnapshotMember>,
    offline_probed_at: HashMap<String, tokio::time::Instant>,
    snapshot_attached: bool,
    automatic: bool,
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

    pub(super) fn enable_auto(&self) {
        self.inner
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .automatic = true;
    }

    pub(super) fn live_member(&self, pen_id: &str) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner.snapshot_attached
            && inner
                .snapshot_members
                .get(pen_id)
                .is_some_and(|m| !m.noise_pub.is_empty())
    }

    /// Marks an attached snapshot member online when an inbound verified Raft stream proves it is
    /// reachable ahead of the async Pen snapshot update, and clears any offline probe gate so even
    /// an out-of-order stale snapshot cannot stall the next dial.
    pub(super) fn mark_member_online(&self, pen_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.offline_probed_at.remove(pen_id);
        if let Some(member) = inner.snapshot_members.get_mut(pen_id) {
            member.online = true;
        }
    }

    /// Forget the retired record's static routes while retaining the live Pen snapshot.
    pub(super) fn clear_endpoints(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.by_node_id.clear();
        inner.by_machine_id.clear();
        inner.by_pen_node_id.clear();
    }

    /// Removes any explicit peer endpoint indexed by `pen_node_id`.
    pub fn remove_pen_node(&self, pen_node_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.offline_probed_at.remove(pen_node_id);
        if let Some(node_id) = inner.by_pen_node_id.get(pen_node_id).copied() {
            inner.remove_node_id(node_id);
        }
    }

    /// Replaces the live Pen snapshot member set so target resolution always uses fresh Noise
    /// keys and fails closed for departed members.
    pub fn sync_snapshot_members(
        &self,
        members: &[SnapshotMember],
        bindings: &Bindings,
    ) -> SnapshotChange {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let was_online = |id: &str| inner.snapshot_members.get(id).is_some_and(|m| m.online);
        let came_online = members
            .iter()
            .filter(|m| m.online && !was_online(&m.node_id))
            .map(|m| m.node_id.clone())
            .collect();
        let routes = !inner.snapshot_attached
            || inner.snapshot_members.len() != members.len()
            || members.iter().any(|m| {
                inner
                    .snapshot_members
                    .get(&m.node_id)
                    .is_none_or(|old| old.noise_pub != m.noise_pub)
            });
        inner.snapshot_members.clear();
        for member in members {
            if member.online {
                inner.offline_probed_at.remove(&member.node_id);
            }
            inner
                .snapshot_members
                .insert(member.node_id.clone(), member.clone());
        }
        let PeerDirectoryInner {
            snapshot_members,
            offline_probed_at,
            ..
        } = &mut *inner;
        offline_probed_at.retain(|id, _| snapshot_members.contains_key(id));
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
        SnapshotChange {
            routes,
            came_online,
        }
    }

    /// Clears the live Pen snapshot member set and detaches snapshot enforcement.
    pub fn clear_snapshot_members(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.snapshot_members.clear();
        inner.offline_probed_at.clear();
        inner.snapshot_attached = false;
    }

    fn resolve_member_locked(
        inner: &PeerDirectoryInner,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> Option<(ServiceTarget, bool)> {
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

        if inner.automatic
            && (!inner.snapshot_attached
                || endpoint.is_some_and(|e| e.node_id != target || e.machine_id != addr)
                || !bindings.is_some_and(|b| {
                    b.node_of(addr).as_ref() == Some(&pen_node_id)
                        && b.device_of(&pen_node_id).as_deref() == Some(addr)
                }))
        {
            return None;
        }
        let (noise_pub, snapshot_offline) = if inner.snapshot_attached {
            let member = inner.snapshot_members.get(&pen_node_id)?;
            (member.noise_pub.clone(), !member.online)
        } else {
            (endpoint.and_then(|e| e.noise_pub.clone())?, false)
        };

        Some((
            ServiceTarget {
                node_id: pen_node_id,
                noise_pub,
            },
            snapshot_offline,
        ))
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
        Self::resolve_member_locked(&inner, target, addr, bindings).map(|(st, _)| st)
    }

    /// Read-only check returning an offline fast-fail reason when the live Pen snapshot marks the
    /// peer offline and a recovery probe was already attempted within [`OFFLINE_PROBE_INTERVAL`].
    pub fn fast_fail_offline(
        &self,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> Option<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        let (service_target, snapshot_offline) =
            Self::resolve_member_locked(&inner, target, addr, bindings)?;
        if !snapshot_offline {
            return None;
        }
        let now = tokio::time::Instant::now();
        inner
            .offline_probed_at
            .get(&service_target.node_id)
            .is_some_and(|last| now.saturating_duration_since(*last) < OFFLINE_PROBE_INTERVAL)
            .then(|| {
                format!(
                    "Pen snapshot marks peer {} offline for raft node {target} ({addr})",
                    service_target.node_id
                )
            })
    }

    /// Resolves a Raft dial target while applying the bounded offline-probe gate when the live
    /// Pen snapshot currently marks the peer `online == false`.
    ///
    /// The first dial while offline (e.g. cold start, `add_learner`, direct-only LAN, or missed
    /// `onUplink` push) and one bounded probe per [`OFFLINE_PROBE_INTERVAL`] are allowed through
    /// so peers can recover without announcing; intermediate dials fast-fail without touching Pen.
    pub fn resolve_dial_target(
        &self,
        target: NodeId,
        addr: &str,
        bindings: Option<&Bindings>,
    ) -> DialTarget {
        {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            match Self::resolve_member_locked(&inner, target, addr, bindings) {
                None => return DialTarget::NoRoute,
                Some((service_target, false)) => return DialTarget::Ready(service_target),
                Some((service_target, true)) => {
                    let now = tokio::time::Instant::now();
                    if inner
                        .offline_probed_at
                        .get(&service_target.node_id)
                        .is_some_and(|last| {
                            now.saturating_duration_since(*last) < OFFLINE_PROBE_INTERVAL
                        })
                    {
                        return DialTarget::OfflineFastFail {
                            pen_node_id: service_target.node_id,
                        };
                    }
                }
            }
        }
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let Some((service_target, snapshot_offline)) =
            Self::resolve_member_locked(&inner, target, addr, bindings)
        else {
            return DialTarget::NoRoute;
        };
        if !snapshot_offline {
            return DialTarget::Ready(service_target);
        }
        let now = tokio::time::Instant::now();
        if inner
            .offline_probed_at
            .get(&service_target.node_id)
            .is_some_and(|last| now.saturating_duration_since(*last) < OFFLINE_PROBE_INTERVAL)
        {
            return DialTarget::OfflineFastFail {
                pen_node_id: service_target.node_id,
            };
        }
        inner
            .offline_probed_at
            .insert(service_target.node_id.clone(), now);
        DialTarget::Ready(service_target)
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

/// Initial backoff before re-evaluating an unauthorized automatic Raft peer when no policy,
/// binding, or route watch event fires. Any watch change wakes the peer immediately.
pub(super) const DENIED_INITIAL_BACKOFF: std::time::Duration = std::time::Duration::from_secs(30);
/// Upper bound on recheck backoff while an automatic Raft peer remains unauthorized.
pub(super) const DENIED_MAX_BACKOFF: std::time::Duration = std::time::Duration::from_secs(300);

type PolicyWatch = tokio::sync::watch::Receiver<std::collections::BTreeSet<String>>;
pub(super) type AutoPolicy = dyn Fn(&str) -> Option<PolicyWatch> + Send + Sync;

/// Cloneable dialer handle whose underlying [`RaftDialer`] can be attached and detached at runtime
/// as Pen 2 service sessions start and stop.
#[derive(Clone)]
pub struct SwappableRaftDialer {
    pub(super) policy: Arc<std::sync::OnceLock<Box<AutoPolicy>>>,
    pub(super) policy_watch: Arc<RwLock<Option<PolicyWatch>>>,
    routes: tokio::sync::watch::Sender<()>,
    binding_changes: Arc<RwLock<Option<tokio::sync::watch::Receiver<u64>>>>,
    inner: Arc<RwLock<Option<Arc<dyn RaftDialer>>>>,
}

impl Default for SwappableRaftDialer {
    fn default() -> Self {
        Self {
            inner: Default::default(),
            binding_changes: Default::default(),
            policy: Default::default(),
            policy_watch: Default::default(),
            routes: tokio::sync::watch::channel(()).0,
        }
    }
}

#[derive(Clone)]
pub(super) struct RouteWatch {
    policy: Option<PolicyWatch>,
    routes: tokio::sync::watch::Receiver<()>,
    bindings: Option<tokio::sync::watch::Receiver<u64>>,
}

impl RouteWatch {
    fn is_invalidated(&self) -> bool {
        fn changed<T>(watch: &tokio::sync::watch::Receiver<T>) -> bool {
            watch.has_changed().unwrap_or(true)
        }
        changed(&self.routes)
            || self.bindings.as_ref().is_some_and(changed)
            || self.policy.as_ref().is_some_and(changed)
    }

    pub(super) async fn invalidated(&mut self) {
        async fn changed<T>(watch: &mut Option<tokio::sync::watch::Receiver<T>>) {
            match watch {
                Some(rx) => {
                    let _ = rx.changed().await;
                }
                None => std::future::pending().await,
            }
        }
        tokio::select! {
            _ = self.routes.changed() => {}
            _ = changed(&mut self.bindings) => {}
            _ = changed(&mut self.policy) => {}
        }
    }
}

impl SwappableRaftDialer {
    pub(super) fn set_binding_watch(&self, watch: Option<tokio::sync::watch::Receiver<u64>>) {
        *self
            .binding_changes
            .write()
            .unwrap_or_else(|p| p.into_inner()) = watch;
        self.invalidate();
    }

    pub(super) fn set_policy_watch(&self, watch: PolicyWatch) {
        let same = self
            .policy_watch
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|existing| existing.same_channel(&watch));
        if !same {
            *self.policy_watch.write().unwrap_or_else(|p| p.into_inner()) = Some(watch);
        }
    }

    pub(super) fn route_watch(&self, machine: Option<&str>) -> io::Result<RouteWatch> {
        self.route_watch_for_call(machine).map_err(|(err, _)| err)
    }

    /// Evaluates the outgoing route policy and snapshots all route/binding/policy watches **before**
    /// calling `policy(machine)`. On `PermissionDenied`, returns the pre-check [`RouteWatch`] so
    /// any concurrent authorization, binding, or route change during the policy check cannot be
    /// swallowed by a post-check `borrow_and_update()`.
    pub(super) fn route_watch_for_call(
        &self,
        machine: Option<&str>,
    ) -> Result<RouteWatch, (io::Error, Option<RouteWatch>)> {
        let mut routes = self.routes.subscribe();
        routes.borrow_and_update();
        let mut bindings = self
            .binding_changes
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(watch) = &mut bindings {
            watch.borrow_and_update();
        }
        let mut pre_policy = self
            .policy_watch
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(watch) = &mut pre_policy {
            watch.borrow_and_update();
        }
        let policy = match (self.policy.get(), machine) {
            (Some(check), Some(machine)) => match check(machine) {
                Some(watch) => {
                    self.set_policy_watch(watch.clone());
                    Some(watch)
                }
                None => {
                    // If `pre_policy` was absent before `check(machine)` ran and `check` just
                    // installed `self.policy_watch` (via `access.subscribe_members()`, which
                    // already snapshotted the pre-check generation), adopt it WITHOUT calling
                    // `borrow_and_update()` so a concurrent membership change is not lost.
                    let denied_policy = pre_policy.or_else(|| {
                        self.policy_watch
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .clone()
                    });
                    return Err((
                        LocalRefusal::error(
                            io::ErrorKind::PermissionDenied,
                            "automatic Raft peer not authorized",
                        ),
                        Some(RouteWatch {
                            routes,
                            bindings,
                            policy: denied_policy,
                        }),
                    ));
                }
            },
            _ => None,
        };
        Ok(RouteWatch {
            routes,
            bindings,
            policy,
        })
    }

    pub(super) fn invalidate(&self) {
        self.routes.send_replace(());
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_dialer(dialer: Arc<dyn RaftDialer>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Some(dialer))),
            ..Default::default()
        }
    }

    pub fn set(&self, dialer: Arc<dyn RaftDialer>) {
        *self.inner.write().unwrap_or_else(|p| p.into_inner()) = Some(dialer);
        self.invalidate();
    }

    pub fn clear(&self) {
        *self.inner.write().unwrap_or_else(|p| p.into_inner()) = None;
        self.invalidate();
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
                return Err(LocalRefusal::error(
                    io::ErrorKind::NotConnected,
                    "raft transport not attached",
                ));
            };
            dialer.dial(target, &addr).await
        }
    }

    fn fast_fail_offline(&self, target: NodeId, addr: &str) -> Option<String> {
        let dialer = self
            .inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        dialer.fast_fail_offline(target, addr)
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
            .resolve_dial_target(target, addr, Some(&self.bindings))
            .ready(target, addr);
        let pen_node = self.pen_node.clone();
        let pen_binary = self.pen_binary.clone();
        Box::pin(async move {
            let service_target = resolved?;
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

    fn fast_fail_offline(&self, target: NodeId, addr: &str) -> Option<String> {
        self.peers
            .fast_fail_offline(target, addr, Some(&self.bindings))
    }
}

/// Auto streams start with a fixed-size, versioned preface in each direction.
/// Pen authenticates the channel. Both ends must agree on the cluster and on
/// both Raft IDs before the first request or reply can use that channel.
pub(super) async fn bind_auto<S: AsyncRead + AsyncWrite + Unpin>(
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
                    _ = tokio::io::copy_bidirectional(&mut remote,&mut stream) => {}
                }
            });
            return Ok(Box::pin(local) as BoxedRaftStream);
        }
        Ok(stream)
    }

    fn fast_fail_offline(&self, target: NodeId, addr: &str) -> Option<String> {
        goat2_control::wire::Dialer::fast_fail_offline(&self.inner, target, addr)
    }
}

struct DeniedRoute {
    addr: String,
    why: String,
    watch: RouteWatch,
    retry_after: tokio::time::Instant,
    backoff: std::time::Duration,
}

pub(super) struct ClusterTransport {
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
    pub(super) fn new(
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
    /// dialled without waiting.
    fn route(
        &self,
        target: NodeId,
        addr: &str,
    ) -> Result<RouteWatch, (io::Error, Option<RouteWatch>)> {
        let machine = self.identity.as_ref().map(|_| addr);
        let now = self.routes.route_watch_for_call(machine)?;
        let last = self
            .seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(target, now.clone());
        if last.is_some_and(|last| last.is_invalidated()) {
            self.inner.retry_now(target);
        }
        Ok(now)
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
                    (Some(entry.why.clone()), false)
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
            return Err(goat2_control::TransportError::Unreachable(why));
        }
        let mut guard = match self.route(target, addr) {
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
                let why = e.to_string();
                self.seen
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&target);
                if let Some(watch) = denied_watch {
                    let now = tokio::time::Instant::now();
                    let (first_denial, backoff) = {
                        let mut denied = self.denied.lock().unwrap_or_else(|p| p.into_inner());
                        match denied.get_mut(&target) {
                            Some(existing) if existing.addr == addr => {
                                let next =
                                    existing.backoff.saturating_mul(2).min(DENIED_MAX_BACKOFF);
                                existing.why = why.clone();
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
                                        why: why.clone(),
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
                            error = %why,
                            recheck_s = backoff.as_secs(),
                            "control peer not authorized; parking retries until policy changes"
                        );
                    }
                }
                return Err(goat2_control::TransportError::Unreachable(why));
            }
            Err((e, _)) => {
                let why = e.to_string();
                self.inner.note_refused(target, addr, &request.rpc, &why);
                return Err(goat2_control::TransportError::Unreachable(why));
            }
        };
        if self.identity.is_none() {
            return self.inner.call(target, addr, request).await;
        }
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
