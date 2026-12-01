//! Real remote links over Pen 2 (R-D S16; owner-approved design and trust rule, lane C contract 2026-11-30).
//!
//! For every other member of this host's mesh (the Pen snapshot is the address book: no URL from any UI or file),
//! the host dials that node's service `goat2` through the shared 4-slot gate, reads its mesh_hello and checks the
//! machine it names against the binding table (`MeshCache.bindings` in `<data dir>/mesh/cache.json`): the first Pen
//! node a device id arrives through keeps it (trust on first use). A hello whose device id another node holds, or a
//! node presenting a different device id than before, is refused (no link, no cards), logged with both node ids and
//! shown as a fleet alert of kind identity naming the refused node; nothing is ever rebound silently. Only a bound
//! machine is linked, under its bound device id. "Forget device" (R-E, the forget_machine command) drops a binding.
//! A member that leaves the mesh loses its link and alert at once (access ends with membership), but its binding
//! stays: a binding is identity memory, not access, so a snapshot that briefly lacks a member, or a member removed
//! and added again, never reopens first-use trust for its device id (lane E review of S16, P2-1).
//!
//! The cache file is the only record of the bindings. A file that does not parse is moved aside
//! (`cache.json.unreadable-<unix seconds>`) before the host starts with no bindings, so no pairing evidence is lost; a
//! file that exists but cannot be read (or moved aside) is never overwritten and no new binding is made. A new binding
//! that cannot be written is not made (the node is tried again later), so nothing trusted on first use is lost at a
//! restart; a forget or trust whose write fails stays in memory and the old binding returns after a restart.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use goat2_contracts::{
    FleetAlert, FleetAlertKind, FleetAlertTone, FleetMachine, MachineInterest, MachinePath,
    MachineRef, MachineState, MachineStatus, MeshBinding, MeshCache,
};
use goat2_fleet::admission::DrainState;
use goat2_fleet::{FleetMachineTelemetry, RelayTrafficCounters};
use goat2_mesh::connect::DialRank;
use goat2_mesh::link::{CardConn, CardSource, LinkError, SourceFrame};
use goat2_mesh::pen::{PenChannel, PenNode, ServiceTarget, SnapshotMember, open_service};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

use crate::remote_links::{
    HelloCheck, HelloError, PeerHello, RemoteLinks, WsConn, read_hello, start_cards,
};
use crate::ws::peer::{
    PEER_CARDS_PATH, PEER_HOST_STATUS_PATH, PEER_MEMORY_PATH, PEER_USAGE_PATH, PeerHostStatus,
    PeerHostUsage, PeerIo,
};

/// A refused node is tried again this much later (it stays refused until its binding is forgotten).
const REFUSED_RETRY: Duration = Duration::from_secs(60);

/// Bounded wait for `open_machine` to establish an authenticated Pen 2 link to a remote peer.
const OPEN_MACHINE_TIMEOUT: Duration = Duration::from_secs(10);

/// Bounded wait for a single Pen 2 `host.status` peer RPC (strict per-peer deadline so dead peers never stall callers).
pub(crate) const HOST_STATUS_RPC_TIMEOUT: Duration = Duration::from_secs(3);

/// Periodic refresh cadence for live status of machines with active UI interest (`Focus`/`Visible`).
const STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(15);

/// Most recently opened machines retained per UI connection (docs/design/remote-commands.md §1).
const MAX_OPENED_PER_CONN: usize = 2;

/// After "Forget device" on a bound machine, only the node that held it may bind it again for this long, so a
/// refused node still dialing cannot take the device id in the gap (lane C review of 6adafc66412, P2-2).
pub const FORGET_HOLD: Duration = Duration::from_secs(300);

/// The name an identity alert shows: never the name the refused peer sent.
pub const UNKNOWN_MACHINE: &str = "Unknown machine";

/// Why a hello was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The device id is bound to another Pen node.
    DeviceHeld { holder: String },
    /// This Pen node presented another device id before.
    NodeChanged { before: String },
    /// The table holds 1000 bindings; no binding is ever evicted.
    Full,
    /// The new binding could not be written to the cache file, so it was not made (a binding that would not survive
    /// a restart would hand the device id to whichever node says it first next time). Logged, never alerted; the
    /// node is tried again later.
    NotSaved,
    /// The hello's device id or the node id do not make a valid binding. Logged, never alerted.
    Invalid,
}

/// Where the table is kept.
enum Store {
    /// Tests: memory only, every write succeeds.
    Memory,
    File(PathBuf),
    /// The file exists but could not be read or moved aside: no new binding is made until the host restarts with a
    /// readable file (it is never overwritten).
    Broken,
}

/// The binding table, kept in the mesh cache file (unknown fields kept on rewrite).
pub struct Bindings {
    store: Store,
    cache: Mutex<MeshCache>,
    /// Device ids forgotten from a machine row: only their former node may bind them until the instant (memory only).
    held: Mutex<HashMap<String, (String, std::time::Instant)>>,
}

impl Bindings {
    /// Reads `<data dir>/mesh/cache.json`. A missing file starts empty. A file that does not parse is moved aside
    /// first (`cache.json.unreadable-<unix seconds>`, warned once); one that cannot be read or moved aside is never
    /// overwritten, and no new binding is made until a restart finds it readable.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("mesh").join("cache.json");
        let (cache, store) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(cache) => (cache, Store::File(path)),
                Err(_) => {
                    let secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let aside = path.with_file_name(format!("cache.json.unreadable-{secs}"));
                    match std::fs::rename(&path, &aside) {
                        Ok(()) => {
                            tracing::warn!(
                                aside = %aside.display(),
                                "the mesh cache did not parse; moved aside, starting with no machine bindings"
                            );
                            (empty(), Store::File(path))
                        }
                        Err(e) => {
                            tracing::warn!(%e, "the mesh cache did not parse and could not be moved aside; bindings stay in memory only");
                            (empty(), Store::Broken)
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (empty(), Store::File(path)),
            Err(e) => {
                tracing::warn!(%e, "the mesh cache could not be read; no new machine binding until it can be");
                (empty(), Store::Broken)
            }
        };
        Bindings {
            store,
            cache: Mutex::new(cache),
            held: Mutex::new(HashMap::new()),
        }
    }

    /// A table kept in memory only (tests).
    pub fn in_memory() -> Self {
        Bindings {
            store: Store::Memory,
            cache: Mutex::new(empty()),
            held: Mutex::new(HashMap::new()),
        }
    }

    pub fn node_of(&self, device: &str) -> Option<String> {
        let c = self.lock();
        c.bindings
            .iter()
            .find(|b| b.device_id == device)
            .map(|b| b.pen_node_id.clone())
    }

    pub fn device_of(&self, node: &str) -> Option<String> {
        let c = self.lock();
        c.bindings
            .iter()
            .find(|b| b.pen_node_id == node)
            .map(|b| b.device_id.clone())
    }

    /// Trust on first use: bind the device to this node, or say why not. Never rebinds.
    /// The hold is checked under the table lock (table, then held, as in forget_device and rebind), so a forget can
    /// never fall between the hold check and the bind (pool cc-03 review of S16).
    pub fn check_and_bind(&self, device: &str, node: &str, now: &str) -> Result<(), Refusal> {
        let mut c = self.lock();
        {
            let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
            held.retain(|_, (_, until)| *until > std::time::Instant::now());
            if let Some((holder, _)) = held.get(device)
                && holder != node
            {
                return Err(Refusal::DeviceHeld {
                    holder: holder.clone(),
                });
            }
        }
        if let Some(b) = c.bindings.iter().find(|b| b.device_id == device) {
            return if b.pen_node_id == node {
                Ok(())
            } else {
                Err(Refusal::DeviceHeld {
                    holder: b.pen_node_id.clone(),
                })
            };
        }
        if let Some(b) = c.bindings.iter().find(|b| b.pen_node_id == node) {
            return Err(Refusal::NodeChanged {
                before: b.device_id.clone(),
            });
        }
        if c.bindings.len() >= 1000 {
            return Err(Refusal::Full);
        }
        let binding: MeshBinding = serde_json::from_value(serde_json::json!({
            "deviceId": device, "penNodeId": node, "firstSeenAt": now
        }))
        .map_err(|_| Refusal::Invalid)?;
        let at = c
            .bindings
            .partition_point(|b| b.device_id.as_str() < device);
        c.bindings.insert(at, binding);
        if let Err(e) = self.save(&c) {
            c.bindings.remove(at);
            tracing::warn!(%e, node, "a new machine binding could not be written; not made");
            return Err(Refusal::NotSaved);
        }
        Ok(())
    }

    /// Drop the binding of this device id (a machine row's "Forget device"); for [FORGET_HOLD] only the node that
    /// held it may bind it again. The node that held it, when there was one.
    pub fn forget_device(&self, device: &str) -> Option<String> {
        let mut c = self.lock();
        let at = c.bindings.iter().position(|b| b.device_id == device)?;
        let node = c.bindings.remove(at).pen_node_id;
        // a failed write keeps the forget in memory; after a restart the old binding is back (fail closed)
        if let Err(e) = self.save(&c) {
            tracing::warn!(%e, "a forgotten machine binding could not be written");
        }
        self.held.lock().unwrap_or_else(|p| p.into_inner()).insert(
            device.to_owned(),
            (node.clone(), std::time::Instant::now() + FORGET_HOLD),
        );
        Some(node)
    }

    /// The person trusts a refused node (its identity alert's "Forget device"): the device id it claimed is bound to it
    /// now, replacing the node that held it.
    pub fn rebind(&self, device: &str, node: &str, now: &str) -> bool {
        let mut c = self.lock();
        c.bindings
            .retain(|b| b.device_id != device && b.pen_node_id != node);
        let Ok(binding) = serde_json::from_value::<MeshBinding>(serde_json::json!({
            "deviceId": device, "penNodeId": node, "firstSeenAt": now
        })) else {
            return false;
        };
        let at = c
            .bindings
            .partition_point(|b| b.device_id.as_str() < device);
        c.bindings.insert(at, binding);
        // a failed write keeps the trust in memory; after a restart the former holder is back (fail closed)
        if let Err(e) = self.save(&c) {
            tracing::warn!(%e, "a trusted machine binding could not be written");
        }
        self.held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(device);
        true
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MeshCache> {
        self.cache.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn save(&self, cache: &MeshCache) -> std::io::Result<()> {
        let path = match &self.store {
            Store::Memory => return Ok(()),
            Store::Broken => {
                return Err(std::io::Error::other("the mesh cache file is unreadable"));
            }
            Store::File(path) => path,
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let bytes = serde_json::to_vec_pretty(cache).map_err(std::io::Error::other)?;
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, path)
        };
        write()
    }
}

fn empty() -> MeshCache {
    serde_json::from_value(serde_json::json!({"machines": []})).expect("an empty mesh cache")
}

/// Identity alerts, in host memory only, keyed by the refused Pen node; each remembers which device id the node
/// claimed (host-side, for trust_machine), why it was refused, and the holder: the machine this host has bound to
/// that device id, from its own list (never from the refused peer).
#[derive(Default)]
pub struct IdentityAlerts {
    by_node: Mutex<BTreeMap<String, Raised>>,
}

#[derive(Debug, Clone)]
struct Raised {
    claimed: String,
    reason: Refusal,
    holder: Option<MachineRef>,
}

impl IdentityAlerts {
    pub fn raise(&self, node: &str, claimed: &str, reason: Refusal, holder: Option<MachineRef>) {
        self.lock().insert(
            node.to_owned(),
            Raised {
                claimed: claimed.to_owned(),
                reason,
                holder,
            },
        );
    }
    pub fn clear(&self, node: &str) -> Option<String> {
        self.lock().remove(node).map(|r| r.claimed)
    }
    pub fn claimed(&self, node: &str) -> Option<String> {
        self.lock().get(node).map(|r| r.claimed.clone())
    }
    /// The alerts, sorted by key (FleetSnapshot.alerts).
    pub fn list(&self) -> Vec<FleetAlert> {
        self.lock()
            .iter()
            .filter_map(|(node, r)| identity_alert(node, &r.reason, r.holder.clone()))
            .collect()
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Raised>> {
        self.by_node.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The identity alert for a refused node: fixed text for its one reason, the node id, the host-known holder; never
/// anything the peer sent.
pub fn identity_alert(
    node: &str,
    reason: &Refusal,
    holder: Option<MachineRef>,
) -> Option<FleetAlert> {
    let machine: MachineRef =
        serde_json::from_value(serde_json::json!({"nodeId": node, "name": UNKNOWN_MACHINE}))
            .ok()?;
    let detail = match reason {
        Refusal::DeviceHeld { .. } => {
            "Refused: the device id it named is bound to another Pen node"
        }
        Refusal::NodeChanged { .. } => "Refused: this Pen node named a different device id before",
        Refusal::Full => "Refused: this host holds the most machines it can bind",
        Refusal::NotSaved | Refusal::Invalid => return None,
    };
    Some(FleetAlert {
        kind: FleetAlertKind::Identity,
        tone: FleetAlertTone::Destructive,
        machine,
        key: format!("{node}:identity"),
        label: UNKNOWN_MACHINE.to_owned(),
        detail: detail.to_owned(),
        action: None,
        lines: None,
        holder,
    })
}

/// What trust_machine did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Done,
    NoAlert,
    Changed,
}

/// What a checked hello leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Link(MachineRef),
    Refused(Refusal),
}

/// Checks a hello from Pen node `node` against the table (binding it when it is new) and records or clears the alert.
pub fn decide(
    bindings: &Bindings,
    alerts: &IdentityAlerts,
    node: &str,
    hello: &PeerHello,
    now: &str,
    holder_name: impl Fn(&str) -> Option<String>,
) -> Decision {
    match bindings.check_and_bind(&hello.machine.node_id, node, now) {
        Ok(()) => {
            alerts.clear(node);
            Decision::Link(hello.machine.clone())
        }
        Err(refusal) => {
            match &refusal {
                Refusal::DeviceHeld { holder } => {
                    tracing::warn!(node, holder = %holder, "mesh hello refused: its device id is bound to another Pen node")
                }
                Refusal::NodeChanged { .. } => {
                    tracing::warn!(
                        node,
                        "mesh hello refused: this Pen node presented another device id before"
                    )
                }
                Refusal::Full => {
                    tracing::warn!(node, "mesh hello refused: the binding table is full")
                }
                // logged where they happen; not an identity problem, so no alert
                Refusal::NotSaved => return Decision::Refused(refusal),
                Refusal::Invalid => {
                    tracing::warn!(node, "mesh hello refused: it does not make a valid binding");
                    return Decision::Refused(refusal);
                }
            }
            // the holder: the machine bound to the claimed device id, named from this host's own member list
            let claimed = &hello.machine.node_id;
            let holder = match &refusal {
                Refusal::DeviceHeld { holder } => holder_name(holder).and_then(|name| {
                    serde_json::from_value(serde_json::json!({"nodeId": claimed, "name": name}))
                        .ok()
                }),
                _ => None,
            };
            alerts.raise(node, claimed, refusal.clone(), holder);
            Decision::Refused(refusal)
        }
    }
}

/// The Pen binary of a channel: on PATH, else `~/.local/bin`.
pub fn pen_binary(channel: PenChannel) -> Option<PathBuf> {
    let name = match channel {
        PenChannel::Release => "goat2-pen",
        PenChannel::Dev => "goat2-dev-pen",
    };
    let on_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    });
    on_path.or_else(|| {
        let p = PathBuf::from(std::env::var_os("HOME")?)
            .join(".local/bin")
            .join(name);
        p.is_file().then_some(p)
    })
}

/// Transport opening one authenticated Pen 2 service stream to a mesh member.
/// Production uses [PenServiceTransport] (`goat2-pen pipe`); tests inject an in-process duplex/loopback peer.
pub type TransportFuture = Pin<Box<dyn Future<Output = Result<PeerIo, LinkError>> + Send>>;

pub trait PeerTransport: Send + Sync + 'static {
    fn open(&self, target: ServiceTarget) -> TransportFuture;
}

/// Production Pen 2 service transport (`goat2-pen pipe ... @goat2`).
pub struct PenServiceTransport {
    node: PenNode,
    binary: PathBuf,
}

impl PenServiceTransport {
    pub fn new(node: PenNode, binary: PathBuf) -> Self {
        Self { node, binary }
    }
}

impl PeerTransport for PenServiceTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let node = self.node.clone();
        let binary = self.binary.clone();
        Box::pin(async move {
            let stream = open_service(&node, &binary, &target, crate::pen_service::SERVICE)
                .await
                .map_err(|_| LinkError::Unreachable)?;
            Ok(Box::pin(stream) as PeerIo)
        })
    }
}

/// Wake callback called whenever fleet-visible state (members, links, alerts, status) changes.
pub type ChangeHook = Arc<dyn Fn() + Send + Sync>;

/// Why `open_machine` or `set_machine_interest` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineOpError {
    /// Device id is unknown, unbound, or belongs to a node not currently in the mesh.
    NotFound,
    /// Unknown/unsupported `MachineInterest` level.
    InvalidInterest,
    /// Remote peer failed Pen 2 identity verification.
    IdentityMismatch,
    /// Remote peer protocol version does not overlap ours.
    VersionMismatch,
    /// Remote peer could not be reached within the bounded connect wait.
    Unreachable,
}

/// Why a Pen 2 `host.status` peer RPC failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerStatusError {
    NotFound,
    Ambiguous,
    IdentityMismatch,
    VersionMismatch,
    Unreachable(String),
    Unsupported(String),
}

/// One member's card stream over Pen: dial its service goat2, check its hello names the bound device id, subscribe.
pub struct PenCardSource {
    transport: Arc<dyn PeerTransport>,
    target: ServiceTarget,
    device: String,
    alerts: Arc<IdentityAlerts>,
    pen_links: Weak<PenLinks>,
}

/// Active card stream wrapper that reports disconnect immediately on drop.
pub struct PenCardConn {
    inner: WsConn<PeerIo>,
    pen_links: Weak<PenLinks>,
    pen_node_id: String,
    conn_gen: u64,
}

impl Drop for PenCardConn {
    fn drop(&mut self) {
        if let Some(links) = self.pen_links.upgrade() {
            links.on_link_disconnected(&self.pen_node_id, self.conn_gen);
        }
    }
}

impl CardConn for PenCardConn {
    async fn next(&mut self) -> Option<SourceFrame> {
        self.inner.next().await
    }
}

impl CardSource for PenCardSource {
    type Conn = PenCardConn;

    async fn open(
        &mut self,
        after: Option<(goat2_contracts::Epoch, u64)>,
    ) -> Result<Self::Conn, LinkError> {
        let mut socket = dial_path(&self.transport, &self.target, PEER_CARDS_PATH).await?;
        let check = HelloCheck {
            expect_device: Some(self.device.clone()),
        };
        match read_hello(&mut socket, &check).await {
            Ok(hello) => {
                let conn = start_cards(socket, after).await?;
                let conn_gen = if let Some(links) = self.pen_links.upgrade() {
                    links.on_link_connected(&self.target.node_id, &self.device, hello)
                } else {
                    0
                };
                Ok(PenCardConn {
                    inner: conn,
                    pen_links: self.pen_links.clone(),
                    pen_node_id: self.target.node_id.clone(),
                    conn_gen,
                })
            }
            Err(HelloError::Identity) => {
                tracing::warn!(node = %self.target.node_id, "mesh hello refused: the node named another device id");
                self.alerts.raise(
                    &self.target.node_id,
                    &self.device,
                    Refusal::NodeChanged {
                        before: self.device.clone(),
                    },
                    None,
                );
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_link_identity_refused(&self.target.node_id);
                }
                Err(LinkError::Refused)
            }
            Err(HelloError::Version) => {
                tracing::warn!(node = %self.target.node_id, "mesh hello refused: protocol version mismatch");
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_link_version_mismatch(&self.target.node_id);
                }
                Err(LinkError::Refused)
            }
            Err(_) => Err(LinkError::Refused),
        }
    }
}

async fn dial_path(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
    let stream = transport.open(target.clone()).await?;
    tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        stream,
        Some(crate::remote_links::ws_config()),
    )
    .await
    .map(|(s, _)| s)
    .map_err(|_| LinkError::Refused)
}

#[derive(Default)]
struct InterestState {
    /// Per UI connection explicit interest (`Focus` or `Visible`; `Summary` clears the entry).
    by_conn: HashMap<u64, HashMap<String, MachineInterest>>,
    /// Per UI connection up to [MAX_OPENED_PER_CONN] most recently opened device ids (newest last).
    opened_by_conn: HashMap<u64, Vec<String>>,
}

fn interest_rank(level: &MachineInterest) -> u8 {
    match level {
        MachineInterest::Focus => 3,
        MachineInterest::Visible => 2,
        MachineInterest::Summary => 1,
        MachineInterest::Unknown(_) => 0,
    }
}

impl InterestState {
    /// Record an `open_machine` call for `conn_id` on `device_id`.
    fn record_open(&mut self, conn_id: u64, device_id: &str) {
        let opened = self.opened_by_conn.entry(conn_id).or_default();
        opened.retain(|d| d != device_id);
        opened.push(device_id.to_owned());
        if opened.len() > MAX_OPENED_PER_CONN {
            let excess = opened.len() - MAX_OPENED_PER_CONN;
            opened.drain(0..excess);
        }
    }

    /// Record a `set_machine_interest` call for `conn_id` on `device_id`.
    /// Setting `Summary` removes elevated interest and clears any open pin for that device on this connection.
    fn set_interest(&mut self, conn_id: u64, device_id: &str, level: MachineInterest) {
        match level {
            MachineInterest::Focus | MachineInterest::Visible => {
                self.by_conn
                    .entry(conn_id)
                    .or_default()
                    .insert(device_id.to_owned(), level);
            }
            MachineInterest::Summary | MachineInterest::Unknown(_) => {
                if let Some(map) = self.by_conn.get_mut(&conn_id) {
                    map.remove(device_id);
                    if map.is_empty() {
                        self.by_conn.remove(&conn_id);
                    }
                }
                if let Some(opened) = self.opened_by_conn.get_mut(&conn_id) {
                    opened.retain(|d| d != device_id);
                    if opened.is_empty() {
                        self.opened_by_conn.remove(&conn_id);
                    }
                }
            }
        }
    }

    /// Remove all interests and opened pins held by a disconnected UI connection.
    fn disconnect(&mut self, conn_id: u64) -> bool {
        let a = self.by_conn.remove(&conn_id).is_some();
        let b = self.opened_by_conn.remove(&conn_id).is_some();
        a || b
    }

    /// Fold all active UI connections by maximum level (`Focus > Visible > Summary`), including the
    /// two most recently opened machines per connection at least at `Visible`.
    fn folded(&self) -> BTreeMap<String, MachineInterest> {
        let mut out: BTreeMap<String, MachineInterest> = BTreeMap::new();
        for map in self.by_conn.values() {
            for (device, level) in map {
                let replace = out
                    .get(device)
                    .is_none_or(|cur| interest_rank(level) > interest_rank(cur));
                if replace {
                    out.insert(device.clone(), level.clone());
                }
            }
        }
        for opened in self.opened_by_conn.values() {
            for device in opened {
                let replace = out.get(device).is_none_or(|cur| {
                    interest_rank(&MachineInterest::Visible) > interest_rank(cur)
                });
                if replace {
                    out.insert(device.clone(), MachineInterest::Visible);
                }
            }
        }
        out
    }
}

/// Per-peer relay/direct transport telemetry state.
///
/// Keeps monotonic byte totals separate from the currently active local link transport path
/// (`Option<MachinePath>`) so reconnecting a peer never inflates active connection counts,
/// disconnecting clears `active_path` and `active_relay_url`, and unverified remote self-reports
/// (`reported_relay_url`) never mark a locally direct link as relayed.
#[derive(Debug, Clone, Default)]
struct PeerRelayState {
    bytes_in: u64,
    bytes_out: u64,
    active_path: Option<MachinePath>,
    active_relay_url: Option<String>,
    reported_relay_url: Option<String>,
}

impl PeerRelayState {
    fn to_counters(&self) -> RelayTrafficCounters {
        let (direct_connections, relayed_connections, active_relay_url) = match &self.active_path {
            Some(MachinePath::Direct) => (1, 0, None),
            Some(MachinePath::Relay) => (0, 1, self.active_relay_url.clone()),
            Some(MachinePath::Unknown(_)) | None => (0, 0, None),
        };
        RelayTrafficCounters {
            bytes_in: self.bytes_in,
            bytes_out: self.bytes_out,
            relayed_connections,
            direct_connections,
            active_relay_url,
        }
    }
}

/// Every member's link for one Pen service run (dropped with the run: links and tasks stop).
pub struct PenLinks {
    transport: Arc<dyn PeerTransport>,
    self_id: String,
    links: Arc<RemoteLinks>,
    bindings: Arc<Bindings>,
    alerts: Arc<IdentityAlerts>,
    on_change: Option<ChangeHook>,
    interests: Mutex<InterestState>,
    /// Folded wanted machines keyed by Pen node id (docs/design/remote-commands.md §1).
    wanted_tx: watch::Sender<BTreeMap<String, MachineInterest>>,
    /// Monotonic tick woken on any member connect/disconnect/status/binding change.
    state_tx: watch::Sender<u64>,
    members: Mutex<HashMap<String, Member>>,
    /// Per-Pen-node relay and direct transport telemetry state.
    relay_counters: Mutex<BTreeMap<String, PeerRelayState>>,
    /// Per-device drain states observed from peer status or updated locally.
    drain_states: Mutex<BTreeMap<String, DrainState>>,
}

struct Member {
    info: SnapshotMember,
    task: tokio::task::JoinHandle<()>,
    connected: bool,
    conn_gen: u64,
    last_hello: Option<PeerHello>,
    last_seen_at: Option<String>,
    last_status: Option<PeerHostStatus>,
    version_mismatch: bool,
    status_task: Option<tokio::task::JoinHandle<()>>,
}

impl PenLinks {
    pub fn new(
        node: PenNode,
        binary: PathBuf,
        self_id: String,
        links: Arc<RemoteLinks>,
        bindings: Arc<Bindings>,
        alerts: Arc<IdentityAlerts>,
    ) -> Arc<Self> {
        Self::with_transport(
            Arc::new(PenServiceTransport::new(node, binary)),
            self_id,
            links,
            bindings,
            alerts,
            None,
        )
    }

    pub fn with_on_change(
        node: PenNode,
        binary: PathBuf,
        self_id: String,
        links: Arc<RemoteLinks>,
        bindings: Arc<Bindings>,
        alerts: Arc<IdentityAlerts>,
        on_change: Option<ChangeHook>,
    ) -> Arc<Self> {
        Self::with_transport(
            Arc::new(PenServiceTransport::new(node, binary)),
            self_id,
            links,
            bindings,
            alerts,
            on_change,
        )
    }

    pub fn with_transport(
        transport: Arc<dyn PeerTransport>,
        self_id: String,
        links: Arc<RemoteLinks>,
        bindings: Arc<Bindings>,
        alerts: Arc<IdentityAlerts>,
        on_change: Option<ChangeHook>,
    ) -> Arc<Self> {
        Arc::new(PenLinks {
            transport,
            self_id,
            links,
            bindings,
            alerts,
            on_change,
            interests: Mutex::new(InterestState::default()),
            wanted_tx: watch::channel(BTreeMap::new()).0,
            state_tx: watch::channel(0u64).0,
            members: Mutex::new(HashMap::new()),
            relay_counters: Mutex::new(BTreeMap::new()),
            drain_states: Mutex::new(BTreeMap::new()),
        })
    }

    /// Record inbound/outbound traffic bytes for a Pen node, optionally noting a locally confirmed
    /// active relay URL (never overrides a link whose local path is already confirmed direct).
    pub fn record_relay_traffic(
        &self,
        pen_node_id: &str,
        bytes_in: u64,
        bytes_out: u64,
        relay_url: Option<String>,
    ) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        entry.bytes_in = entry.bytes_in.saturating_add(bytes_in);
        entry.bytes_out = entry.bytes_out.saturating_add(bytes_out);
        if let Some(url) = relay_url.filter(|u| !u.trim().is_empty())
            && entry.active_path != Some(MachinePath::Direct)
        {
            entry.active_path = Some(MachinePath::Relay);
            entry.active_relay_url = Some(url);
        }
    }

    /// Record whether a Pen node's active local transport link uses a relay or a direct path.
    /// Reconnecting the same peer updates its current path in place without inflating active
    /// connection counts.
    pub fn record_connection_path(
        &self,
        pen_node_id: &str,
        relayed: bool,
        relay_url: Option<String>,
    ) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        if relayed {
            entry.active_path = Some(MachinePath::Relay);
            entry.active_relay_url = relay_url.filter(|u| !u.trim().is_empty());
        } else {
            entry.active_path = Some(MachinePath::Direct);
            entry.active_relay_url = None;
        }
    }

    /// Clear a Pen node's active transport path and active relay URL on disconnect while keeping
    /// its monotonic `bytes_in` / `bytes_out` counters intact.
    pub fn record_connection_disconnected(&self, pen_node_id: &str) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = map.get_mut(pen_node_id) {
            entry.active_path = None;
            entry.active_relay_url = None;
        }
    }

    /// Store an unverified relay URL self-reported by a remote peer without mutating the local
    /// transport link's `active_path` or `active_relay_url`.
    pub fn record_reported_relay_url(&self, pen_node_id: &str, relay_url: Option<String>) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        entry.reported_relay_url = relay_url.filter(|u| !u.trim().is_empty());
    }

    /// Return the currently active local transport path for `pen_node_id`, if connected.
    pub fn active_path_for_node(&self, pen_node_id: &str) -> Option<MachinePath> {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|entry| entry.active_path.clone())
    }

    /// Return the last unverified relay URL self-reported by `pen_node_id`, if any.
    pub fn reported_relay_url_for_node(&self, pen_node_id: &str) -> Option<String> {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|entry| entry.reported_relay_url.clone())
    }

    /// Return relay/direct traffic counters tracked for a specific Pen node id.
    pub fn relay_counters_for_node(&self, pen_node_id: &str) -> RelayTrafficCounters {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .map(PeerRelayState::to_counters)
            .unwrap_or_default()
    }

    /// Return relay/direct traffic counters tracked for a bound device id.
    pub fn relay_counters_for_device(&self, device_id: &str) -> RelayTrafficCounters {
        let map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(node_id) = self.bindings.node_of(device_id)
            && let Some(entry) = map.get(&node_id)
        {
            return entry.to_counters();
        }
        map.get(device_id)
            .map(PeerRelayState::to_counters)
            .unwrap_or_default()
    }

    /// Return aggregate relay/direct traffic counters summed across all tracked peers.
    pub fn aggregate_relay_counters(&self) -> RelayTrafficCounters {
        let map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut total = RelayTrafficCounters::default();
        for entry in map.values() {
            total.merge(&entry.to_counters());
        }
        total
    }

    /// Return the known [DrainState] for `device_id` (explicit state, else last reported status,
    /// else [DrainState::Active]).
    pub fn machine_drain_state(&self, device_id: &str) -> DrainState {
        if let Some(state) = self
            .drain_states
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(device_id)
            .copied()
        {
            return state;
        }
        self.cached_host_status(device_id)
            .and_then(|s| s.drain_state)
            .unwrap_or(DrainState::Active)
    }

    /// Set the tracked [DrainState] for `device_id` and wake fleet subscribers.
    pub fn set_machine_drain_state(&self, device_id: &str, state: DrainState) {
        {
            let mut map = self.drain_states.lock().unwrap_or_else(|p| p.into_inner());
            if state == DrainState::Active {
                map.remove(device_id);
            } else {
                map.insert(device_id.to_owned(), state);
            }
        }
        self.notify_change();
    }

    /// Project all bound current mesh members with their [DrainState] and [RelayTrafficCounters].
    pub fn fleet_machine_telemetry(&self) -> Vec<FleetMachineTelemetry> {
        self.fleet_machines()
            .into_iter()
            .map(|machine| {
                let device_id = machine.status.machine.node_id.clone();
                let drain_state = self.machine_drain_state(&device_id);
                let relay = self.relay_counters_for_device(&device_id);
                goat2_fleet::project_fleet_machine_telemetry(&machine, drain_state, Some(relay))
            })
            .collect()
    }

    /// Observe the folded wanted Pen nodes (`Focus` / `Visible` / recently opened).
    pub fn watch_wanted(&self) -> watch::Receiver<BTreeMap<String, MachineInterest>> {
        self.wanted_tx.subscribe()
    }

    /// Observe the current folded interest level for a device id (defaults to `Summary`).
    pub fn interest_level(&self, device_id: &str) -> MachineInterest {
        let folded = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .folded();
        folded
            .get(device_id)
            .cloned()
            .unwrap_or(MachineInterest::Summary)
    }

    /// Follow the mesh's members: a new member gets its probe task, one that left loses its link and alert (its binding
    /// stays, see the module doc).
    pub fn sync(self: &Arc<Self>, members: &[SnapshotMember]) {
        let gone = {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let now: HashMap<&str, &SnapshotMember> = members
                .iter()
                .filter(|m| m.node_id != self.self_id)
                .map(|m| (m.node_id.as_str(), m))
                .collect();
            let gone: Vec<String> = held
                .keys()
                .filter(|n| !now.contains_key(n.as_str()))
                .cloned()
                .collect();
            for node in &gone {
                if let Some(m) = held.remove(node) {
                    m.task.abort();
                    if let Some(st) = m.status_task {
                        st.abort();
                    }
                }
                if let Some(device) = self.bindings.device_of(node) {
                    self.links.remove(&device);
                }
                self.alerts.clear(node);
            }
            for (node, info) in now {
                if let Some(existing) = held.get_mut(node) {
                    existing.info = info.clone();
                } else {
                    let task = tokio::spawn(member(Arc::downgrade(self), info.clone()));
                    held.insert(
                        node.to_owned(),
                        Member {
                            info: info.clone(),
                            task,
                            connected: false,
                            conn_gen: 0,
                            last_hello: None,
                            last_seen_at: None,
                            last_status: None,
                            version_mismatch: false,
                            status_task: None,
                        },
                    );
                }
            }
            gone
        };
        for node in gone {
            self.record_connection_disconnected(&node);
        }
        self.reconcile_links();
        self.notify_change();
    }

    /// `open_machine`: authorize `device_id`, record it in `conn_id`'s recently opened list, connect or
    /// reuse its authenticated Pen 2 peer link, and wait (bounded) for it to transition to connected.
    pub async fn open_machine(
        self: &Arc<Self>,
        conn_id: u64,
        conn_alive: Option<&Arc<AtomicBool>>,
        device_id: &str,
    ) -> Result<(), MachineOpError> {
        let (pen_node_id, _info) = self
            .resolve_authorized_member(device_id)
            .ok_or(MachineOpError::NotFound)?;
        let already_linked = self.links.has_link(device_id);
        {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            interests.record_open(conn_id, device_id);
        }
        // Subscribe to state changes BEFORE reconciling so we never miss a fast connect transition.
        let mut state_rx = self.state_tx.subscribe();
        state_rx.borrow_and_update();
        self.reconcile_links();
        self.notify_change();

        // Already connected -> reuse the authenticated link immediately; fetch status if missing.
        if self.is_member_connected(&pen_node_id) {
            if self.cached_status(&pen_node_id).is_none() {
                let _ = self
                    .fetch_host_status_for_member(&pen_node_id, device_id)
                    .await;
            }
            return Ok(());
        }

        // If a link task ALREADY existed before this open_machine call and is backing off (not connected),
        // wake it immediately without tearing down its feed or losing its card cursor.
        if already_linked && !self.links.is_connected(device_id) {
            self.links.nudge(device_id);
        }

        let deadline = tokio::time::Instant::now() + OPEN_MACHINE_TIMEOUT;
        loop {
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            if self.is_member_connected(&pen_node_id) {
                let _ = self
                    .fetch_host_status_for_member(&pen_node_id, device_id)
                    .await;
                self.notify_change();
                return Ok(());
            }
            if self.alerts.claimed(&pen_node_id).is_some() {
                return Err(MachineOpError::IdentityMismatch);
            }
            if self.is_version_mismatch(&pen_node_id) {
                return Err(MachineOpError::VersionMismatch);
            }
            if !self.has_member(&pen_node_id) {
                return Err(MachineOpError::NotFound);
            }
            match tokio::time::timeout_at(deadline, state_rx.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) | Err(_) => return Err(MachineOpError::Unreachable),
            }
        }
    }

    /// `set_machine_interest`: validate `level` and `device_id`, fold interest across UI connections,
    /// and subscribe or unsubscribe the Pen 2 link + status monitor cleanly.
    pub fn set_machine_interest(
        self: &Arc<Self>,
        conn_id: u64,
        conn_alive: Option<&Arc<AtomicBool>>,
        device_id: &str,
        level: MachineInterest,
    ) -> Result<(), MachineOpError> {
        if matches!(level, MachineInterest::Unknown(_)) {
            return Err(MachineOpError::InvalidInterest);
        }
        let (pen_node_id, _info) = self
            .resolve_authorized_member(device_id)
            .ok_or(MachineOpError::NotFound)?;
        let already_linked = self.links.has_link(device_id);
        {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            interests.set_interest(conn_id, device_id, level.clone());
        }
        self.reconcile_links();
        // If elevated and a link ALREADY existed but is backing off, wake it immediately without detaching.
        if already_linked
            && matches!(level, MachineInterest::Focus | MachineInterest::Visible)
            && !self.is_member_connected(&pen_node_id)
        {
            self.links.nudge(device_id);
        }
        self.notify_change();
        Ok(())
    }

    /// Release all machine interests and open pins held by a UI connection that closed.
    pub fn disconnect_ui(self: &Arc<Self>, conn_id: u64) {
        let changed = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .disconnect(conn_id);
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Resolve a user/MCP `host` target (bound device id, bound Pen node id, or unique bound member name)
    /// to `(pen_node_id, device_id)`. Never resolves unbound or non-member machines.
    pub fn resolve_host_target(&self, query: &str) -> Result<(String, String), PeerStatusError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(PeerStatusError::NotFound);
        }
        // 1. Exact match by bound device id.
        if let Some(node_id) = self.bindings.node_of(q)
            && self.has_member(&node_id)
        {
            return Ok((node_id, q.to_owned()));
        }
        // 2. Exact match by Pen node id (must be both a current member and bound).
        if self.has_member(q)
            && let Some(device_id) = self.bindings.device_of(q)
        {
            return Ok((q.to_owned(), device_id));
        }
        // 3. Unique case-insensitive match by member name among bound current members.
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut matches: Vec<(String, String)> = Vec::new();
        for (node_id, m) in held.iter() {
            if m.info.name.eq_ignore_ascii_case(q)
                && let Some(device_id) = self.bindings.device_of(node_id)
            {
                matches.push((node_id.clone(), device_id));
            }
        }
        drop(held);
        match matches.len() {
            0 => Err(PeerStatusError::NotFound),
            1 => Ok(matches.pop().expect("len 1")),
            _ => Err(PeerStatusError::Ambiguous),
        }
    }

    /// List all currently authorized bound remote machines as `(pen_node_id, device_id, name)`.
    pub fn bound_members(&self) -> Vec<(String, String, String)> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        for (node_id, m) in held.iter() {
            if let Some(device_id) = self.bindings.device_of(node_id) {
                out.push((node_id.clone(), device_id, m.info.name.clone()));
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    /// Return the last cached [PeerHostStatus] for a bound device id, if any.
    pub fn cached_host_status(&self, device_id: &str) -> Option<PeerHostStatus> {
        let pen_node_id = self.bindings.node_of(device_id)?;
        self.cached_status(&pen_node_id)
    }

    /// Fetch live [PeerHostStatus] over Pen 2 for `query` (device id, Pen node id, or unique member name).
    pub async fn fetch_host_status(
        self: &Arc<Self>,
        query: &str,
    ) -> Result<(String, PeerHostStatus), PeerStatusError> {
        let (pen_node_id, device_id) = self.resolve_host_target(query)?;
        let status = self
            .fetch_host_status_for_member(&pen_node_id, &device_id)
            .await?;
        Ok((device_id, status))
    }

    /// Fetch live [PeerHostStatus] over Pen 2 for a specific authorized `(pen_node_id, device_id)`.
    pub async fn fetch_host_status_for_member(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        let target = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            ServiceTarget {
                node_id: m.info.node_id.clone(),
                noise_pub: m.info.noise_pub.clone(),
            }
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id) {
            return Err(PeerStatusError::NotFound);
        }
        let deadline = tokio::time::Instant::now() + HOST_STATUS_RPC_TIMEOUT;
        let run = async {
            let _slot = self.links.gate().admit(DialRank::Direct).await;
            let mut socket = dial_path(&self.transport, &target, PEER_HOST_STATUS_PATH)
                .await
                .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
            let check = HelloCheck {
                expect_device: Some(device_id.to_owned()),
            };
            let hello = match read_hello(&mut socket, &check).await {
                Ok(hello) => hello,
                Err(HelloError::Identity) => {
                    tracing::warn!(node = %pen_node_id, "host_status peer hello refused: device id mismatch");
                    self.alerts.raise(
                        pen_node_id,
                        device_id,
                        Refusal::NodeChanged {
                            before: device_id.to_owned(),
                        },
                        None,
                    );
                    self.on_link_identity_refused(pen_node_id);
                    return Err(PeerStatusError::IdentityMismatch);
                }
                Err(HelloError::Version) => {
                    self.on_link_version_mismatch(pen_node_id);
                    return Err(PeerStatusError::VersionMismatch);
                }
                Err(e) => return Err(PeerStatusError::Unreachable(e.to_string())),
            };
            let payload_text = loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => break text,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => {
                        return Err(PeerStatusError::Unsupported(
                            "remote host closed before returning status".into(),
                        ));
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => {
                        return Err(PeerStatusError::Unreachable(e.to_string()));
                    }
                }
            };
            let payload_bytes = payload_text.len() as u64;
            let status: PeerHostStatus = serde_json::from_str(&payload_text).map_err(|_| {
                PeerStatusError::Unsupported(
                    "remote host returned an unreadable status payload".into(),
                )
            })?;
            // Defense-in-depth: payload machine id must match the bound device id verified in mesh_hello.
            if status.machine.node_id != device_id {
                tracing::warn!(node = %pen_node_id, "host_status payload machine id did not match bound device id");
                self.alerts.raise(
                    pen_node_id,
                    device_id,
                    Refusal::NodeChanged {
                        before: device_id.to_owned(),
                    },
                    None,
                );
                self.on_link_identity_refused(pen_node_id);
                return Err(PeerStatusError::IdentityMismatch);
            }
            let reported_relay_url = status
                .relay_telemetry
                .as_deref()
                .and_then(|t| t.active_relay_url.clone());
            // Record inbound status bytes without trusting an unverified remote self-report to
            // mark the local transport link as relayed.
            self.record_relay_traffic(pen_node_id, payload_bytes, 0, None);
            self.record_reported_relay_url(pen_node_id, reported_relay_url);
            if let Some(reported_drain) = status.drain_state {
                let mut map = self.drain_states.lock().unwrap_or_else(|p| p.into_inner());
                if reported_drain == DrainState::Active {
                    map.remove(device_id);
                } else {
                    map.insert(device_id.to_owned(), reported_drain);
                }
            }
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id) {
                    m.last_hello = Some(hello);
                    m.last_seen_at = Some(now);
                    m.last_status = Some(status.clone());
                    m.version_mismatch = false;
                }
            }
            self.notify_change();
            Ok(status)
        };
        tokio::time::timeout_at(deadline, run)
            .await
            .unwrap_or_else(|_| {
                Err(PeerStatusError::Unreachable(
                    "remote host status request timed out".into(),
                ))
            })
    }

    /// Fetch live [PeerHostUsage] over Pen 2 for a specific authorized `(pen_node_id, device_id)`.
    pub async fn fetch_host_usage_for_member(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<PeerHostUsage, PeerStatusError> {
        let target = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            ServiceTarget {
                node_id: m.info.node_id.clone(),
                noise_pub: m.info.noise_pub.clone(),
            }
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id) {
            return Err(PeerStatusError::NotFound);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let run = async {
            let _slot = self.links.gate().admit(DialRank::Direct).await;
            let mut socket = dial_path(&self.transport, &target, PEER_USAGE_PATH)
                .await
                .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
            let check = HelloCheck {
                expect_device: Some(device_id.to_owned()),
            };
            let hello = match read_hello(&mut socket, &check).await {
                Ok(hello) => hello,
                Err(HelloError::Identity) => {
                    tracing::warn!(node = %pen_node_id, "usage peer hello refused: device id mismatch");
                    self.alerts.raise(
                        pen_node_id,
                        device_id,
                        Refusal::NodeChanged {
                            before: device_id.to_owned(),
                        },
                        None,
                    );
                    self.on_link_identity_refused(pen_node_id);
                    return Err(PeerStatusError::IdentityMismatch);
                }
                Err(HelloError::Version) => {
                    self.on_link_version_mismatch(pen_node_id);
                    return Err(PeerStatusError::VersionMismatch);
                }
                Err(e) => return Err(PeerStatusError::Unreachable(e.to_string())),
            };
            if !hello.hello.capabilities.iter().any(|c| c == "usage") {
                return Err(PeerStatusError::Unsupported(
                    "remote host does not advertise usage capability".into(),
                ));
            }
            let payload_text = loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => break text,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => {
                        return Err(PeerStatusError::Unsupported(
                            "remote host closed before returning usage snapshot".into(),
                        ));
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => {
                        return Err(PeerStatusError::Unreachable(e.to_string()));
                    }
                }
            };
            let usage: PeerHostUsage = serde_json::from_str(&payload_text).map_err(|_| {
                PeerStatusError::Unsupported(
                    "remote host returned an unreadable usage payload".into(),
                )
            })?;
            if usage.machine.node_id != device_id {
                tracing::warn!(node = %pen_node_id, "usage payload machine id did not match bound device id");
                self.alerts.raise(
                    pen_node_id,
                    device_id,
                    Refusal::NodeChanged {
                        before: device_id.to_owned(),
                    },
                    None,
                );
                self.on_link_identity_refused(pen_node_id);
                return Err(PeerStatusError::IdentityMismatch);
            }
            Ok(usage)
        };
        tokio::time::timeout_at(deadline, run)
            .await
            .unwrap_or_else(|_| {
                Err(PeerStatusError::Unreachable(
                    "remote host usage request timed out".into(),
                ))
            })
    }

    /// Runs one bidirectional Pen 2 `/mesh/memory` sync round with a specific bound peer.
    pub async fn sync_memory_peer(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        peer_name: &str,
        memory: &crate::memory::MemoryService,
    ) -> crate::memory::links::PeerSyncOutcome {
        if !memory.is_sync_enabled() {
            return crate::memory::links::PeerSyncOutcome::Failed(
                "memory sync is disabled".to_owned(),
            );
        }
        let target = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return crate::memory::links::PeerSyncOutcome::Failed(
                    "peer is not in the mesh".to_owned(),
                );
            };
            ServiceTarget {
                node_id: m.info.node_id.clone(),
                noise_pub: m.info.noise_pub.clone(),
            }
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id) {
            return crate::memory::links::PeerSyncOutcome::Failed(
                "peer device binding mismatch".to_owned(),
            );
        }
        let _slot = self.links.gate().admit(DialRank::Direct).await;
        let socket = match dial_path(&self.transport, &target, PEER_MEMORY_PATH).await {
            Ok(s) => s,
            Err(err) => {
                return crate::memory::links::PeerSyncOutcome::Failed(err.to_string());
            }
        };
        crate::memory::links::run_client_sync_round(
            socket,
            memory,
            pen_node_id,
            device_id,
            peer_name,
        )
        .await
    }

    /// Syncs memory with every bound mesh member (or one specific `target_device_id`).
    pub async fn sync_memory_all(
        self: &Arc<Self>,
        memory: &crate::memory::MemoryService,
        target_device_id: Option<&str>,
    ) {
        if !memory.is_sync_enabled() {
            return;
        }
        let peers = self.bound_members();
        for (pen_node_id, device_id, name) in peers {
            if let Some(target) = target_device_id
                && target != device_id
            {
                continue;
            }
            let _ = self
                .sync_memory_peer(&pen_node_id, &device_id, &name, memory)
                .await;
        }
    }

    /// Project all bound current mesh members into [FleetMachine] entries for `FleetSnapshot`.
    pub fn fleet_machines(&self) -> Vec<FleetMachine> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut machines = Vec::new();
        for (node_id, m) in held.iter() {
            let Some(device_id) = self.bindings.device_of(node_id) else {
                continue;
            };
            let name = if m.info.name.trim().is_empty() {
                m.last_hello
                    .as_ref()
                    .map(|h| h.machine.name.clone())
                    .unwrap_or_else(|| device_id.clone())
            } else {
                m.info.name.clone()
            };
            let Some(machine) = goat2_fleet::machine_ref(&device_id, &name) else {
                continue;
            };
            let has_link = self.links.has_link(&device_id);
            let connected = m.connected && has_link;
            let state = if connected {
                MachineState::Online
            } else if m.version_mismatch {
                MachineState::UpdateNeeded
            } else if has_link {
                // Wanted/subscribed link currently disconnected.
                MachineState::Offline
            } else if m.info.online {
                MachineState::GoatOff
            } else {
                MachineState::Offline
            };
            let version = m
                .last_status
                .as_ref()
                .map(|s| s.server_version.clone())
                .or_else(|| m.last_hello.as_ref().map(|h| h.hello.host_version.clone()));
            let sample = m.last_status.as_ref().and_then(|s| s.sample.clone());
            let work = m.last_status.as_ref().and_then(|s| s.work.clone());
            let cached = (!connected && sample.is_some()).then_some(true);
            let path = connected.then(|| {
                self.active_path_for_node(node_id)
                    .unwrap_or(MachinePath::Direct)
            });
            machines.push(FleetMachine {
                status: MachineStatus {
                    machine,
                    state,
                    path,
                    direct_route: None,
                    last_seen_at: m.last_seen_at.clone(),
                    version,
                },
                sample,
                cached,
                work,
            });
        }
        machines.sort_by(|a, b| a.status.machine.node_id.cmp(&b.status.machine.node_id));
        machines
    }

    /// forget_machine: a bound device id drops its binding and link (its cards go with one scoped reset); only its own
    /// node may bind it again for [FORGET_HOLD], which its next hello does. Never moves a device id to another node.
    /// False when no such device id is bound.
    pub fn forget(self: &Arc<Self>, device: &str) -> bool {
        let Some(node) = self.bindings.forget_device(device) else {
            return false;
        };
        self.links.remove(device);
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(&node) {
                m.connected = false;
                m.last_hello = None;
                m.last_status = None;
                m.version_mismatch = false;
                if let Some(st) = m.status_task.take() {
                    st.abort();
                }
            }
        }
        self.record_connection_disconnected(&node);
        self.restart_members(&[node.as_str()]);
        self.notify_change();
        true
    }

    /// trust_machine: bind the device id the person saw to the refused node, if that is still what the node claims
    /// and the device id is still bound to another node (else Changed; NoAlert without an alert for the node).
    pub fn trust(self: &Arc<Self>, pen_node: &str, device: &str) -> Trust {
        let Some(claimed) = self.alerts.claimed(pen_node) else {
            return Trust::NoAlert;
        };
        let holder = self.bindings.node_of(device);
        if claimed != device || holder.is_none() || holder.as_deref() == Some(pen_node) {
            return Trust::Changed;
        }
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        self.bindings.rebind(device, pen_node, &now);
        self.alerts.clear(pen_node);
        self.links.remove(device);
        if let Some(former) = holder.as_deref() {
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                for id in [pen_node, former] {
                    if let Some(m) = held.get_mut(id) {
                        m.connected = false;
                        m.last_status = None;
                        m.version_mismatch = false;
                        if let Some(st) = m.status_task.take() {
                            st.abort();
                        }
                    }
                }
            }
            self.record_connection_disconnected(pen_node);
            self.record_connection_disconnected(former);
            self.restart_members(&[pen_node, former]);
        }
        self.reconcile_links();
        self.notify_change();
        Trust::Done
    }

    /// Reconcile active [RemoteLinks] and status monitors against the folded UI interest table.
    fn reconcile_links(self: &Arc<Self>) {
        let folded_by_device = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .folded();
        let mut wanted_by_node: BTreeMap<String, MachineInterest> = BTreeMap::new();
        let mut to_attach: Vec<(String, SnapshotMember)> = Vec::new();
        let mut to_detach: Vec<String> = Vec::new();
        let mut disconnected_nodes: Vec<String> = Vec::new();
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            for (node_id, m) in held.iter_mut() {
                let Some(device_id) = self.bindings.device_of(node_id) else {
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                    continue;
                };
                if let Some(level) = folded_by_device.get(&device_id)
                    && matches!(level, MachineInterest::Focus | MachineInterest::Visible)
                {
                    wanted_by_node.insert(node_id.clone(), level.clone());
                    if !self.links.has_link(&device_id) {
                        to_attach.push((device_id.clone(), m.info.clone()));
                    }
                    if m.status_task.is_none() {
                        let links = Arc::downgrade(self);
                        let nid = node_id.clone();
                        let did = device_id.clone();
                        m.status_task = Some(tokio::spawn(status_monitor(links, nid, did)));
                    }
                } else {
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                    if self.links.has_link(&device_id) {
                        to_detach.push(device_id);
                    }
                    if m.connected {
                        m.connected = false;
                        disconnected_nodes.push(node_id.clone());
                    }
                }
            }
        }
        for node_id in disconnected_nodes {
            self.record_connection_disconnected(&node_id);
        }
        self.wanted_tx.send_if_modified(|cur| {
            let changed = *cur != wanted_by_node;
            *cur = wanted_by_node;
            changed
        });
        for device_id in to_detach {
            self.links.remove(&device_id);
        }
        for (device_id, info) in to_attach {
            self.attach_link(&device_id, &info);
        }
    }

    fn attach_link(self: &Arc<Self>, device_id: &str, info: &SnapshotMember) {
        let Some(machine) = goat2_fleet::machine_ref(device_id, &info.name) else {
            return;
        };
        let target = ServiceTarget {
            node_id: info.node_id.clone(),
            noise_pub: info.noise_pub.clone(),
        };
        let source = PenCardSource {
            transport: self.transport.clone(),
            target,
            device: device_id.to_owned(),
            alerts: self.alerts.clone(),
            pen_links: Arc::downgrade(self),
        };
        if self.links.add(machine, source, DialRank::Direct).is_err() {
            tracing::warn!(node = %info.node_id, "a second link under one device id refused");
        }
    }

    fn on_link_connected(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        hello: PeerHello,
    ) -> u64 {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let conn_gen = {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get_mut(pen_node_id) else {
                return 0;
            };
            m.conn_gen = m.conn_gen.wrapping_add(1);
            m.connected = true;
            m.version_mismatch = false;
            m.last_hello = Some(hello);
            m.last_seen_at = Some(now);
            m.conn_gen
        };
        if self.active_path_for_node(pen_node_id) != Some(MachinePath::Relay) {
            self.record_connection_path(pen_node_id, false, None);
        }
        self.notify_change();
        // Trigger a fresh status fetch on every connect/reconnect so FleetSnapshot updates live.
        let this = self.clone();
        let nid = pen_node_id.to_owned();
        let did = device_id.to_owned();
        tokio::spawn(async move {
            let _ = this.fetch_host_status_for_member(&nid, &did).await;
        });
        conn_gen
    }

    fn on_link_disconnected(&self, pen_node_id: &str, conn_gen: u64) {
        let changed = {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id)
                && m.conn_gen == conn_gen
                && m.connected
            {
                m.connected = false;
                true
            } else {
                false
            }
        };
        if changed {
            self.record_connection_disconnected(pen_node_id);
            self.notify_change();
        }
    }

    fn on_link_identity_refused(&self, pen_node_id: &str) {
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id) {
                m.connected = false;
            }
        }
        self.record_connection_disconnected(pen_node_id);
        self.notify_change();
    }

    fn on_link_version_mismatch(&self, pen_node_id: &str) {
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id) {
                m.connected = false;
                m.version_mismatch = true;
            }
        }
        self.record_connection_disconnected(pen_node_id);
        self.notify_change();
    }

    fn resolve_authorized_member(&self, device_id: &str) -> Option<(String, SnapshotMember)> {
        let node_id = self.bindings.node_of(device_id)?;
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let info = held.get(&node_id)?.info.clone();
        Some((node_id, info))
    }

    fn has_member(&self, pen_node_id: &str) -> bool {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(pen_node_id)
    }

    fn is_member_connected(&self, pen_node_id: &str) -> bool {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .is_some_and(|m| m.connected)
    }

    fn is_version_mismatch(&self, pen_node_id: &str) -> bool {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .is_some_and(|m| m.version_mismatch)
    }

    fn cached_status(&self, pen_node_id: &str) -> Option<PeerHostStatus> {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|m| m.last_status.clone())
    }

    fn notify_change(&self) {
        self.state_tx.send_modify(|n| *n = n.wrapping_add(1));
        if let Some(hook) = &self.on_change {
            hook();
        }
    }

    /// Restart only these members' tasks (the nodes a forget or trust changed); other linked members keep their link.
    fn restart_members(self: &Arc<Self>, nodes: &[&str]) {
        let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        for (_, m) in held.iter_mut().filter(|(n, _)| nodes.contains(&n.as_str())) {
            m.task.abort();
            m.task = tokio::spawn(member(Arc::downgrade(self), m.info.clone()));
        }
    }

    /// Explicitly stop every background probe/status task and detach all remote links held by this
    /// Pen session (called on session end in `pen_service::ClearOnDrop` and on [Drop]).
    pub fn stop(&self) {
        let drained: Vec<(String, Member)> = {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.drain().collect()
        };
        for (node, m) in drained {
            m.task.abort();
            if let Some(st) = m.status_task {
                st.abort();
            }
            if let Some(device) = self.bindings.device_of(&node) {
                self.links.remove(&device);
            }
            self.record_connection_disconnected(&node);
        }
        self.wanted_tx.send_if_modified(|cur| {
            let changed = !cur.is_empty();
            cur.clear();
            changed
        });
        self.notify_change();
    }

    /// The member list's name for a Pen node (the holder of an identity alert).
    fn member_name(&self, node: &str) -> Option<String> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        held.get(node).map(|m| m.info.name.clone())
    }

    pub fn alerts(&self) -> Vec<FleetAlert> {
        self.alerts.list()
    }

    /// Resolve a remote peer by Pen `node_id`, bound `device_id`, or member `name` for Pen 2 RPC.
    ///
    /// Refuses any Pen node with an active identity alert or without an established TOFU device
    /// binding, so RPC dispatch never bypasses device-identity verification.
    pub fn resolve_peer(&self, host: &str) -> Option<ResolvedPenPeer> {
        let needle = host.trim();
        if needle.is_empty() {
            return None;
        }
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let matched = held
            .get(needle)
            .or_else(|| {
                self.bindings
                    .node_of(needle)
                    .and_then(|node_id| held.get(&node_id))
            })
            .or_else(|| {
                let mut exact = held.values().filter(|m| m.info.name == needle);
                let first = exact.next()?;
                if exact.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            })
            .or_else(|| {
                let mut ci = held
                    .values()
                    .filter(|m| m.info.name.eq_ignore_ascii_case(needle));
                let first = ci.next()?;
                if ci.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            })?;
        // Never dial an identity-refused or unbound Pen node (P1-4).
        if self.alerts.claimed(&matched.info.node_id).is_some() {
            return None;
        }
        let device = self.bindings.device_of(&matched.info.node_id)?;
        Some(ResolvedPenPeer {
            transport: self.transport.clone(),
            target: ServiceTarget {
                node_id: matched.info.node_id.clone(),
                noise_pub: matched.info.noise_pub.clone(),
            },
            expect_device: Some(device),
            peer_name: if matched.info.name.is_empty() {
                matched.info.node_id.clone()
            } else {
                matched.info.name.clone()
            },
        })
    }
}

/// Pen dial information for one resolved mesh member: the mesh's own [PeerTransport] (production:
/// [PenServiceTransport] on the "goat2" service; tests: their injected transport) and the member to open.
#[derive(Clone)]
pub struct ResolvedPenPeer {
    pub transport: Arc<dyn PeerTransport>,
    pub target: ServiceTarget,
    pub expect_device: Option<String>,
    pub peer_name: String,
}

impl std::fmt::Debug for ResolvedPenPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedPenPeer")
            .field("target", &self.target)
            .field("expect_device", &self.expect_device)
            .field("peer_name", &self.peer_name)
            .finish_non_exhaustive()
    }
}

impl Drop for PenLinks {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Periodically refreshes live [PeerHostStatus] while a remote machine has elevated UI interest.
/// Holds only a [Weak] reference so it never prevents [PenLinks] from dropping when a Pen session ends.
async fn status_monitor(links: Weak<PenLinks>, pen_node_id: String, device_id: String) {
    let mut tick = tokio::time::interval(STATUS_REFRESH_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let Some(links) = links.upgrade() else {
            return;
        };
        if links.is_member_connected(&pen_node_id) {
            let _ = links
                .fetch_host_status_for_member(&pen_node_id, &device_id)
                .await;
        }
    }
}

/// One member: learn and check its machine (a probe dial through the gate, unless its binding is known);
/// once bound, reconcile against UI interest (a refused member is tried again later and stays refused until forgotten).
/// Holds only a [Weak] reference across sleeps so it never prevents [PenLinks] from dropping.
async fn member(weak: Weak<PenLinks>, info: SnapshotMember) {
    let target = ServiceTarget {
        node_id: info.node_id.clone(),
        noise_pub: info.noise_pub.clone(),
    };
    let mut failures = 0u32;
    loop {
        let sleep_for = {
            let Some(links) = weak.upgrade() else {
                return;
            };
            if links.bindings.device_of(&info.node_id).is_some() {
                links.reconcile_links();
                links.notify_change();
                return;
            }
            let probe = async {
                let _slot = links.links.gate().admit(DialRank::Direct).await;
                let mut socket = dial_path(&links.transport, &target, PEER_CARDS_PATH)
                    .await
                    .ok()?;
                read_hello(&mut socket, &HelloCheck::default()).await.ok()
            };
            match probe.await {
                Some(hello) => {
                    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                    let names = |node: &str| links.member_name(node);
                    match decide(
                        &links.bindings,
                        &links.alerts,
                        &info.node_id,
                        &hello,
                        &now,
                        names,
                    ) {
                        Decision::Link(_) => {
                            {
                                let mut held =
                                    links.members.lock().unwrap_or_else(|p| p.into_inner());
                                if let Some(m) = held.get_mut(&info.node_id) {
                                    m.last_hello = Some(hello);
                                    m.last_seen_at = Some(now);
                                }
                            }
                            links.reconcile_links();
                            links.notify_change();
                            return;
                        }
                        Decision::Refused(_) => {
                            links.notify_change();
                            REFUSED_RETRY
                        }
                    }
                }
                None => {
                    failures = failures.saturating_add(1);
                    goat2_mesh::connect::retry_delay(f64::from(failures - 1), rand::random(), false)
                }
            }
        };
        tokio::time::sleep(sleep_for).await;
    }
}

#[cfg(test)]
#[path = "pen_links_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pen_links_integration_tests.rs"]
mod integration_tests;
