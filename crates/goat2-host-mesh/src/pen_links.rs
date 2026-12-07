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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, DirectRoute, FleetAlert, FleetAlertKind, FleetAlertTone, FleetMachine, HostFrame,
    MachineInterest, MachineLinkPhase, MachineLinkStatus, MachinePath, MachineRef, MachineState,
    MachineStatus, MeshBinding, MeshCache,
};
use goat2_fleet::admission::DrainState;
use goat2_fleet::{FleetMachineTelemetry, RelayTrafficCounters};
use goat2_mesh::connect::{DialRank, slots_for_mesh_size};
use goat2_mesh::link::{CardConn, CardSource, LinkError, SourceFrame};
use goat2_mesh::pen::{
    DirectClass, PathWatch, PenChannel, PenNode, PenPath, ServiceTarget, SnapshotMember,
};
use goat2_mesh::remote::AttachError;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

use crate::remote_links::{
    HelloCheck, HelloError, PeerHello, RemoteLinks, WsConn, read_hello, start_cards,
};
use crate::ws::peer::{
    MESH_CAP_MUX, PEER_CARDS_PATH, PEER_HOST_STATUS_PATH, PEER_MEMORY_PATH, PEER_MUX_PATH,
    PeerHostStatus, PeerHostUsage, PeerIo, PeerMuxOp, PeerMuxRequest, PeerMuxResponse,
    peer_usage_path,
};

/// A refused node is tried again this much later (it stays refused until its binding is forgotten).
const REFUSED_RETRY: Duration = Duration::from_secs(60);

/// Bounded wait for `open_machine` to establish an authenticated Pen 2 link to a remote peer.
const OPEN_MACHINE_TIMEOUT: Duration = Duration::from_secs(10);

/// Bounded wait for a single Pen 2 `host.status` peer RPC (strict per-peer deadline so dead peers never stall callers).
pub const HOST_STATUS_RPC_TIMEOUT: Duration = Duration::from_secs(3);

/// Minimum post-gate remote wait required before a caller timeout on `fetch_host_status_for_member`
/// may mark the peer `host_unreachable`. Prevents local `DialGate` / `dial_lock` waits, retries,
/// or legacy fallbacks that leave only milliseconds of caller budget from falsely poisoning a
/// healthy peer to `MachineState::GoatOff`.
const MIN_REMOTE_TIMEOUT_OBSERVATION: Duration = Duration::from_secs(2);

/// Periodic refresh cadence for live status of machines with active UI interest (`Focus`/`Visible`).
const STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(15);

/// Periodic reachability probe cadence for bound, Pen-online, unlinked peers (Summary or LRU-evicted),
/// so a dead GOAT host flips to `MachineState::GoatOff` and a late-starting GOAT host recovers to
/// `MachineState::Online` without keeping persistent links or pooled mux streams open.
const DEFAULT_UNLINKED_PROBE_INTERVAL: Duration = Duration::from_secs(15);

/// Most recently opened machines retained per UI connection (docs/design/remote-commands.md §1).
const MAX_OPENED_PER_CONN: usize = 2;

/// Default maximum concurrent active peer card links and pooled mux streams kept open at once (R5).
pub const DEFAULT_MAX_ACTIVE_LINKS: usize = 8;

/// Default extra card links, beyond [DEFAULT_MAX_ACTIVE_LINKS], kept for machines that a thread a person
/// has open launched children on (P0 remote dispatch visible: a coordinator on a 23-machine fleet launched onto
/// machines that lost the 8-slot race and its children never showed). The total stays bounded at
/// `max_active_links + max_child_links`.
pub const DEFAULT_MAX_CHILD_LINKS: usize = 8;

/// Default extra card links for machines whose last status shows running or waiting threads and that nothing else
/// links (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md F1: "if 100 machines are working at once, all 100 must
/// be visible"). One link per working machine, so the pool scales with the work, never with the fleet's idle size; card
/// links stay bounded at `max_active_links + max_child_links + max_work_links` (8 + 8 + 96 = 112, each one card
/// projection of at most [crate::remote_links::REMOTE_CARDS_CAP] cards), and pooled mux streams (status refresh, RPCs)
/// by the same number, so at most 224 Pen streams to other machines in all.
pub const DEFAULT_MAX_WORK_LINKS: usize = 96;

/// A machine counts as working for this long after a status last showed running or waiting threads, so a finished
/// thread's last card change still arrives and a machine between two turns does not flap its link.
pub const WORK_GRACE: Duration = Duration::from_secs(120);

/// Default idle duration after which non-Focus active links and pooled mux streams are evicted (R5).
pub const DEFAULT_IDLE_EVICT_AFTER: Duration = Duration::from_secs(120);

/// Configuration for R5 LRU capacity and idle eviction of Pen 2 links and multiplexed streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PenLinksConfig {
    pub max_active_links: usize,
    /// Extra links only for launched-child machines of open threads ([PenLinks::set_child_machines])
    /// that did not fit in `max_active_links`; 0 turns the extra pool off.
    pub max_child_links: usize,
    /// Extra links only for working machines (a status with running or waiting threads within [WORK_GRACE]) that
    /// did not fit in the other pools; 0 turns work-driven links off entirely (working machines are then wanted only
    /// when a UI, thread or host hold wants them).
    pub max_work_links: usize,
    pub idle_evict_after: Duration,
    /// Client-Gated Star (P0-2): when `true` (default), a headless host with zero active local
    /// UI/phone subscribers and no explicit machine interest/holds skips periodic unlinked probes
    /// and F1 work-driven auto-linking so idle workers never form an N*(N-1)*2 full mesh.
    pub client_gated: bool,
}

impl Default for PenLinksConfig {
    fn default() -> Self {
        Self {
            max_active_links: DEFAULT_MAX_ACTIVE_LINKS,
            max_child_links: DEFAULT_MAX_CHILD_LINKS,
            max_work_links: DEFAULT_MAX_WORK_LINKS,
            idle_evict_after: DEFAULT_IDLE_EVICT_AFTER,
            client_gated: true,
        }
    }
}

impl PenLinksConfig {
    /// Most card links and pooled mux streams open at once (0 = unbounded, as `max_active_links = 0`).
    fn total_links(&self) -> usize {
        if self.max_active_links == 0 {
            0
        } else {
            self.max_active_links + self.max_child_links + self.max_work_links
        }
    }
}

/// Telemetry for persistent multiplexed Pen 2 streams and R5 LRU evictions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PenMuxStats {
    pub dials: u64,
    pub reuses: u64,
    pub active_streams: usize,
    pub lru_evictions: u64,
}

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

    fn machine_enabled(&self, device: &str) -> Option<bool> {
        self.lock()
            .bindings
            .iter()
            .find(|b| b.device_id == device)
            .map(|b| b.extra.get("enabled") != Some(&serde_json::Value::Bool(false)))
    }

    fn set_enabled(
        &self,
        device: &str,
        enabled: bool,
    ) -> Result<(String, bool), MachineEnableError> {
        let mut c = self.lock();
        let at = c
            .bindings
            .iter()
            .position(|b| b.device_id == device)
            .ok_or(MachineEnableError::NotFound)?;
        let current = c.bindings[at].extra.get("enabled") != Some(&serde_json::Value::Bool(false));
        if current == enabled {
            return Ok((c.bindings[at].pen_node_id.clone(), false));
        }
        let old = c.bindings[at].extra.clone();
        if enabled {
            c.bindings[at].extra.remove("enabled");
        } else {
            c.bindings[at]
                .extra
                .insert("enabled".into(), serde_json::Value::Bool(false));
        }
        if let Err(e) = self.save(&c) {
            c.bindings[at].extra = old;
            return Err(MachineEnableError::Persist(e));
        }
        Ok((c.bindings[at].pen_node_id.clone(), true))
    }

    /// Every bound device id.
    pub fn devices(&self) -> Vec<String> {
        self.lock()
            .bindings
            .iter()
            .map(|b| b.device_id.clone())
            .collect()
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
                    tracing::warn!(
                        node,
                        holder = %holder,
                        device = %hello.machine.node_id,
                        "mesh hello refused: device id is already bound to another Pen node"
                    )
                }
                Refusal::NodeChanged { before } => {
                    tracing::warn!(
                        node,
                        before = %before,
                        device = %hello.machine.node_id,
                        "mesh hello refused: this Pen node presented another device id before"
                    )
                }
                Refusal::Full => {
                    tracing::warn!(
                        node,
                        device = %hello.machine.node_id,
                        "mesh hello refused: the binding table is full"
                    )
                }
                // logged where they happen; not an identity problem, so no alert
                Refusal::NotSaved => return Decision::Refused(refusal),
                Refusal::Invalid => {
                    tracing::warn!(
                        node,
                        device = %hello.machine.node_id,
                        "mesh hello refused: it does not make a valid binding"
                    );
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

/// The Pen binary of a channel: the copy beside the running goat2-host first (every release bundle ships
/// goat2-pen there: the server archive root, the desktop's resources/bin, the macOS app's Contents/Resources/bin),
/// then PATH, then `~/.local/bin`. On Windows the file is `goat2-pen.exe` (pen/install/install.ps1 puts a
/// standalone one in %LOCALAPPDATA%\Programs\goat2-pen, on PATH) and HOME is usually unset, so the name carries
/// EXE_SUFFIX and the home comes from home_dir (HOME, else USERPROFILE).
pub fn pen_binary(channel: PenChannel) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    resolve_pen_binary(
        &pen_binary_name(channel),
        exe_dir.as_deref(),
        std::env::var_os("PATH"),
        home_dir(),
    )
}

/// The Pen executable's file name for a channel (`goat2-pen`, `goat2-dev-pen`, plus `.exe` on Windows).
pub fn pen_binary_name(channel: PenChannel) -> String {
    let base = match channel {
        PenChannel::Release => "goat2-pen",
        PenChannel::Dev => "goat2-dev-pen",
    };
    format!("{base}{}", std::env::consts::EXE_SUFFIX)
}

/// [pen_binary] without the process environment, so tests can drive it.
fn resolve_pen_binary(
    name: &str,
    exe_dir: Option<&Path>,
    path_var: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(bundled) = exe_dir.map(|dir| dir.join(name)).filter(|p| p.is_file()) {
        return Some(bundled);
    }
    let on_path = path_var.and_then(|paths| {
        goat2_engine_api::path_env::executable_folders(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    });
    on_path.or_else(|| {
        let p = home?.join(".local").join("bin").join(name);
        p.is_file().then_some(p)
    })
}

/// The person's home: `HOME`, else `USERPROFILE` (Windows, where HOME is usually unset). Same rule as
/// `goat2_host_service::config::home_dir`, kept here so this crate does not depend on goat2-host-service.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))
        .map(PathBuf::from)
}

/// Transport opening one authenticated Pen 2 service stream to a mesh member.
/// Production uses [PenServiceTransport] (the Pen node's `service.dial`, else `goat2-pen pipe`); tests inject an
/// in-process duplex/loopback peer.
pub type TransportFuture = Pin<Box<dyn Future<Output = Result<PeerIo, LinkError>> + Send>>;

/// A stream with the path its session won, when the transport can tell (`goat2-pen pipe` from Pen 1.9 on).
pub type PathTransportFuture =
    Pin<Box<dyn Future<Output = Result<(PeerIo, Option<PathWatch>), LinkError>> + Send>>;

pub trait PeerTransport: Send + Sync + 'static {
    fn open(&self, target: ServiceTarget) -> TransportFuture;

    /// As [PeerTransport::open], with the path the stream's session won. A transport that cannot tell answers
    /// `None`, and the link's path stays unknown (never "direct").
    fn open_with_path(&self, target: ServiceTarget) -> PathTransportFuture {
        let open = self.open(target);
        Box::pin(async move { open.await.map(|io| (io, None)) })
    }
}

/// `open` with a path known as soon as the stream is (a transport that is not a pipe, or a test's).
pub fn with_path(open: TransportFuture, path: PenPath) -> PathTransportFuture {
    Box::pin(async move {
        let (_, known) = watch::channel(Some(path));
        Ok((open.await?, Some(known)))
    })
}

/// Production Pen 2 service transport: the stream through the Pen node's control socket (`service.dial`, no process),
/// or `goat2-pen pipe ... @goat2` with a node that cannot (crate::pen_dial).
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
        let open = self.open_with_path(target);
        Box::pin(async move { open.await.map(|(io, _)| io) })
    }

    fn open_with_path(&self, target: ServiceTarget) -> PathTransportFuture {
        let node = self.node.clone();
        let binary = self.binary.clone();
        Box::pin(async move {
            let stream = crate::pen_dial::open_pen_service(
                &node,
                &binary,
                &target,
                crate::pen_service::SERVICE,
            )
            .await
            .map_err(|_| LinkError::Unreachable)?;
            let path = stream.path();
            Ok((Box::pin(stream) as PeerIo, Some(path)))
        })
    }
}

/// Wake callback called whenever fleet-visible state (members, links, alerts, status) changes.
pub type ChangeHook = Arc<dyn Fn() + Send + Sync>;

/// Optional predicate reporting whether a non-card UI/phone client (e.g. active paired phone) is
/// currently attached to this host.
pub type ActiveClientCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Reference-counted tracker for active paired-phone streams wrapped in [`PeerIo`]; wakes
/// [`PenLinks`] whenever a phone connects or disconnects so Client-Gated Star stays responsive.
#[derive(Default)]
pub struct ActiveClientStreams {
    count: AtomicUsize,
    links: Mutex<Option<Weak<PenLinks>>>,
}

impl ActiveClientStreams {
    pub fn attach(self: &Arc<Self>, links: &Arc<PenLinks>) {
        *self.links.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::downgrade(links));
        let counter = Arc::clone(self);
        links.set_active_client_check(Some(Arc::new(move || {
            counter.count.load(Ordering::Relaxed) > 0
        })));
        if self.count.load(Ordering::Relaxed) > 0 {
            links.notify_observer_change();
        }
    }

    pub fn track(self: &Arc<Self>, inner: PeerIo) -> PeerIo {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.notify();
        Box::pin(TrackedClientIo {
            inner,
            tracker: Arc::clone(self),
        })
    }

    fn notify(&self) {
        if let Some(links) = self
            .links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
        {
            links.notify_observer_change();
        }
    }
}

/// RAII observer guard returned by [`PenLinks::acquire_observer`]; keeps Client-Gated Star active
/// while held (e.g. during a UI `subscribe_fleet*` feed) and wakes idle reconciliation on drop.
pub struct PenObserverGuard {
    links: Weak<PenLinks>,
    count: Arc<AtomicUsize>,
}

impl Drop for PenObserverGuard {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::Relaxed);
        if let Some(links) = self.links.upgrade() {
            links.notify_observer_change();
        }
    }
}

struct TrackedClientIo {
    inner: PeerIo,
    tracker: Arc<ActiveClientStreams>,
}

impl Drop for TrackedClientIo {
    fn drop(&mut self) {
        self.tracker.count.fetch_sub(1, Ordering::Relaxed);
        self.tracker.notify();
    }
}

impl tokio::io::AsyncRead for TrackedClientIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.inner.as_mut().poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for TrackedClientIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.inner.as_mut().poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.inner.as_mut().poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.inner.as_mut().poll_shutdown(cx)
    }
}

/// Failure to change a saved machine's enabled state.
#[derive(Debug)]
pub enum MachineEnableError {
    NotFound,
    Persist(std::io::Error),
}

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

fn idle_link_status() -> MachineLinkStatus {
    MachineLinkStatus {
        phase: MachineLinkPhase::Idle,
        retry_at: None,
        reason: None,
    }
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
    link_gen: u64,
    pen_links: Weak<PenLinks>,
}

/// Active card stream wrapper that reports disconnect immediately on drop.
pub struct PenCardConn {
    inner: WsConn<PeerIo>,
    pen_links: Weak<PenLinks>,
    pen_node_id: String,
    link_gen: u64,
    conn_gen: u64,
    /// Records the session's path once the pipe's path line is read; ends with the connection.
    path_task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for PenCardConn {
    fn drop(&mut self) {
        if let Some(task) = self.path_task.take() {
            task.abort();
        }
        if let Some(links) = self.pen_links.upgrade() {
            links.on_link_disconnected(&self.pen_node_id, self.link_gen, self.conn_gen);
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

    fn link_status_changed(&self, status: MachineLinkStatus) {
        if let Some(links) = self.pen_links.upgrade() {
            let changed = {
                let mut members = links.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = members.get_mut(&self.target.node_id) {
                    if m.link_gen == self.link_gen
                        && links.bindings.node_of(&self.device).as_deref()
                            == Some(&self.target.node_id)
                        && links.machine_enabled(&self.device) == Some(true)
                        && m.link_status.as_ref() != Some(&status)
                    {
                        m.link_status = Some(status);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if changed {
                links.notify_change();
            }
        }
    }

    async fn open(
        &mut self,
        after: Option<(goat2_contracts::Epoch, u64)>,
    ) -> Result<Self::Conn, LinkError> {
        let (mut socket, path) =
            match dial_path_with(&self.transport, &self.target, PEER_CARDS_PATH).await {
                Ok(s) => s,
                Err(err) => {
                    if let Some(links) = self.pen_links.upgrade() {
                        links.on_card_unreachable(
                            &self.target.node_id,
                            &self.device,
                            self.link_gen,
                        );
                    }
                    return Err(err);
                }
            };
        let check = HelloCheck {
            expect_device: Some(self.device.clone()),
        };
        match read_hello(&mut socket, &check).await {
            Ok(hello) => {
                let conn = match start_cards(socket, after).await {
                    Ok(c) => c,
                    Err(err) => {
                        if let Some(links) = self.pen_links.upgrade() {
                            links.on_card_unreachable(
                                &self.target.node_id,
                                &self.device,
                                self.link_gen,
                            );
                        }
                        return Err(err);
                    }
                };
                let Some(links) = self.pen_links.upgrade() else {
                    return Err(LinkError::Refused);
                };
                let Some(conn_gen) = links.on_link_connected(
                    &self.target.node_id,
                    &self.device,
                    self.link_gen,
                    hello,
                ) else {
                    return Err(LinkError::Refused);
                };
                let path_task = path.map(|mut path| {
                    let weak = self.pen_links.clone();
                    let node = self.target.node_id.clone();
                    let link_gen = self.link_gen;
                    tokio::spawn(async move {
                        let Ok(seen) = path.wait_for(Option::is_some).await else {
                            return; // no path line (Pen older than 1.9): the path stays unknown
                        };
                        let Some(seen) = seen.clone() else {
                            return;
                        };
                        if let Some(links) = weak.upgrade() {
                            links.on_link_path(&node, link_gen, conn_gen, &seen);
                        }
                    })
                });
                Ok(PenCardConn {
                    inner: conn,
                    pen_links: self.pen_links.clone(),
                    pen_node_id: self.target.node_id.clone(),
                    link_gen: self.link_gen,
                    conn_gen,
                    path_task,
                })
            }
            Err(HelloError::Identity) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_identity_refused(
                        &self.target.node_id,
                        &self.device,
                        self.link_gen,
                    );
                }
                Err(LinkError::Refused)
            }
            Err(HelloError::Version) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_version_mismatch(
                        &self.target.node_id,
                        &self.device,
                        self.link_gen,
                    );
                }
                Err(LinkError::Refused)
            }
            Err(_) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_unreachable(&self.target.node_id, &self.device, self.link_gen);
                }
                Err(LinkError::Refused)
            }
        }
    }
}

async fn dial_path(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
    let stream = transport.open(target.clone()).await?;
    upgrade(stream, path).await
}

/// As [dial_path], with the path the stream's session won when the transport can tell.
async fn dial_path_with(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<PeerIo>,
        Option<PathWatch>,
    ),
    LinkError,
> {
    let (stream, session_path) = transport.open_with_path(target.clone()).await?;
    Ok((upgrade(stream, path).await?, session_path))
}

async fn upgrade(
    stream: PeerIo,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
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
    /// Host-owned pins survive UI disconnects; each device is held idempotently.
    host_holds: HashSet<String>,
    /// Machines that threads a person has open (a live thread subscription on this host) launched
    /// children on, newest launch first, set as a whole by the host ([PenLinks::set_child_machines]).
    child_machines: Vec<String>,
}

fn interest_rank(level: &MachineInterest) -> u8 {
    match level {
        MachineInterest::Focus => 3,
        MachineInterest::Visible => 2,
        MachineInterest::Summary => 1,
        MachineInterest::Unknown(_) => 0,
    }
}

/// Which wanted machines keep a card link first when more are wanted than `max_active_links`:
/// `Focus`, then a machine a person's UI shows (`Visible` or recently opened), then a machine an open
/// thread launched children on, then one only a host hold keeps (an idle link: evicted first).
const PRIORITY_FOCUS: u8 = 5;
const PRIORITY_UI: u8 = 4;
const PRIORITY_CHILD: u8 = 3;
/// A machine with running or waiting threads that nothing else wants (fleet scale F1): above idle host holds.
const PRIORITY_WORK: u8 = 2;
const PRIORITY_HOLD: u8 = 1;

/// Whether a host status shows threads running or waiting on a person: host-maintained work counts, the sample's or
/// status's admission, or the thread counts.
fn status_busy(status: &PeerHostStatus) -> bool {
    status
        .work
        .as_ref()
        .is_some_and(|w| w.running.saturating_add(w.attention) > 0)
        || status
            .admission
            .as_ref()
            .is_some_and(|a| a.running.saturating_add(a.waiting) > 0)
        || status
            .threads
            .running
            .saturating_add(status.threads.waiting)
            .saturating_add(status.threads.subagents_running)
            > 0
}

impl InterestState {
    fn has_any_interest(&self) -> bool {
        !self.by_conn.is_empty()
            || !self.opened_by_conn.is_empty()
            || !self.host_holds.is_empty()
            || !self.child_machines.is_empty()
    }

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
    /// two most recently opened machines per connection and host holds at least at `Visible`.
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
        for device in &self.host_holds {
            out.entry(device.clone())
                .or_insert(MachineInterest::Visible);
        }
        for device in &self.child_machines {
            out.entry(device.clone())
                .or_insert(MachineInterest::Visible);
        }
        out
    }

    /// Each launched-child machine's place in launch order (0 = the newest launch).
    fn child_ranks(&self) -> HashMap<String, usize> {
        self.child_machines
            .iter()
            .enumerate()
            .map(|(rank, device)| (device.clone(), rank))
            .collect()
    }

    /// Link priority of each wanted (`Focus` / `Visible`) device, see [PRIORITY_FOCUS].
    fn priorities(&self) -> HashMap<String, u8> {
        let mut out: HashMap<String, u8> = HashMap::new();
        let mut raise = |device: &String, priority: u8| {
            let cur = out.entry(device.clone()).or_insert(priority);
            *cur = (*cur).max(priority);
        };
        for map in self.by_conn.values() {
            for (device, level) in map {
                match level {
                    MachineInterest::Focus => raise(device, PRIORITY_FOCUS),
                    MachineInterest::Visible => raise(device, PRIORITY_UI),
                    MachineInterest::Summary | MachineInterest::Unknown(_) => {}
                }
            }
        }
        for device in self.opened_by_conn.values().flatten() {
            raise(device, PRIORITY_UI);
        }
        for device in &self.child_machines {
            raise(device, PRIORITY_CHILD);
        }
        for device in &self.host_holds {
            raise(device, PRIORITY_HOLD);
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
    /// Most recently observed local path (direct vs relay), preserved across disconnects as a
    /// `DialRank` hint for subsequent reconnects/probes without affecting active link telemetry.
    last_known_path: Option<MachinePath>,
    active_relay_url: Option<String>,
    /// The address class of a direct active path, when Pen named one.
    active_direct_route: Option<DirectRoute>,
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

struct MuxReply {
    resp: PeerMuxResponse,
    bytes_in: u64,
    bytes_out: u64,
}

type PendingMuxMap =
    HashMap<String, tokio::sync::oneshot::Sender<Result<(PeerMuxResponse, u64), PeerStatusError>>>;

fn fail_all_pending(pending: &Mutex<PendingMuxMap>, reason: &str) {
    let waiters: Vec<_> = pending
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .drain()
        .collect();
    for (_, tx) in waiters {
        let _ = tx.send(Err(PeerStatusError::Unreachable(reason.to_owned())));
    }
}

struct PendingMuxGuard<'a> {
    pending: &'a Mutex<PendingMuxMap>,
    req_id: Option<String>,
}

impl<'a> PendingMuxGuard<'a> {
    fn disarm(&mut self) {
        self.req_id = None;
    }
}

impl Drop for PendingMuxGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.req_id.take() {
            self.pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&id);
        }
    }
}

/// One persistent multiplexed WebSocket stream to a remote peer's `/mesh/mux` endpoint.
struct MuxPeerConn {
    hello: PeerHello,
    member_gen: u64,
    req_tx: tokio::sync::mpsc::Sender<String>,
    pending: Arc<Mutex<PendingMuxMap>>,
    closed: Arc<AtomicBool>,
    last_used: Mutex<(std::time::Instant, u64)>,
    next_req_seq: AtomicU64,
    reader_task: tokio::task::JoinHandle<()>,
    writer_task: tokio::task::JoinHandle<()>,
}

impl MuxPeerConn {
    fn from_socket(
        socket: tokio_tungstenite::WebSocketStream<PeerIo>,
        hello: PeerHello,
        member_gen: u64,
        seq: u64,
    ) -> Arc<Self> {
        let (mut sink, mut stream) = socket.split();
        let (req_tx, mut req_rx) = tokio::sync::mpsc::channel::<String>(64);
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let closed_w = closed.clone();
        let pending_w = pending.clone();
        let writer_task = tokio::spawn(async move {
            while let Some(text) = req_rx.recv().await {
                if sink.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            closed_w.store(true, Ordering::SeqCst);
            fail_all_pending(&pending_w, "multiplexed peer stream closed");
            let _ = sink.close().await;
        });

        let closed_r = closed.clone();
        let pending_r = pending.clone();
        let pong_tx = req_tx.clone();
        let reader_task = tokio::spawn(async move {
            while let Some(msg) = stream.next().await {
                match msg {
                    Ok(Message::Text(text)) => {
                        if let Ok(HostFrame::Ping { at }) = serde_json::from_str::<HostFrame>(&text)
                        {
                            if let Ok(pong) = serde_json::to_string(&ClientFrame::Pong { at }) {
                                let _ = pong_tx.try_send(pong);
                            }
                            continue;
                        }
                        let bytes_in = text.len() as u64;
                        if let Ok(resp) = serde_json::from_str::<PeerMuxResponse>(&text) {
                            let waiter = pending_r
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .remove(&resp.req_id);
                            if let Some(tx) = waiter {
                                let _ = tx.send(Ok((resp, bytes_in)));
                            }
                        }
                    }
                    Ok(Message::Ping(_) | Message::Pong(_)) => continue,
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => continue,
                }
            }
            closed_r.store(true, Ordering::SeqCst);
            fail_all_pending(&pending_r, "multiplexed peer stream disconnected");
        });

        Arc::new(Self {
            hello,
            member_gen,
            req_tx,
            pending,
            closed,
            last_used: Mutex::new((std::time::Instant::now(), seq)),
            next_req_seq: AtomicU64::new(1),
            reader_task,
            writer_task,
        })
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst) || self.req_tx.is_closed()
    }

    fn last_used(&self) -> (std::time::Instant, u64) {
        *self.last_used.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn touch(&self, seq: u64) {
        *self.last_used.lock().unwrap_or_else(|p| p.into_inner()) =
            (std::time::Instant::now(), seq);
    }

    async fn request(&self, op: PeerMuxOp, seq: u64) -> Result<MuxReply, PeerStatusError> {
        self.touch(seq);
        if self.is_closed() {
            return Err(PeerStatusError::Unreachable(
                "multiplexed peer stream closed".into(),
            ));
        }
        let req_id = format!("mux-{}", self.next_req_seq.fetch_add(1, Ordering::Relaxed));
        let encoded = serde_json::to_string(&PeerMuxRequest {
            req_id: req_id.clone(),
            op,
        })
        .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
        let bytes_out = encoded.len() as u64;

        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            if self.is_closed() {
                return Err(PeerStatusError::Unreachable(
                    "multiplexed peer stream closed".into(),
                ));
            }
            map.insert(req_id.clone(), tx);
        }
        let mut guard = PendingMuxGuard {
            pending: &self.pending,
            req_id: Some(req_id),
        };
        if self.req_tx.send(encoded).await.is_err() {
            return Err(PeerStatusError::Unreachable(
                "multiplexed peer stream writer closed".into(),
            ));
        }
        let res = rx.await.map_err(|_| {
            PeerStatusError::Unreachable("multiplexed peer stream closed before response".into())
        })?;
        guard.disarm();
        let (resp, bytes_in) = res?;
        Ok(MuxReply {
            resp,
            bytes_in,
            bytes_out,
        })
    }
}

impl Drop for MuxPeerConn {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.reader_task.abort();
        self.writer_task.abort();
        fail_all_pending(&self.pending, "multiplexed peer stream closed");
    }
}

#[derive(Default)]
struct MuxPoolState {
    conns: HashMap<String, Arc<MuxPeerConn>>,
    dial_locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Per-peer monotonic generation bumped on close, departure, or stop so an in-flight dial
    /// cannot insert a pre-invalidation stream into `conns`.
    peer_gen: HashMap<String, u64>,
    /// Active mesh member Pen node ids and their current `member_gen` mirrored from `sync()` /
    /// `restart_members()` (cleared on `stop()`), checked atomically under `mux_pool` lock on
    /// every pool read, removal, insertion, and `legacy_no_mux` update.
    active_members: HashMap<String, u64>,
    /// Peers known not to support `/mesh/mux` (refused `/mesh/mux` or hello lacked `mux/1`),
    /// avoiding two dials per status refresh on older peers.
    legacy_no_mux: HashSet<String>,
    stopped: bool,
}

enum MuxFetchOutcome {
    FallbackLegacy,
    Error(PeerStatusError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordStatusOutcome {
    Applied,
    Superseded,
    InvalidIncarnation,
}

#[derive(Default)]
struct RemoteAttemptTracker {
    started_at: Mutex<Option<tokio::time::Instant>>,
}

impl RemoteAttemptTracker {
    fn reset(&self) {
        *self.started_at.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    fn mark_started(&self) {
        *self.started_at.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(tokio::time::Instant::now());
    }

    fn started_at(&self) -> Option<tokio::time::Instant> {
        *self.started_at.lock().unwrap_or_else(|p| p.into_inner())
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
    config: PenLinksConfig,
    activity_seq: AtomicU64,
    /// Monotonic generation counter shared across all member incarnations, link attachments,
    /// and connections so leave/rejoin can never reuse an older generation tuple.
    next_gen: AtomicU64,
    interests: Mutex<InterestState>,
    /// Folded wanted machines keyed by Pen node id (docs/design/remote-commands.md §1).
    wanted_tx: watch::Sender<BTreeMap<String, MachineInterest>>,
    /// Monotonic tick woken on any member connect/disconnect/status/binding change.
    state_tx: watch::Sender<u64>,
    members: Mutex<HashMap<String, Member>>,
    /// Per-Pen-node relay and direct transport telemetry state.
    relay_counters: Mutex<BTreeMap<String, PeerRelayState>>,
    /// Last successful local Pen traffic report, keyed by Pen node, never by a peer RPC.
    relay_day_bytes: Mutex<Option<BTreeMap<String, u64>>>,
    relay_sample_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Per-device drain states observed from peer status or updated locally.
    drain_states: Mutex<BTreeMap<String, DrainState>>,
    mux_pool: Mutex<MuxPoolState>,
    mux_dials: AtomicU64,
    mux_reuses: AtomicU64,
    lru_evictions: AtomicU64,
    /// Live Pen peer capability access table for fail-closed outbound `/mesh/memory` gating.
    peer_access: Mutex<Option<Arc<crate::ws::peer::PeerAccess>>>,
    /// Optional predicates for additional active local UI/phone clients (e.g. paired phone streams,
    /// active `subscribe_fleet*` UI feeds).
    active_client_checks: Mutex<Vec<ActiveClientCheck>>,
    /// Reference-counted active observer guards acquired via [`PenLinks::acquire_observer`].
    observer_count: Arc<AtomicUsize>,
    reaper_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    unlinked_probe_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pending_rechecks: Mutex<HashMap<String, String>>,
    active_rechecks: Mutex<HashMap<String, u64>>,
    probe_wake: Arc<tokio::sync::Notify>,
    /// Serializes link lifecycle transitions (`sync`, `reconcile_links`, `evict_idle_links`,
    /// `forget`, `trust`, `stop`) so `has_link` checks, `wanted_tx` updates, detaches, and
    /// `attach_link` calls never race across concurrent UI / phone / snapshot tasks.
    /// Wakes the reaper when a status starts or stops showing running or waiting threads (fleet scale F1).
    work_wake: Arc<tokio::sync::Notify>,
    /// Bumped whenever an external observer (such as a paired phone) attaches or detaches.
    observer_tx: watch::Sender<u64>,
    /// The working machines (device ids) the last reconcile linked for; a change re-runs reconcile.
    last_working: Mutex<HashSet<String>>,
    reconcile_lock: Mutex<()>,
    /// Set once `stop()` begins so late callers never attach zombie links into shared `RemoteLinks`.
    stopped: AtomicBool,
}

struct Member {
    info: SnapshotMember,
    task: tokio::task::JoinHandle<()>,
    connected: bool,
    /// Unique incarnation id allocated from `PenLinks::next_gen` whenever a member joins, rotates
    /// its Noise key, or restarts after forget/trust, fencing stale probes and in-flight RPCs.
    member_gen: u64,
    /// Monotonic attachment generation allocated from `PenLinks::next_gen` on every attach/detach/
    /// forget/trust so an aborted `PenCardSource` task can never clobber a newer link's state.
    link_gen: u64,
    link_status: Option<MachineLinkStatus>,
    conn_gen: u64,
    last_hello: Option<PeerHello>,
    last_seen_at: Option<String>,
    last_status: Option<PeerHostStatus>,
    version_mismatch: bool,
    /// Set when dialing or streaming this member's `goat2` service fails or drops unexpectedly
    /// (not on clean LRU/interest detach), so an unlinked Pen-online peer whose GOAT host is down
    /// reports `MachineState::GoatOff` instead of `MachineState::Online` with stale counters.
    host_unreachable: bool,
    /// Monotonic observation sequence allocated from `PenLinks::next_gen` on every authoritative
    /// reachability transition (connect, disconnect, card unreachable) and applied status/probe
    /// outcome, fencing out-of-order stale RPC replies and timeouts within the same `member_gen`.
    reachability_seq: u64,
    status_task: Option<tokio::task::JoinHandle<()>>,
    last_activity_at: std::time::Instant,
    last_activity_seq: u64,
    /// When a status last showed running or waiting threads (fleet scale F1); working while within [WORK_GRACE].
    last_busy_at: Option<std::time::Instant>,
}

impl Member {
    fn working(&self) -> bool {
        self.last_busy_at
            .is_some_and(|at| at.elapsed() < WORK_GRACE)
    }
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
        let links = Self::with_transport(
            Arc::new(PenServiceTransport::new(node.clone(), binary)),
            self_id,
            links,
            bindings,
            alerts,
            on_change,
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let task = handle.spawn(relay_sample_loop(Arc::downgrade(&links), node));
            *links
                .relay_sample_task
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = Some(task);
        }
        links
    }

    pub fn with_transport(
        transport: Arc<dyn PeerTransport>,
        self_id: String,
        links: Arc<RemoteLinks>,
        bindings: Arc<Bindings>,
        alerts: Arc<IdentityAlerts>,
        on_change: Option<ChangeHook>,
    ) -> Arc<Self> {
        Self::with_transport_and_config(
            transport,
            self_id,
            links,
            bindings,
            alerts,
            on_change,
            PenLinksConfig::default(),
        )
    }

    pub fn with_transport_and_config(
        transport: Arc<dyn PeerTransport>,
        self_id: String,
        links: Arc<RemoteLinks>,
        bindings: Arc<Bindings>,
        alerts: Arc<IdentityAlerts>,
        on_change: Option<ChangeHook>,
        config: PenLinksConfig,
    ) -> Arc<Self> {
        let this = Arc::new(PenLinks {
            transport,
            self_id,
            links,
            bindings,
            alerts,
            on_change,
            config,
            activity_seq: AtomicU64::new(1),
            next_gen: AtomicU64::new(1),
            interests: Mutex::new(InterestState::default()),
            wanted_tx: watch::channel(BTreeMap::new()).0,
            state_tx: watch::channel(0u64).0,
            members: Mutex::new(HashMap::new()),
            relay_counters: Mutex::new(BTreeMap::new()),
            relay_day_bytes: Mutex::new(None),
            relay_sample_task: Mutex::new(None),
            drain_states: Mutex::new(BTreeMap::new()),
            mux_pool: Mutex::new(MuxPoolState::default()),
            mux_dials: AtomicU64::new(0),
            mux_reuses: AtomicU64::new(0),
            lru_evictions: AtomicU64::new(0),
            peer_access: Mutex::new(None),
            active_client_checks: Mutex::new(Vec::new()),
            observer_count: Arc::new(AtomicUsize::new(0)),
            reaper_task: Mutex::new(None),
            unlinked_probe_task: Mutex::new(None),
            pending_rechecks: Mutex::new(HashMap::new()),
            active_rechecks: Mutex::new(HashMap::new()),
            probe_wake: Arc::new(tokio::sync::Notify::new()),
            work_wake: Arc::new(tokio::sync::Notify::new()),
            observer_tx: watch::channel(0u64).0,
            last_working: Mutex::new(HashSet::new()),
            reconcile_lock: Mutex::new(()),
            stopped: AtomicBool::new(false),
        });
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let interval = config
                .idle_evict_after
                .clamp(Duration::from_millis(25), Duration::from_secs(30));
            let weak = Arc::downgrade(&this);
            let task = handle.spawn(idle_reaper(
                weak,
                interval,
                Arc::clone(&this.work_wake),
                this.links.hub().watch_subscribers(),
                this.observer_tx.subscribe(),
            ));
            *this.reaper_task.lock().unwrap_or_else(|p| p.into_inner()) = Some(task);

            let probe_weak = Arc::downgrade(&this);
            let probe_wake = Arc::clone(&this.probe_wake);
            let probe_task = handle.spawn(unlinked_probe_loop(
                probe_weak,
                DEFAULT_UNLINKED_PROBE_INTERVAL,
                probe_wake,
                this.links.hub().watch_subscribers(),
            ));
            *this
                .unlinked_probe_task
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = Some(probe_task);
        }
        this
    }

    /// Override the background reachability probe interval for bound, unlinked peers.
    pub fn set_unlinked_probe_interval(self: &Arc<Self>, interval: Duration) {
        let mut slot = self
            .unlinked_probe_task
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(prev) = slot.take() {
            prev.abort();
        }
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let weak = Arc::downgrade(self);
            let wake = Arc::clone(&self.probe_wake);
            *slot = Some(handle.spawn(unlinked_probe_loop(
                weak,
                interval,
                wake,
                self.links.hub().watch_subscribers(),
            )));
        }
    }

    /// Replace the optional predicate list for additional active local UI/phone clients.
    pub fn set_active_client_check(&self, check: Option<ActiveClientCheck>) {
        let mut checks = self
            .active_client_checks
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        checks.clear();
        if let Some(check) = check {
            checks.push(check);
        }
    }

    /// Add an additional predicate reporting an active local UI/phone client without replacing
    /// previously registered predicates (e.g. paired phones + WS `subscribe_fleet*` observers).
    pub fn add_active_client_check(&self, check: ActiveClientCheck) {
        let active = check();
        self.active_client_checks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(check);
        if active {
            self.notify_observer_change();
        }
    }

    /// Acquire a RAII observer guard (e.g. while a UI `subscribe_fleet*` feed is open) so
    /// Client-Gated Star wakes immediately and returns to idle when the last observer drops.
    pub fn acquire_observer(self: &Arc<Self>) -> PenObserverGuard {
        self.observer_count.fetch_add(1, Ordering::Relaxed);
        self.notify_observer_change();
        PenObserverGuard {
            links: Arc::downgrade(self),
            count: Arc::clone(&self.observer_count),
        }
    }

    /// Wake client-gated probing and work-link reconciliation after an external client attaches
    /// or detaches.
    pub fn notify_observer_change(&self) {
        self.observer_tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn has_active_client_predicate(&self) -> bool {
        if self.observer_count.load(Ordering::Relaxed) > 0 {
            return true;
        }
        self.active_client_checks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|check| check())
    }

    fn has_active_observer_with_interest_flag(&self, has_interest: bool) -> bool {
        if !self.config.client_gated || has_interest || self.links.hub().subscriber_count() > 0 {
            return true;
        }
        self.has_active_client_predicate()
    }

    /// Whether this host currently has an active UI/phone subscriber or explicit machine
    /// interest/hold (Client-Gated Star: returns `false` on idle headless workers).
    pub fn has_active_observer(&self) -> bool {
        if !self.config.client_gated || self.links.hub().subscriber_count() > 0 {
            return true;
        }
        if self.has_active_client_predicate() {
            return true;
        }
        self.interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .has_any_interest()
    }

    /// Telemetry for persistent multiplexed Pen 2 stream reuse and R5 LRU evictions.
    pub fn mux_stats(&self) -> PenMuxStats {
        let active_streams = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            pool.conns.retain(|_, c| !c.is_closed());
            pool.conns.len()
        };
        PenMuxStats {
            dials: self.mux_dials.load(Ordering::Relaxed),
            reuses: self.mux_reuses.load(Ordering::Relaxed),
            active_streams,
            lru_evictions: self.lru_evictions.load(Ordering::Relaxed),
        }
    }

    fn next_activity_seq(&self) -> u64 {
        self.activity_seq.fetch_add(1, Ordering::Relaxed)
    }

    fn next_gen(&self) -> u64 {
        self.next_gen.fetch_add(1, Ordering::Relaxed)
    }

    fn touch_member_activity(&self, pen_node_id: &str) -> u64 {
        let seq = self.next_activity_seq();
        let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(m) = held.get_mut(pen_node_id) {
            m.last_activity_at = std::time::Instant::now();
            m.last_activity_seq = seq;
        }
        seq
    }

    fn close_mux_peer(&self, pen_node_id: &str) -> bool {
        let removed = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            let gen_entry = pool.peer_gen.entry(pen_node_id.to_owned()).or_insert(0);
            *gen_entry = gen_entry.wrapping_add(1);
            if pool
                .dial_locks
                .get(pen_node_id)
                .is_some_and(|l| Arc::strong_count(l) == 1)
            {
                pool.dial_locks.remove(pen_node_id);
            }
            pool.legacy_no_mux.remove(pen_node_id);
            pool.conns.remove(pen_node_id)
        };
        removed.is_some()
    }

    fn close_all_mux(&self) {
        let drained: Vec<_> = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            pool.stopped = true;
            for gen_entry in pool.peer_gen.values_mut() {
                *gen_entry = gen_entry.wrapping_add(1);
            }
            pool.active_members.clear();
            pool.legacy_no_mux.clear();
            pool.dial_locks.clear();
            pool.conns.drain().collect()
        };
        drop(drained);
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
            entry.last_known_path = Some(MachinePath::Relay);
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
            entry.last_known_path = Some(MachinePath::Relay);
            entry.active_relay_url = relay_url.filter(|u| !u.trim().is_empty());
        } else {
            entry.active_path = Some(MachinePath::Direct);
            entry.last_known_path = Some(MachinePath::Direct);
            entry.active_relay_url = None;
        }
        entry.active_direct_route = None;
    }

    /// Record the path a Pen node's card link session won, as its pipe's path line named it (CONTRACT "Exact dial
    /// and the ready line"): a relay with its URL, or direct with its address class (`lan` / `tailscale`; `other`
    /// leaves the route unset).
    pub fn record_link_path(&self, pen_node_id: &str, path: &PenPath) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        match path {
            PenPath::Relay(url) => {
                entry.active_path = Some(MachinePath::Relay);
                entry.last_known_path = Some(MachinePath::Relay);
                entry.active_relay_url = url.clone().filter(|u| !u.trim().is_empty());
                entry.active_direct_route = None;
            }
            PenPath::Direct(class) => {
                entry.active_path = Some(MachinePath::Direct);
                entry.last_known_path = Some(MachinePath::Direct);
                entry.active_relay_url = None;
                entry.active_direct_route = match class {
                    DirectClass::Lan => Some(DirectRoute::Lan),
                    DirectClass::Tailscale => Some(DirectRoute::Tailscale),
                    DirectClass::Other => None,
                };
            }
        }
    }

    /// Record a probe-observed path hint for `DialRank` prioritization without mutating active
    /// link telemetry counters.
    fn record_observed_path_hint(&self, pen_node_id: &str, path: &PenPath) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        entry.last_known_path = Some(match path {
            PenPath::Relay(_) => MachinePath::Relay,
            PenPath::Direct(_) => MachinePath::Direct,
        });
    }

    /// Dial priority for a Pen node: known-relayed peers yield to direct/unknown peers behind the
    /// shared [`DialGate`] so LAN/Tailscale peers are not starved behind slower relayed setups.
    pub fn dial_rank_for_node(&self, pen_node_id: &str) -> DialRank {
        let map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get(pen_node_id) else {
            return DialRank::Direct;
        };
        match entry
            .active_path
            .as_ref()
            .or(entry.last_known_path.as_ref())
        {
            Some(MachinePath::Relay) => DialRank::Relayed,
            Some(MachinePath::Direct) => DialRank::Direct,
            Some(MachinePath::Unknown(_)) | None => {
                if entry.reported_relay_url.is_some() {
                    DialRank::Relayed
                } else {
                    DialRank::Direct
                }
            }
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
            entry.active_direct_route = None;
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

    /// The active path and, for a direct one, its route; both `None` while the path is unknown.
    pub fn active_route_for_node(
        &self,
        pen_node_id: &str,
    ) -> (Option<MachinePath>, Option<DirectRoute>) {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .map(|entry| {
                let route = (entry.active_path == Some(MachinePath::Direct))
                    .then(|| entry.active_direct_route.clone())
                    .flatten();
                (entry.active_path.clone(), route)
            })
            .unwrap_or((None, None))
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

    /// Observe the current folded interest level for a device id (defaults to `Summary`; a working machine,
    /// fleet scale F1, reads `Visible` while this host has an active observer).
    pub fn interest_level(&self, device_id: &str) -> MachineInterest {
        let (folded, has_interest) = {
            let interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            (interests.folded(), interests.has_any_interest())
        };
        match folded.get(device_id) {
            Some(level) => level.clone(),
            None if self.has_active_observer_with_interest_flag(has_interest)
                && self.device_working(device_id) =>
            {
                MachineInterest::Visible
            }
            None => MachineInterest::Summary,
        }
    }

    /// Whether a bound machine's last status showed running or waiting threads within [WORK_GRACE].
    fn device_working(&self, device_id: &str) -> bool {
        let Some(node_id) = self.bindings.node_of(device_id) else {
            return false;
        };
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&node_id)
            .is_some_and(|m| self.member_working(m))
    }

    /// Whether work-driven links are on ([PenLinksConfig::max_work_links] > 0) and this member is working.
    fn member_working(&self, m: &Member) -> bool {
        self.config.max_work_links > 0 && m.working()
    }

    /// Re-run reconcile when the set of working machines changed since the last one (a status started or stopped
    /// showing running or waiting threads, or a machine's [WORK_GRACE] ran out). Fleet scale F1.
    pub fn reconcile_working(self: &Arc<Self>) {
        let working: HashSet<String> = if self.has_active_observer() {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.iter()
                .filter(|(_, m)| self.member_working(m))
                .filter_map(|(node_id, _)| self.bindings.device_of(node_id))
                .collect()
        } else {
            HashSet::new()
        };
        let changed = *self.last_working.lock().unwrap_or_else(|p| p.into_inner()) != working;
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Hold a machine's card link independently of any UI connection.
    pub fn hold_machine(self: &Arc<Self>, device_id: &str) {
        let changed = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .host_holds
            .insert(device_id.to_owned());
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Release the host's hold; UI interests still apply.
    pub fn release_machine(self: &Arc<Self>, device_id: &str) {
        let changed = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .host_holds
            .remove(device_id);
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Replace the machines that threads a person has open launched children on (the host computes
    /// them from its dispatch ledger and live thread subscriptions), newest launch first. They are
    /// wanted like a host hold, rank above idle holds for the `max_active_links` slots, and those
    /// that still miss out (also ones a UI shows) get up to `max_child_links` extra links in launch
    /// order, so a just-launched child's card shows while its parent is open. Repeats keep their first
    /// (newest) place.
    pub fn set_child_machines(self: &Arc<Self>, devices: Vec<String>) {
        let mut seen = HashSet::new();
        let devices: Vec<String> = devices
            .into_iter()
            .filter(|device| seen.insert(device.clone()))
            .collect();
        let changed = {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if interests.child_machines == devices {
                false
            } else {
                interests.child_machines = devices;
                true
            }
        };
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// The machines last given to [Self::set_child_machines], newest launch first.
    pub fn child_machines(&self) -> Vec<String> {
        self.interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .child_machines
            .clone()
    }

    /// Resolve a Pen node to its persisted device binding, including offline peers.
    pub fn bound_device_for_node(&self, node_id: &str) -> Option<String> {
        self.bindings.device_of(node_id)
    }

    /// Whether this host's mesh has a binding for `device_id` (only a bound machine is ever linked).
    pub fn is_bound_device(&self, device_id: &str) -> bool {
        self.bindings.node_of(device_id).is_some()
    }

    /// The persisted switch state, or None for an unknown device.
    pub fn machine_enabled(&self, device_id: &str) -> Option<bool> {
        self.bindings.machine_enabled(device_id)
    }

    /// Persist the switch before publishing it and reconcile all links immediately.
    pub fn set_machine_enabled(
        self: &Arc<Self>,
        device_id: &str,
        enabled: bool,
    ) -> Result<(), MachineEnableError> {
        {
            let _guard = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Err(MachineEnableError::NotFound);
            }
            let (node, changed) = self.bindings.set_enabled(device_id, enabled)?;
            if !changed {
                return Ok(());
            }
            if enabled {
                self.pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(node.clone(), device_id.to_owned());
            }
            if !enabled {
                self.links.remove(device_id);
                self.close_mux_peer(&node);
                {
                    let mut members = self.members.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(m) = members.get_mut(&node) {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        m.connected = false;
                        if let Some(task) = m.status_task.take() {
                            task.abort();
                        }
                    }
                }
                self.record_connection_disconnected(&node);
                self.restart_members(&[&node]);
            }
            self.reconcile_links_locked();
        }
        if enabled {
            self.probe_wake.notify_one();
        }
        self.notify_change();
        Ok(())
    }

    /// The device ids this host's mesh is bound to, sorted, at most `limit`.
    pub fn bound_devices(&self, limit: usize) -> Vec<String> {
        let mut devices = self.bindings.devices();
        devices.sort();
        devices.truncate(limit);
        devices
    }

    /// Follow the mesh's members: a new member gets its probe task, one that left loses its link and alert (its binding
    /// stays, see the module doc).
    pub fn sync(self: &Arc<Self>, members: &[SnapshotMember]) {
        let mut recheck_nodes: Vec<(String, String)> = Vec::new();
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let peer_count = {
                let mut unique = HashSet::with_capacity(members.len());
                for m in members {
                    if m.node_id != self.self_id {
                        unique.insert(m.node_id.as_str());
                    }
                }
                unique.len()
            };
            self.links.gate().resize(slots_for_mesh_size(peer_count));
            let (gone, rotated, current_nodes) = {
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
                let mut rotated: Vec<String> = Vec::new();
                for (node, info) in now {
                    if let Some(existing) = held.get_mut(node) {
                        let was_online = existing.info.online;
                        let key_changed = existing.info.noise_pub != info.noise_pub;
                        existing.info = info.clone();
                        if key_changed {
                            existing.member_gen = self.next_gen();
                            existing.link_gen = self.next_gen();
                            existing.link_status = None;
                            existing.connected = false;
                            existing.host_unreachable = false;
                            existing.reachability_seq = self.next_gen();
                            existing.task.abort();
                            existing.task = tokio::spawn(member(
                                Arc::downgrade(self),
                                info.clone(),
                                existing.member_gen,
                                peer_count,
                            ));
                            if let Some(device) = self.bindings.device_of(node) {
                                self.links.remove(&device);
                            }
                            rotated.push(node.to_owned());
                        } else if !was_online
                            && info.online
                            && existing.host_unreachable
                            && let Some(device) = self.bindings.device_of(node)
                            && !self.links.has_link(&device)
                        {
                            recheck_nodes.push((node.to_owned(), device));
                        }
                    } else {
                        let seq = self.next_activity_seq();
                        let member_gen = self.next_gen();
                        let link_gen = self.next_gen();
                        let task = tokio::spawn(member(
                            Arc::downgrade(self),
                            info.clone(),
                            member_gen,
                            peer_count,
                        ));
                        held.insert(
                            node.to_owned(),
                            Member {
                                info: info.clone(),
                                task,
                                connected: false,
                                member_gen,
                                link_gen,
                                link_status: None,
                                conn_gen: 0,
                                last_hello: None,
                                last_seen_at: None,
                                last_status: None,
                                version_mismatch: false,
                                host_unreachable: false,
                                reachability_seq: self.next_gen(),
                                status_task: None,
                                last_activity_at: std::time::Instant::now(),
                                last_activity_seq: seq,
                                last_busy_at: None,
                            },
                        );
                    }
                }
                let current_nodes: HashMap<String, u64> = held
                    .iter()
                    .map(|(k, m)| (k.clone(), m.member_gen))
                    .collect();
                (gone, rotated, current_nodes)
            };
            let mut dropped_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
            {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                if !pool.stopped {
                    pool.active_members = current_nodes;
                }
                for node in gone.iter().chain(rotated.iter()) {
                    let gen_entry = pool.peer_gen.entry(node.clone()).or_insert(0);
                    *gen_entry = gen_entry.wrapping_add(1);
                    if pool
                        .dial_locks
                        .get(node)
                        .is_some_and(|l| Arc::strong_count(l) == 1)
                    {
                        pool.dial_locks.remove(node);
                    }
                    pool.legacy_no_mux.remove(node);
                    if let Some(conn) = pool.conns.remove(node) {
                        dropped_conns.push(conn);
                    }
                }
            }
            drop(dropped_conns);
            for node in gone.iter().chain(rotated.iter()) {
                self.record_connection_disconnected(node);
            }
            self.reconcile_links_locked();
        }
        self.notify_change();
        // When a previously unreachable unlinked peer returns online in Pen (e.g. after reboot),
        // queue a coalesced recheck through `unlinked_probe_loop` (capped at 4 concurrent probes,
        // deduplicated per node across rapid flaps); if GOAT has not finished starting yet,
        // periodic sweeps continue retrying automatically.
        if !recheck_nodes.is_empty() && self.has_active_observer() {
            {
                let mut pending = self
                    .pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                for (nid, did) in recheck_nodes {
                    pending.insert(nid, did);
                }
            }
            self.probe_wake.notify_one();
        }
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
        let member_gen = self
            .members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&pen_node_id)
            .map(|m| m.member_gen);
        let obs_seq = self.next_gen();
        {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            interests.record_open(conn_id, device_id);
        }
        self.touch_member_activity(&pen_node_id);
        // Subscribe to state changes BEFORE reconciling so we never miss a fast connect transition.
        let mut state_rx = self.state_tx.subscribe();
        state_rx.borrow_and_update();
        let already_linked = self.reconcile_links_preserving_existing(device_id);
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
            if self.machine_enabled(device_id) != Some(true) || !self.has_member(&pen_node_id) {
                return Err(MachineOpError::NotFound);
            }
            match tokio::time::timeout_at(deadline, state_rx.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) | Err(_) => {
                    if let Some(mgen) = member_gen {
                        self.on_rpc_unreachable(&pen_node_id, device_id, mgen, obs_seq);
                    }
                    return Err(MachineOpError::Unreachable);
                }
            }
        }
    }

    /// Retry the current backoff or schedule one bounded probe without admitting a card link.
    pub fn retry_machine(self: &Arc<Self>, device: &str) -> Result<(), MachineOpError> {
        let _guard = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (node, _) = self
            .resolve_authorized_member(device)
            .ok_or(MachineOpError::NotFound)?;
        if self.alerts.claimed(&node).is_some() {
            return Err(MachineOpError::IdentityMismatch);
        }
        if self.is_version_mismatch(&node) {
            return Err(MachineOpError::VersionMismatch);
        }
        if self.links.has_link(device) {
            self.links.request_retry(device);
        } else {
            let active = self
                .active_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !active.contains_key(&node) {
                self.pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(node, device.to_owned());
                self.probe_wake.notify_one();
            }
        }
        Ok(())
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
        {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            interests.set_interest(conn_id, device_id, level.clone());
        }
        if matches!(level, MachineInterest::Focus | MachineInterest::Visible) {
            self.touch_member_activity(&pen_node_id);
        }
        let already_linked = self.reconcile_links_preserving_existing(device_id);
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

    /// Resolve only an exact bound device ID belonging to a current, identity-verified member.
    pub fn resolve_bound_device(&self, device_id: &str) -> Option<String> {
        let node_id = self.bindings.node_of(device_id)?;
        if !self.has_member(&node_id) || self.alerts.claimed(&node_id).is_some() {
            return None;
        }
        Some(node_id)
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
    ///
    /// Reuses a persistent multiplexed `/mesh/mux` stream per peer (bounded by R5 LRU eviction and
    /// idle TTL) so repeated status queries cause zero socket churn; falls back seamlessly to the
    /// legacy one-shot `/mesh/host_status` route when a peer does not serve `/mesh/mux`.
    pub async fn fetch_host_status_for_member(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        self.fetch_host_status_for_member_inner(pen_node_id, device_id, true)
            .await
    }

    async fn fetch_host_status_for_member_inner(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        count_as_activity: bool,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(PeerStatusError::NotFound);
        }
        let (target, member_gen, known_no_mux) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            let known_no_mux = m
                .last_hello
                .as_ref()
                .is_some_and(|h| !h.hello.capabilities.iter().any(|c| c == MESH_CAP_MUX));
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
                known_no_mux,
            )
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
        {
            return Err(PeerStatusError::NotFound);
        }
        if count_as_activity {
            self.touch_member_activity(pen_node_id);
        }
        if known_no_mux {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if !pool.stopped && pool.active_members.get(pen_node_id).copied() == Some(member_gen) {
                pool.legacy_no_mux.insert(pen_node_id.to_owned());
            }
        }
        let obs_seq = AtomicU64::new(self.next_gen());
        let tracker = RemoteAttemptTracker::default();
        let deadline = tokio::time::Instant::now() + HOST_STATUS_RPC_TIMEOUT;
        let run = async {
            match self
                .fetch_host_status_via_mux(
                    pen_node_id,
                    device_id,
                    member_gen,
                    &obs_seq,
                    &tracker,
                    &target,
                    count_as_activity,
                )
                .await
            {
                Ok(status) => Ok(status),
                Err(MuxFetchOutcome::FallbackLegacy) => {
                    tracker.reset();
                    let legacy_seq = self.next_gen();
                    obs_seq.store(legacy_seq, Ordering::SeqCst);
                    self.fetch_host_status_legacy(
                        pen_node_id,
                        device_id,
                        member_gen,
                        legacy_seq,
                        &tracker,
                        &target,
                        count_as_activity,
                    )
                    .await
                }
                Err(MuxFetchOutcome::Error(err)) => Err(err),
            }
        };
        // Only mark the peer unreachable when an actual remote refusal/error arrived after gate
        // admission, OR when the remote itself failed to answer for at least
        // `MIN_REMOTE_TIMEOUT_OBSERVATION` after gate admission. Local DialGate/dial_lock delays,
        // retries, or legacy fallbacks that leave inadequate remote budget never poison a healthy peer.
        let (result, should_mark_unreachable) = match tokio::time::timeout_at(
            deadline,
            self.guard_peer_rpc(pen_node_id, device_id, member_gen, run),
        )
        .await
        {
            Ok(Ok(status)) => (Ok(status), false),
            Ok(Err(err)) => {
                let mark = matches!(err, PeerStatusError::Unreachable(_))
                    && tracker.started_at().is_some();
                (Err(err), mark)
            }
            Err(_) => {
                let mark = tracker
                    .started_at()
                    .is_some_and(|started| started.elapsed() >= MIN_REMOTE_TIMEOUT_OBSERVATION);
                (
                    Err(PeerStatusError::Unreachable(
                        "remote host status request timed out".into(),
                    )),
                    mark,
                )
            }
        };
        if should_mark_unreachable {
            self.on_rpc_unreachable(
                pen_node_id,
                device_id,
                member_gen,
                obs_seq.load(Ordering::SeqCst),
            );
        }
        result
    }

    /// One-shot reachability & status probe for a bound, Pen-online, unlinked peer.
    ///
    /// Uses `/mesh/host_status` directly (never inserts into `mux_pool` and never counts as UI
    /// activity) so R5 `max_active_links` / `active_streams` and idle eviction stay untouched.
    /// Waiting on the local shared `DialGate` is bounded separately from the remote dial timeout
    /// so local gate saturation skips the probe cleanly without falsely marking a healthy peer
    /// `MachineState::GoatOff`.
    async fn probe_unlinked_host_status(self: &Arc<Self>, pen_node_id: &str, device_id: &str) {
        if self.stopped.load(Ordering::SeqCst)
            || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
            || self.links.has_link(device_id)
        {
            return;
        }
        let Ok(slot) = tokio::time::timeout(
            HOST_STATUS_RPC_TIMEOUT,
            self.links.gate().admit(DialRank::Direct),
        )
        .await
        else {
            return;
        };
        if self.stopped.load(Ordering::SeqCst)
            || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
            || self.links.has_link(device_id)
        {
            return;
        }
        let (target, member_gen, link_gen) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return;
            };
            if m.connected {
                return;
            }
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
                m.link_gen,
            )
        };
        self.set_probe_link_status(
            pen_node_id,
            device_id,
            member_gen,
            link_gen,
            MachineLinkStatus {
                phase: MachineLinkPhase::Connecting,
                retry_at: None,
                reason: None,
            },
        );
        let obs_seq = self.next_gen();
        let result = tokio::time::timeout(
            HOST_STATUS_RPC_TIMEOUT,
            self.guard_peer_rpc(
                pen_node_id,
                device_id,
                member_gen,
                self.fetch_host_status_legacy_admitted(
                    pen_node_id,
                    device_id,
                    member_gen,
                    obs_seq,
                    &target,
                    false,
                    slot,
                ),
            ),
        )
        .await
        .unwrap_or_else(|_| {
            Err(PeerStatusError::Unreachable(
                "unlinked host reachability probe timed out".into(),
            ))
        });
        if matches!(result, Err(PeerStatusError::Unreachable(_))) {
            self.on_rpc_unreachable(pen_node_id, device_id, member_gen, obs_seq);
        }
        self.set_probe_link_status(
            pen_node_id,
            device_id,
            member_gen,
            link_gen,
            MachineLinkStatus {
                phase: MachineLinkPhase::Idle,
                retry_at: None,
                reason: matches!(result, Err(PeerStatusError::Unreachable(_)))
                    .then_some(goat2_contracts::MachineLinkReason::Unreachable),
            },
        );
    }

    fn set_probe_link_status(
        &self,
        node: &str,
        device: &str,
        member_gen: u64,
        link_gen: u64,
        status: MachineLinkStatus,
    ) {
        let changed = {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(node) {
                if m.member_gen == member_gen
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device).as_deref() == Some(node)
                    && self.machine_enabled(device) == Some(true)
                    && m.link_status.as_ref() != Some(&status)
                {
                    m.link_status = Some(status);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.notify_change();
        }
    }

    #[cfg(test)]
    async fn get_or_dial_mux_conn(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        target: &ServiceTarget,
    ) -> Result<(Arc<MuxPeerConn>, bool), MuxFetchOutcome> {
        self.get_or_dial_mux_conn_tracked(pen_node_id, device_id, member_gen, target, None)
            .await
    }

    async fn get_or_dial_mux_conn_tracked(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        target: &ServiceTarget,
        tracker: Option<&RemoteAttemptTracker>,
    ) -> Result<(Arc<MuxPeerConn>, bool), MuxFetchOutcome> {
        // Fast path: reuse an already open, healthy persistent mux stream without taking the dial lock.
        let dial_lock = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if pool.stopped
                || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
                || self.alerts.claimed(pen_node_id).is_some()
            {
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            if pool.legacy_no_mux.contains(pen_node_id) {
                return Err(MuxFetchOutcome::FallbackLegacy);
            }
            let mut drop_stale: Option<Arc<MuxPeerConn>> = None;
            if let Some(existing) = pool.conns.get(pen_node_id) {
                if !existing.is_closed()
                    && existing.hello.machine.node_id == device_id
                    && existing.member_gen == member_gen
                {
                    let conn = existing.clone();
                    drop(pool);
                    self.mux_reuses.fetch_add(1, Ordering::Relaxed);
                    return Ok((conn, true));
                }
                drop_stale = pool.conns.remove(pen_node_id);
            }
            let lock = pool
                .dial_locks
                .entry(pen_node_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone();
            drop(pool);
            drop(drop_stale);
            lock
        };

        // Single-flight dial per peer so concurrent callers share ONE persistent stream.
        let _dial_guard = dial_lock.lock().await;

        // Re-check pool in case an earlier concurrent dialer already established the stream,
        // marked the peer legacy, or membership/generation/session ended.
        let gen_before = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if pool.stopped
                || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
                || self.alerts.claimed(pen_node_id).is_some()
            {
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            if pool.legacy_no_mux.contains(pen_node_id) {
                return Err(MuxFetchOutcome::FallbackLegacy);
            }
            let mut drop_stale: Option<Arc<MuxPeerConn>> = None;
            if let Some(existing) = pool.conns.get(pen_node_id) {
                if !existing.is_closed()
                    && existing.hello.machine.node_id == device_id
                    && existing.member_gen == member_gen
                {
                    let conn = existing.clone();
                    drop(pool);
                    self.mux_reuses.fetch_add(1, Ordering::Relaxed);
                    return Ok((conn, true));
                }
                drop_stale = pool.conns.remove(pen_node_id);
            }
            let gen_now = pool.peer_gen.get(pen_node_id).copied().unwrap_or(0);
            drop(pool);
            drop(drop_stale);
            gen_now
        };

        let _slot = self.links.gate().admit(DialRank::Direct).await;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
        }
        if let Some(tracker) = tracker {
            tracker.mark_started();
        }
        let mut socket = match dial_path(&self.transport, target, PEER_MUX_PATH).await {
            Ok(s) => s,
            Err(LinkError::Refused) => {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                if pool.stopped
                    || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                    || pool.peer_gen.get(pen_node_id).copied().unwrap_or(0) != gen_before
                {
                    return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
                }
                pool.legacy_no_mux.insert(pen_node_id.to_owned());
                return Err(MuxFetchOutcome::FallbackLegacy);
            }
            Err(e) => {
                return Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(
                    e.to_string(),
                )));
            }
        };
        let check = HelloCheck {
            expect_device: Some(device_id.to_owned()),
        };
        let hello = match read_hello(&mut socket, &check).await {
            Ok(hello) => hello,
            Err(HelloError::Identity) => {
                self.on_rpc_identity_refused(
                    pen_node_id,
                    device_id,
                    member_gen,
                    "mux peer hello refused: device id mismatch",
                );
                return Err(MuxFetchOutcome::Error(PeerStatusError::IdentityMismatch));
            }
            Err(HelloError::Version) => {
                self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
                return Err(MuxFetchOutcome::Error(PeerStatusError::VersionMismatch));
            }
            Err(e) => {
                return Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(
                    e.to_string(),
                )));
            }
        };

        let seq = self.next_activity_seq();
        let conn = MuxPeerConn::from_socket(socket, hello, member_gen, seq);
        let focus_nodes = self.focus_pen_nodes();
        let mut evicted_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
        {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if pool.stopped
                || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                || pool.peer_gen.get(pen_node_id).copied().unwrap_or(0) != gen_before
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
                || self.alerts.claimed(pen_node_id).is_some()
            {
                drop(pool);
                drop(conn);
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            pool.legacy_no_mux.remove(pen_node_id);
            let closed_nodes: Vec<String> = pool
                .conns
                .iter()
                .filter(|(_, c)| c.is_closed())
                .map(|(k, _)| k.clone())
                .collect();
            for node in closed_nodes {
                if let Some(removed) = pool.conns.remove(&node) {
                    evicted_conns.push(removed);
                }
            }
            // As many pooled streams as card links can be open (launched-child links included).
            let cap = self.config.total_links();
            if cap > 0 {
                while pool.conns.len() >= cap && !pool.conns.contains_key(pen_node_id) {
                    let victim = pool
                        .conns
                        .iter()
                        .min_by(|(a_node, a_conn), (b_node, b_conn)| {
                            let a_focus = focus_nodes.contains(*a_node);
                            let b_focus = focus_nodes.contains(*b_node);
                            a_focus
                                .cmp(&b_focus)
                                .then_with(|| a_conn.last_used().cmp(&b_conn.last_used()))
                                .then_with(|| a_node.cmp(b_node))
                        })
                        .map(|(k, _)| k.clone());
                    let Some(victim_node) = victim else {
                        break;
                    };
                    if let Some(removed) = pool.conns.remove(&victim_node) {
                        evicted_conns.push(removed);
                    }
                }
                if let Some(prev) = pool.conns.insert(pen_node_id.to_owned(), conn.clone()) {
                    evicted_conns.push(prev);
                }
            }
        }
        let evicted_count = evicted_conns.iter().filter(|c| !c.is_closed()).count();
        drop(evicted_conns);
        if evicted_count > 0 {
            self.lru_evictions
                .fetch_add(evicted_count as u64, Ordering::Relaxed);
        }
        self.mux_dials.fetch_add(1, Ordering::Relaxed);
        Ok((conn, false))
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_host_status_via_mux(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: &AtomicU64,
        tracker: &RemoteAttemptTracker,
        target: &ServiceTarget,
        count_as_activity: bool,
    ) -> Result<PeerHostStatus, MuxFetchOutcome> {
        for attempt in 0..2 {
            if attempt > 0 {
                tracker.reset();
                obs_seq.store(self.next_gen(), Ordering::SeqCst);
            }
            let current_obs_seq = obs_seq.load(Ordering::SeqCst);
            let (conn, reused) = self
                .get_or_dial_mux_conn_tracked(
                    pen_node_id,
                    device_id,
                    member_gen,
                    target,
                    Some(tracker),
                )
                .await?;
            let seq = if count_as_activity {
                self.touch_member_activity(pen_node_id)
            } else {
                self.next_activity_seq()
            };
            if reused {
                tracker.mark_started();
            }
            match conn.request(PeerMuxOp::HostStatus, seq).await {
                Ok(MuxReply {
                    resp,
                    bytes_in,
                    bytes_out,
                }) => {
                    if !resp.ok {
                        return Err(MuxFetchOutcome::Error(PeerStatusError::Unsupported(
                            resp.error
                                .unwrap_or_else(|| "remote host returned mux error".into()),
                        )));
                    }
                    let Some(status) = resp.status else {
                        return Err(MuxFetchOutcome::Error(PeerStatusError::Unsupported(
                            "remote host returned an empty mux status payload".into(),
                        )));
                    };
                    // Defense-in-depth: payload machine id must match the bound device id verified in mesh_hello.
                    if status.machine.node_id != device_id {
                        self.on_rpc_identity_refused(
                            pen_node_id,
                            device_id,
                            member_gen,
                            "mux host_status payload machine id did not match bound device id",
                        );
                        return Err(MuxFetchOutcome::Error(PeerStatusError::IdentityMismatch));
                    }
                    if matches!(
                        self.record_host_status(
                            pen_node_id,
                            device_id,
                            member_gen,
                            current_obs_seq,
                            conn.hello.clone(),
                            &status,
                            bytes_in,
                            bytes_out,
                            count_as_activity,
                        ),
                        RecordStatusOutcome::InvalidIncarnation
                    ) {
                        return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
                    }
                    return Ok(status);
                }
                Err(PeerStatusError::Unreachable(reason)) => {
                    // Evict this dead connection from the pool; if we reused a stale stream, retry once on a fresh dial.
                    let removed = {
                        let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                        if pool
                            .conns
                            .get(pen_node_id)
                            .is_some_and(|cur| Arc::ptr_eq(cur, &conn))
                        {
                            pool.conns.remove(pen_node_id)
                        } else {
                            None
                        }
                    };
                    drop(removed);
                    if reused && attempt == 0 {
                        continue;
                    }
                    return Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(reason)));
                }
                Err(other) => return Err(MuxFetchOutcome::Error(other)),
            }
        }
        Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(
            "multiplexed peer stream unavailable".into(),
        )))
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_host_status_legacy(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
        tracker: &RemoteAttemptTracker,
        target: &ServiceTarget,
        count_as_activity: bool,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        let slot = self.links.gate().admit(DialRank::Direct).await;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        tracker.mark_started();
        self.fetch_host_status_legacy_admitted(
            pen_node_id,
            device_id,
            member_gen,
            obs_seq,
            target,
            count_as_activity,
            slot,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_host_status_legacy_admitted(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
        target: &ServiceTarget,
        count_as_activity: bool,
        _slot: goat2_mesh::connect::DialSlot,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        let mut socket = dial_path(&self.transport, target, PEER_HOST_STATUS_PATH)
            .await
            .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
        let check = HelloCheck {
            expect_device: Some(device_id.to_owned()),
        };
        let hello = match read_hello(&mut socket, &check).await {
            Ok(hello) => hello,
            Err(HelloError::Identity) => {
                self.on_rpc_identity_refused(
                    pen_node_id,
                    device_id,
                    member_gen,
                    "host_status peer hello refused: device id mismatch",
                );
                return Err(PeerStatusError::IdentityMismatch);
            }
            Err(HelloError::Version) => {
                self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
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
            PeerStatusError::Unsupported("remote host returned an unreadable status payload".into())
        })?;
        // Defense-in-depth: payload machine id must match the bound device id verified in mesh_hello.
        if status.machine.node_id != device_id {
            self.on_rpc_identity_refused(
                pen_node_id,
                device_id,
                member_gen,
                "host_status payload machine id did not match bound device id",
            );
            return Err(PeerStatusError::IdentityMismatch);
        }
        if matches!(
            self.record_host_status(
                pen_node_id,
                device_id,
                member_gen,
                obs_seq,
                hello,
                &status,
                payload_bytes,
                0,
                count_as_activity,
            ),
            RecordStatusOutcome::InvalidIncarnation
        ) {
            return Err(PeerStatusError::NotFound);
        }
        Ok(status)
    }

    // Fence the entire outbound future, including time queued on the shared dial gate.
    async fn guard_peer_rpc<T>(
        &self,
        node: &str,
        device: &str,
        generation: u64,
        future: impl Future<Output = Result<T, PeerStatusError>>,
    ) -> Result<T, PeerStatusError> {
        let mut changed = self.state_tx.subscribe();
        if !self.is_valid_rpc_incarnation(node, device, generation) {
            return Err(PeerStatusError::NotFound);
        }
        tokio::pin!(future);
        loop {
            tokio::select! {
                biased;
                result = changed.changed() => {
                    if result.is_err() || !self.is_valid_rpc_incarnation(node, device, generation) { return Err(PeerStatusError::NotFound); }
                }
                result = &mut future => {
                    let _guard = self.reconcile_lock.lock().unwrap_or_else(|p| p.into_inner());
                    let current = self.is_current_rpc_incarnation_locked(node, device, generation);
                    // The request itself can raise an identity alert. Preserve that refusal only
                    // while the same enabled binding and member incarnation still exist.
                    let allowed = current && (matches!(&result, Err(PeerStatusError::IdentityMismatch))
                        || self.alerts.claimed(node).is_none());
                    return if allowed { result } else { Err(PeerStatusError::NotFound) };
                },
            }
        }
    }

    /// Caller must hold `self.reconcile_lock`.
    fn is_valid_rpc_incarnation_locked(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        self.is_current_rpc_incarnation_locked(pen_node_id, device_id, member_gen)
            && self.alerts.claimed(pen_node_id).is_none()
    }

    /// Caller must hold `self.reconcile_lock`; identity alerts do not change membership.
    fn is_current_rpc_incarnation_locked(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        !self.stopped.load(Ordering::SeqCst)
            && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
            && self.machine_enabled(device_id) == Some(true)
            && self
                .members
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(pen_node_id)
                .is_some_and(|m| m.member_gen == member_gen)
    }

    fn is_valid_rpc_incarnation(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_host_status(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
        hello: PeerHello,
        status: &PeerHostStatus,
        bytes_in: u64,
        bytes_out: u64,
        count_as_activity: bool,
    ) -> RecordStatusOutcome {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let seq = count_as_activity.then(|| self.next_activity_seq());
        let outcome = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen) {
                return RecordStatusOutcome::InvalidIncarnation;
            }
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                let Some(m) = held.get_mut(pen_node_id) else {
                    return RecordStatusOutcome::InvalidIncarnation;
                };
                if obs_seq <= m.reachability_seq {
                    return RecordStatusOutcome::Superseded;
                }
                m.reachability_seq = obs_seq;
                m.last_hello = Some(hello);
                m.last_seen_at = Some(now);
                let was_working = m.working();
                if status_busy(status) {
                    m.last_busy_at = Some(std::time::Instant::now());
                }
                if m.working() != was_working
                    && self.config.max_work_links > 0
                    && self.has_active_observer()
                {
                    self.work_wake.notify_one();
                }
                m.last_status = Some(status.clone());
                m.version_mismatch = false;
                m.host_unreachable = false;
                if let Some(seq) = seq {
                    m.last_activity_at = std::time::Instant::now();
                    m.last_activity_seq = seq;
                }
            }
            let reported_relay_url = status
                .relay_telemetry
                .as_deref()
                .and_then(|t| t.active_relay_url.clone());
            // Record status frame bytes without trusting an unverified remote self-report to
            // mark the local transport link as relayed.
            self.record_relay_traffic(pen_node_id, bytes_in, bytes_out, None);
            self.record_reported_relay_url(pen_node_id, reported_relay_url);
            if let Some(reported_drain) = status.drain_state {
                let mut map = self.drain_states.lock().unwrap_or_else(|p| p.into_inner());
                if reported_drain == DrainState::Active {
                    map.remove(device_id);
                } else {
                    map.insert(device_id.to_owned(), reported_drain);
                }
            }
            RecordStatusOutcome::Applied
        };
        if outcome == RecordStatusOutcome::Applied {
            self.notify_change();
        }
        outcome
    }

    fn focus_pen_nodes(&self) -> HashSet<String> {
        let folded = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .folded();
        folded
            .into_iter()
            .filter(|(_, level)| matches!(level, MachineInterest::Focus))
            .filter_map(|(device_id, _)| self.bindings.node_of(&device_id))
            .collect()
    }

    /// Fetch live [PeerHostUsage] over Pen 2 for a specific authorized `(pen_node_id, device_id)`.
    pub async fn fetch_host_usage_for_member(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<PeerHostUsage, PeerStatusError> {
        self.fetch_host_usage_for_member_with_refresh(pen_node_id, device_id, false)
            .await
    }

    /// Fetch live [PeerHostUsage] over Pen 2 for a specific authorized `(pen_node_id, device_id)`,
    /// propagating `refresh: true` via `/mesh/usage?refresh=true` when requested.
    pub async fn fetch_host_usage_for_member_with_refresh(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        refresh: bool,
    ) -> Result<PeerHostUsage, PeerStatusError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(PeerStatusError::NotFound);
        }
        let (target, member_gen) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
            )
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
        {
            return Err(PeerStatusError::NotFound);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let run = async {
            let _slot = self.links.gate().admit(DialRank::Direct).await;
            if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                return Err(PeerStatusError::NotFound);
            }
            let mut socket = dial_path(&self.transport, &target, peer_usage_path(refresh))
                .await
                .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
            let check = HelloCheck {
                expect_device: Some(device_id.to_owned()),
            };
            let hello = match read_hello(&mut socket, &check).await {
                Ok(hello) => hello,
                Err(HelloError::Identity) => {
                    self.on_rpc_identity_refused(
                        pen_node_id,
                        device_id,
                        member_gen,
                        "usage peer hello refused: device id mismatch",
                    );
                    return Err(PeerStatusError::IdentityMismatch);
                }
                Err(HelloError::Version) => {
                    self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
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
                        return Err(PeerStatusError::Unreachable(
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
                self.on_rpc_identity_refused(
                    pen_node_id,
                    device_id,
                    member_gen,
                    "usage payload machine id did not match bound device id",
                );
                return Err(PeerStatusError::IdentityMismatch);
            }
            if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                return Err(PeerStatusError::NotFound);
            }
            Ok(usage)
        };
        tokio::time::timeout_at(
            deadline,
            self.guard_peer_rpc(pen_node_id, device_id, member_gen, run),
        )
        .await
        .unwrap_or_else(|_| {
            Err(PeerStatusError::Unreachable(
                "remote host usage request timed out".into(),
            ))
        })
    }

    /// Attaches the live [`crate::ws::peer::PeerAccess`] table so outbound `/mesh/memory`
    /// sync enforces [`crate::ws::peer::PeerCapability::MemorySync`] fail-closed before dialing.
    pub fn set_peer_access(&self, access: Arc<crate::ws::peer::PeerAccess>) {
        *self.peer_access.lock().unwrap_or_else(|p| p.into_inner()) = Some(access);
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
        let Some(access) = self
            .peer_access
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .or_else(|| memory.peer_access())
        else {
            return crate::memory::links::PeerSyncOutcome::Failed(
                "outbound memory sync refused: peer access policy unavailable".to_owned(),
            );
        };
        if !crate::memory::links::is_trusted_outbound_memory_peer(
            Some(&access),
            pen_node_id,
            device_id,
        ) {
            return crate::memory::links::PeerSyncOutcome::Failed(
                "outbound memory sync refused: peer is not a trusted memory sync member".to_owned(),
            );
        }
        let mut state_rx = self.state_tx.subscribe();
        let (target, member_gen) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return crate::memory::links::PeerSyncOutcome::Failed(
                    "peer is not in the mesh".to_owned(),
                );
            };
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
            )
        };
        let refused = || {
            crate::memory::links::PeerSyncOutcome::Failed(
                "peer is no longer enabled or bound".to_owned(),
            )
        };
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return refused();
        }
        let run = async {
            let _slot = self.links.gate().admit(DialRank::Direct).await;
            if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                return refused();
            }
            let socket = match dial_path(&self.transport, &target, PEER_MEMORY_PATH).await {
                Ok(s) => s,
                Err(err) => return crate::memory::links::PeerSyncOutcome::Failed(err.to_string()),
            };
            crate::memory::links::run_client_sync_round_trusted(
                socket,
                memory,
                &access,
                pen_node_id,
                device_id,
                peer_name,
            )
            .await
        };
        tokio::pin!(run);
        loop {
            tokio::select! {
                result = &mut run => return if self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) { result } else { refused() },
                changed = state_rx.changed() => {
                    if changed.is_err() || !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) { return refused(); }
                }
            }
        }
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
    /// The local Pen report is filtered against current members and bindings on every read.
    pub fn fleet_relay_usage(&self) -> Option<goat2_contracts::FleetRelayUsage> {
        if self.stopped.load(Ordering::SeqCst) {
            return None;
        }
        let members = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let report = self
            .relay_day_bytes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let by_device = report
            .as_ref()?
            .iter()
            .filter_map(|(node, bytes)| {
                if !members.contains_key(node) || self.alerts.claimed(node).is_some() {
                    return None;
                }
                self.bindings.device_of(node).map(|device| (device, *bytes))
            })
            .collect();
        goat2_fleet::fleet_relay_usage(by_device)
    }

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
            } else if m.host_unreachable {
                // Unlinked peer whose GOAT host failed to answer (dropped link or failed dial/status):
                // report `goat_off` when Pen still sees the machine online, never `online` with stale counters.
                if m.info.online {
                    MachineState::GoatOff
                } else {
                    MachineState::Offline
                }
            } else if m.info.online {
                MachineState::Online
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
            let cached = (!connected && (sample.is_some() || work.is_some())).then_some(true);
            // Only a path Pen named counts: a link whose pipe wrote no path line (Pen older than 1.9) shows no path,
            // never "direct" (GOAT 1 said "route not confirmed", HubLinkLines.tsx:26 @ 916b5ccc1b2).
            let (path, direct_route) = if connected {
                self.active_route_for_node(node_id)
            } else {
                (None, None)
            };
            machines.push(FleetMachine {
                status: MachineStatus {
                    link: Some(if self.machine_enabled(&device_id) == Some(true) {
                        m.link_status.clone().unwrap_or_else(idle_link_status)
                    } else {
                        idle_link_status()
                    }),
                    enabled: self.machine_enabled(&device_id),
                    machine,
                    state,
                    path,
                    direct_route,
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

    /// Every bound machine's provider limits from its last status (lane goat2_p6_fleet_usage):
    /// the readings the unlinked probe and the status monitor already fetch every 15 s, so this
    /// opens no connection. State and last-seen as [Self::fleet_machines] shows them; a machine
    /// whose last status has no provider reading is left out. Sorted by node id.
    pub fn fleet_usage_machines(&self) -> Vec<goat2_contracts::FleetMachineUsage> {
        let mut providers: HashMap<String, Vec<goat2_contracts::FleetProviderUsage>> = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.iter()
                .filter_map(|(node_id, m)| {
                    let device_id = self.bindings.device_of(node_id)?;
                    let status = m.last_status.as_ref()?;
                    let readings = status
                        .providers
                        .iter()
                        .filter_map(|p| {
                            Some(goat2_contracts::FleetProviderUsage {
                                instance_id: p.instance_id.clone(),
                                driver: p.driver.clone(),
                                display_name: p.display_name.clone(),
                                usage: p.usage.clone()?,
                            })
                        })
                        .collect();
                    Some((device_id, readings))
                })
                .collect()
        };
        self.fleet_machines()
            .into_iter()
            .filter_map(|machine| {
                let readings = providers.remove(&machine.status.machine.node_id)?;
                goat2_fleet::usage::machine_usage(
                    machine.status.machine,
                    machine.status.state,
                    machine.status.last_seen_at,
                    readings,
                )
            })
            .collect()
    }

    /// forget_machine: a bound device id drops its binding and link (its cards go with one scoped reset); only its own
    /// node may bind it again for [FORGET_HOLD], which its next hello does. Never moves a device id to another node.
    /// False when no such device id is bound.
    pub fn forget(self: &Arc<Self>, device: &str) -> bool {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return false;
            }
            let Some(node) = self.bindings.forget_device(device) else {
                return false;
            };
            self.links.remove(device);
            self.close_mux_peer(&node);
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(&node) {
                    m.link_gen = self.next_gen();
                    m.link_status = None;
                    m.connected = false;
                    m.last_hello = None;
                    m.last_status = None;
                    m.version_mismatch = false;
                    m.host_unreachable = false;
                    m.reachability_seq = self.next_gen();
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                }
            }
            self.record_connection_disconnected(&node);
            self.restart_members(&[node.as_str()]);
            self.reconcile_links_locked();
        }
        self.notify_change();
        true
    }

    /// trust_machine: bind the device id the person saw to the refused node, if that is still what the node claims
    /// and the device id is still bound to another node (else Changed; NoAlert without an alert for the node).
    pub fn trust(self: &Arc<Self>, pen_node: &str, device: &str) -> Trust {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Trust::Changed;
            }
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
            self.close_mux_peer(pen_node);
            if let Some(former) = holder.as_deref() {
                self.close_mux_peer(former);
                {
                    let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                    for id in [pen_node, former] {
                        if let Some(m) = held.get_mut(id) {
                            m.link_gen = self.next_gen();
                            m.link_status = None;
                            m.connected = false;
                            m.last_status = None;
                            m.version_mismatch = false;
                            m.host_unreachable = false;
                            m.reachability_seq = self.next_gen();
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
            self.reconcile_links_locked();
        }
        self.notify_change();
        Trust::Done
    }

    /// Reconcile active [RemoteLinks] and status monitors against the folded UI interest table,
    /// enforcing R5 LRU `max_active_links` capacity eviction.
    fn reconcile_links(self: &Arc<Self>) {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.reconcile_links_locked();
    }

    /// Reconciles links under `reconcile_lock` and reports whether `device_id` already had an
    /// active link prior to this reconcile and still has one afterward (eliminating TOCTOU on
    /// `already_linked` before `nudge()`).
    fn reconcile_links_preserving_existing(self: &Arc<Self>, device_id: &str) -> bool {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let existed = self.links.has_link(device_id);
        self.reconcile_links_locked();
        existed && self.links.has_link(device_id)
    }

    /// Caller must hold `self.reconcile_lock`.
    fn reconcile_links_locked(self: &Arc<Self>) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let (mut folded_by_device, mut priorities, child_ranks, has_interest) = {
            let interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            (
                interests.folded(),
                interests.priorities(),
                interests.child_ranks(),
                interests.has_any_interest(),
            )
        };
        let observer_active = self.has_active_observer_with_interest_flag(has_interest);
        let mut wanted_by_node: BTreeMap<String, MachineInterest> = BTreeMap::new();
        let mut to_attach: Vec<(String, SnapshotMember, u64)> = Vec::new();
        let mut to_detach: Vec<String> = Vec::new();
        let mut disconnected_nodes: Vec<String> = Vec::new();
        let mut capacity_evicted: Vec<(String, bool)> = Vec::new();
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());

            // Working machines (a status with running or waiting threads within WORK_GRACE) are wanted like a host
            // hold while this host has an active UI/phone subscriber or explicit interest/hold (fleet scale F1 +
            // P0-2 Client-Gated Star: headless workers with zero observers open zero background links).
            let working: HashSet<String> = if observer_active {
                held.iter()
                    .filter(|(_, m)| self.member_working(m))
                    .filter_map(|(node_id, _)| self.bindings.device_of(node_id))
                    .collect()
            } else {
                HashSet::new()
            };
            for device in &working {
                folded_by_device
                    .entry(device.clone())
                    .or_insert(MachineInterest::Visible);
                let priority = priorities.entry(device.clone()).or_insert(PRIORITY_WORK);
                *priority = (*priority).max(PRIORITY_WORK);
            }
            *self.last_working.lock().unwrap_or_else(|p| p.into_inner()) = working.clone();

            // Collect all bound wanted candidates (`Focus` or `Visible`) and enforce `max_active_links`
            // by priority (`Focus`, UI-visible, launched-child machines of open threads, host holds
            // only); launched-child machines among themselves by launch order (newest first), all
            // others by most recent activity (tie-break by `device_id`). Launched-child machines that
            // miss those slots, whatever else wants them, take up to `max_child_links` extra ones in
            // launch order. Working machines that still miss out take up to `max_work_links` extra ones, in the
            // same order.
            struct Candidate {
                node_id: String,
                device_id: String,
                priority: u8,
                child_rank: Option<usize>,
                working: bool,
                at: std::time::Instant,
                seq: u64,
            }
            let mut candidates: Vec<Candidate> = Vec::new();
            for (node_id, m) in held.iter() {
                let Some(device_id) = self.bindings.device_of(node_id) else {
                    continue;
                };
                if self.machine_enabled(&device_id) != Some(true) {
                    continue;
                }
                if let Some(level) = folded_by_device.get(&device_id)
                    && matches!(level, MachineInterest::Focus | MachineInterest::Visible)
                {
                    let priority = priorities
                        .get(&device_id)
                        .copied()
                        .unwrap_or(interest_rank(level));
                    candidates.push(Candidate {
                        node_id: node_id.clone(),
                        child_rank: child_ranks.get(&device_id).copied(),
                        working: working.contains(&device_id),
                        device_id,
                        priority,
                        at: m.last_activity_at,
                        seq: m.last_activity_seq,
                    });
                }
            }
            candidates.sort_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| {
                        if a.priority == PRIORITY_CHILD {
                            a.child_rank.cmp(&b.child_rank)
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    })
                    .then_with(|| b.at.cmp(&a.at))
                    .then_with(|| b.seq.cmp(&a.seq))
                    .then_with(|| a.device_id.cmp(&b.device_id))
            });
            let base = self.config.max_active_links;
            let mut admitted: HashSet<String> = HashSet::new();
            let mut missed_children: Vec<(usize, String, bool)> = Vec::new();
            let mut missed_work: Vec<String> = Vec::new();
            for (index, candidate) in candidates.into_iter().enumerate() {
                if index < base {
                    admitted.insert(candidate.node_id);
                } else if let Some(rank) = candidate.child_rank {
                    missed_children.push((rank, candidate.node_id, candidate.working));
                } else if candidate.working {
                    missed_work.push(candidate.node_id);
                }
            }
            missed_children.sort();
            for (index, (_, node_id, working)) in missed_children.into_iter().enumerate() {
                if index < self.config.max_child_links {
                    admitted.insert(node_id);
                } else if working {
                    missed_work.push(node_id);
                }
            }
            admitted.extend(missed_work.into_iter().take(self.config.max_work_links));

            for (node_id, m) in held.iter_mut() {
                let Some(device_id) = self.bindings.device_of(node_id) else {
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                    continue;
                };
                let level_opt = folded_by_device.get(&device_id);
                let is_wanted = level_opt.is_some_and(|l| {
                    matches!(l, MachineInterest::Focus | MachineInterest::Visible)
                });
                if is_wanted && admitted.contains(node_id) {
                    if let Some(level) = level_opt {
                        wanted_by_node.insert(node_id.clone(), level.clone());
                    }
                    if !self.links.has_link(&device_id) {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        to_attach.push((device_id.clone(), m.info.clone(), m.link_gen));
                    }
                    if m.status_task.is_none() {
                        let links = Arc::downgrade(self);
                        let nid = node_id.clone();
                        let did = device_id.clone();
                        m.status_task = Some(tokio::spawn(status_monitor(links, nid, did)));
                    }
                } else {
                    let had_status_task = m.status_task.is_some();
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                    let had_link = self.links.has_link(&device_id);
                    if had_link {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        to_detach.push(device_id);
                    }
                    if m.connected {
                        m.connected = false;
                        disconnected_nodes.push(node_id.clone());
                    }
                    if is_wanted {
                        capacity_evicted.push((node_id.clone(), had_link || had_status_task));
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
        let mut evicted_count = 0u64;
        for (node_id, had_link_or_task) in capacity_evicted {
            let closed_mux = self.close_mux_peer(&node_id);
            if had_link_or_task || closed_mux {
                evicted_count += 1;
            }
        }
        if evicted_count > 0 {
            self.lru_evictions
                .fetch_add(evicted_count, Ordering::Relaxed);
        }
        for (device_id, info, link_gen) in to_attach {
            self.attach_link(&device_id, &info, link_gen);
        }
    }

    /// Evict idle pooled multiplexed streams (non-`Focus` streams unused for at least
    /// `config.idle_evict_after`) and detach any stale links no live client currently wants.
    ///
    /// Never mutates client-held `InterestState` and never stops wanted-but-offline links from
    /// continuing to back off and reconnect when the peer returns.
    pub fn evict_idle_links(&self) -> usize {
        let count = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return 0;
            }
            let (folded_by_device, has_interest) = {
                let interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
                (interests.folded(), interests.has_any_interest())
            };
            let observer_active = self.has_active_observer_with_interest_flag(has_interest);
            let wanted_devices: HashSet<String> = folded_by_device
                .iter()
                .filter(|(_, level)| {
                    matches!(level, MachineInterest::Focus | MachineInterest::Visible)
                })
                .map(|(device_id, _)| device_id.clone())
                .collect();
            let focus_nodes: HashSet<String> = folded_by_device
                .iter()
                .filter(|(_, level)| matches!(level, MachineInterest::Focus))
                .filter_map(|(device_id, _)| self.bindings.node_of(device_id))
                .collect();

            // Only detach card links that NO live client currently wants.
            let mut detached_links: Vec<(String, String)> = Vec::new();
            let mut disconnected_nodes: Vec<String> = Vec::new();
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                for (node_id, m) in held.iter_mut() {
                    let Some(device_id) = self.bindings.device_of(node_id) else {
                        continue;
                    };
                    if wanted_devices.contains(&device_id)
                        || (observer_active && self.member_working(m))
                    {
                        continue;
                    }
                    if m.last_activity_at.elapsed() < self.config.idle_evict_after {
                        continue;
                    }
                    let had_active = self.links.has_link(&device_id) || m.status_task.is_some();
                    if had_active {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        if let Some(st) = m.status_task.take() {
                            st.abort();
                        }
                        if m.connected {
                            m.connected = false;
                            disconnected_nodes.push(node_id.clone());
                        }
                        detached_links.push((node_id.clone(), device_id));
                    }
                }
            }
            for node_id in disconnected_nodes {
                self.record_connection_disconnected(&node_id);
            }

            let detached_link_nodes: HashSet<String> =
                detached_links.iter().map(|(n, _)| n.clone()).collect();
            let mut evicted_mux_nodes: Vec<String> = Vec::new();
            let mut dropped_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
            {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                pool.conns.retain(|_, c| !c.is_closed());
                let candidates: Vec<String> = pool
                    .conns
                    .iter()
                    .filter(|(node_id, conn)| {
                        detached_link_nodes.contains(*node_id)
                            || (!focus_nodes.contains(*node_id)
                                && conn.last_used().0.elapsed() >= self.config.idle_evict_after)
                    })
                    .map(|(node_id, _)| node_id.clone())
                    .collect();
                for node_id in candidates {
                    if let Some(conn) = pool.conns.remove(&node_id) {
                        dropped_conns.push(conn);
                        evicted_mux_nodes.push(node_id);
                    }
                }
            }
            drop(dropped_conns);

            if !detached_links.is_empty() {
                for (_, device_id) in &detached_links {
                    self.links.remove(device_id);
                }
                self.wanted_tx.send_if_modified(|cur| {
                    let before = cur.len();
                    cur.retain(|node_id, _| !detached_link_nodes.contains(node_id));
                    cur.len() != before
                });
            }

            let mut all_evicted = detached_link_nodes;
            all_evicted.extend(evicted_mux_nodes);
            let count = all_evicted.len();
            if count > 0 {
                self.lru_evictions
                    .fetch_add(count as u64, Ordering::Relaxed);
            }
            count
        };
        if count > 0 {
            self.notify_change();
        }
        count
    }

    fn attach_link(self: &Arc<Self>, device_id: &str, info: &SnapshotMember, link_gen: u64) {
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
            link_gen,
            pen_links: Arc::downgrade(self),
        };
        let rank = self.dial_rank_for_node(&info.node_id);
        if let Err(err) = self.links.add(machine, source, rank) {
            match err {
                AttachError::Attached => tracing::warn!(
                    node = %info.node_id,
                    device = %device_id,
                    "remote card link refused: device id already has an active link"
                ),
                AttachError::Full => tracing::warn!(
                    node = %info.node_id,
                    device = %device_id,
                    cap = self.links.hub().machine_cap(),
                    "remote card link refused: host reached its remote machine link cap"
                ),
            }
        }
    }

    fn on_link_connected(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        link_gen: u64,
        hello: PeerHello,
    ) -> Option<u64> {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let seq = self.next_activity_seq();
        let conn_gen = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return None;
            }
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let m = held.get_mut(pen_node_id)?;
            if m.link_gen != link_gen
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
            {
                return None;
            }
            let conn_gen = self.next_gen();
            m.conn_gen = conn_gen;
            m.connected = true;
            m.version_mismatch = false;
            m.host_unreachable = false;
            m.reachability_seq = self.next_gen();
            m.last_hello = Some(hello);
            m.last_seen_at = Some(now);
            m.last_activity_at = std::time::Instant::now();
            m.last_activity_seq = seq;
            drop(held);
            // A new session: its path is unknown until its pipe's path line is read (on_link_path).
            self.record_connection_disconnected(pen_node_id);
            conn_gen
        };
        self.notify_change();
        // Trigger a fresh status fetch on every connect/reconnect so FleetSnapshot updates live.
        // Hold only Weak<PenLinks> so a pending fetch never extends PenLinks past stop().
        let weak = Arc::downgrade(self);
        let nid = pen_node_id.to_owned();
        let did = device_id.to_owned();
        tokio::spawn(async move {
            if let Some(this) = weak.upgrade() {
                let _ = this
                    .fetch_host_status_for_member_inner(&nid, &did, false)
                    .await;
            }
        });
        Some(conn_gen)
    }

    fn on_link_disconnected(&self, pen_node_id: &str, link_gen: u64, conn_gen: u64) {
        let changed = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let matched = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && m.conn_gen == conn_gen
                    && m.connected
                {
                    m.connected = false;
                    m.host_unreachable = true;
                    m.reachability_seq = self.next_gen();
                    true
                } else {
                    false
                }
            };
            if matched {
                self.record_connection_disconnected(pen_node_id);
            }
            matched
        };
        if changed {
            self.notify_change();
        }
    }

    /// The card link `(link_gen, conn_gen)` of `pen_node_id` learned the path its session won: recorded and published
    /// while that connection is the current one; a late line from an older connection changes nothing.
    fn on_link_path(&self, pen_node_id: &str, link_gen: u64, conn_gen: u64, path: &PenPath) {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let current = self
                .members
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(pen_node_id)
                .is_some_and(|m| m.link_gen == link_gen && m.conn_gen == conn_gen && m.connected);
            if !current {
                return;
            }
            self.record_link_path(pen_node_id, path);
        }
        self.notify_change();
    }

    fn on_card_unreachable(&self, pen_node_id: &str, device_id: &str, link_gen: u64) {
        let changed = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id)
                && m.link_gen == link_gen
                && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                && !m.connected
            {
                m.reachability_seq = self.next_gen();
                if !m.host_unreachable {
                    m.host_unreachable = true;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.notify_change();
        }
    }

    fn on_rpc_unreachable(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
    ) {
        let changed = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen) {
                return;
            }
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id)
                && !m.connected
                && obs_seq > m.reachability_seq
            {
                m.reachability_seq = obs_seq;
                if !m.host_unreachable {
                    m.host_unreachable = true;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.notify_change();
        }
    }

    fn on_card_identity_refused(&self, pen_node_id: &str, device_id: &str, link_gen: u64) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            tracing::warn!(
                node = %pen_node_id,
                device = %device_id,
                "mesh hello refused: the node named another device id"
            );
            self.alerts.raise(
                pen_node_id,
                device_id,
                Refusal::NodeChanged {
                    before: device_id.to_owned(),
                },
                None,
            );
            self.close_mux_peer(pen_node_id);
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    fn on_card_version_mismatch(&self, pen_node_id: &str, device_id: &str, link_gen: u64) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    m.version_mismatch = true;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            tracing::warn!(
                node = %pen_node_id,
                device = %device_id,
                "mesh hello refused: protocol version mismatch"
            );
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    fn on_rpc_identity_refused(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        msg: &str,
    ) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.member_gen == member_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            tracing::warn!(node = %pen_node_id, device = %device_id, "{msg}");
            self.alerts.raise(
                pen_node_id,
                device_id,
                Refusal::NodeChanged {
                    before: device_id.to_owned(),
                },
                None,
            );
            self.close_mux_peer(pen_node_id);
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    fn on_rpc_version_mismatch(&self, pen_node_id: &str, device_id: &str, member_gen: u64) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.member_gen == member_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    m.version_mismatch = true;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    fn resolve_authorized_member(&self, device_id: &str) -> Option<(String, SnapshotMember)> {
        if self.machine_enabled(device_id) != Some(true) {
            return None;
        }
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

    /// Whether `pen_node_id`'s card link is connected now (its path may still be unknown).
    pub fn is_member_connected(&self, pen_node_id: &str) -> bool {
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
    /// Caller must hold `self.reconcile_lock`.
    fn restart_members(self: &Arc<Self>, nodes: &[&str]) {
        let mut updated: Vec<(String, u64)> = Vec::new();
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            for (node_id, m) in held.iter_mut().filter(|(n, _)| nodes.contains(&n.as_str())) {
                m.member_gen = self.next_gen();
                m.task.abort();
                m.task = tokio::spawn(member(
                    Arc::downgrade(self),
                    m.info.clone(),
                    m.member_gen,
                    nodes.len(),
                ));
                updated.push((node_id.clone(), m.member_gen));
            }
        }
        if !updated.is_empty() {
            let mut dropped_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
            {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                for (node_id, member_gen) in updated {
                    if !pool.stopped {
                        pool.active_members.insert(node_id.clone(), member_gen);
                    }
                    let gen_entry = pool.peer_gen.entry(node_id.clone()).or_insert(0);
                    *gen_entry = gen_entry.wrapping_add(1);
                    pool.legacy_no_mux.remove(&node_id);
                    if let Some(conn) = pool.conns.remove(&node_id) {
                        dropped_conns.push(conn);
                    }
                }
            }
            drop(dropped_conns);
        }
    }

    /// Explicitly stop every background probe/status task, close all pooled mux streams, and detach
    /// all remote links held by this Pen session (called on session end in `pen_service::ClearOnDrop`
    /// and on [Drop]).
    pub fn stop(&self) {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            self.stopped.store(true, Ordering::SeqCst);
            if let Some(task) = self
                .relay_sample_task
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                task.abort();
            }
            *self
                .relay_day_bytes
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = None;
            if let Some(reaper) = self
                .reaper_task
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                reaper.abort();
            }
            if let Some(probe) = self
                .unlinked_probe_task
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                probe.abort();
            }
            self.pending_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            self.close_all_mux();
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
                self.alerts.clear(&node);
                self.record_connection_disconnected(&node);
            }
            self.wanted_tx.send_if_modified(|cur| {
                let changed = !cur.is_empty();
                cur.clear();
                changed
            });
        }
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

    /// Membership and trust for inbound authorization, independent of the outbound switch.
    pub fn is_authorized_bound_peer(&self, node_id: &str) -> bool {
        self.has_member(node_id)
            && self.bindings.device_of(node_id).is_some()
            && self.alerts.claimed(node_id).is_none()
    }

    /// Resolve a remote peer by Pen `node_id`, bound `device_id`, or member `name` for Pen 2 RPC.
    ///
    /// Refuses any Pen node with an active identity alert or without an established TOFU device
    /// binding, so RPC dispatch never bypasses device-identity verification.
    pub fn resolve_peer(self: &Arc<Self>, host: &str) -> Option<ResolvedPenPeer> {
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
        if self.machine_enabled(&device) != Some(true) {
            return None;
        }
        Some(ResolvedPenPeer {
            transport: Arc::new(EnabledPeerTransport {
                links: Arc::downgrade(self),
                inner: self.transport.clone(),
                device: device.clone(),
                node: matched.info.node_id.clone(),
                member_gen: matched.member_gen,
            }),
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

// A resolved peer may be retained by callers. Fence both future opens and already-open
// outbound streams against disable, forget, membership replacement, and session stop.
struct EnabledPeerTransport {
    links: Weak<PenLinks>,
    inner: Arc<dyn PeerTransport>,
    device: String,
    node: String,
    member_gen: u64,
}
impl PeerTransport for EnabledPeerTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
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
            let opening = inner.open(target);
            tokio::pin!(opening);
            let mut stream = loop {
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
            Ok(Box::pin(client) as PeerIo)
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

/// Pen reports traffic every two minutes; sample once per session, immediately and thereafter.
async fn relay_sample_loop(links: Weak<PenLinks>, node: PenNode) {
    let mut tick = tokio::time::interval(Duration::from_secs(120));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let report = tokio::time::timeout(
            Duration::from_secs(5),
            goat2_mesh::pen::relay_bytes_24h(&node),
        )
        .await
        .ok()
        .and_then(Result::ok);
        let Some(links) = links.upgrade() else { return };
        if links.stopped.load(Ordering::SeqCst) {
            return;
        }
        let before = links.fleet_relay_usage();
        {
            let mut cached = links
                .relay_day_bytes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if links.stopped.load(Ordering::SeqCst) {
                return;
            }
            *cached = report;
        }
        if before != links.fleet_relay_usage() {
            links.notify_change();
        }
    }
}

/// Periodically reaps idle non-`Focus` links and pooled multiplexed streams (R5).
/// Holds only a [Weak] reference so it never prevents [PenLinks] from dropping when a session ends.
///
/// It also re-checks which machines are working (fleet scale F1): at once when a status starts or stops showing
/// running or waiting threads (`work_wake`), and on every tick for machines whose [WORK_GRACE] ran out.
async fn idle_reaper(
    links: Weak<PenLinks>,
    interval: Duration,
    work_wake: Arc<tokio::sync::Notify>,
    mut subscriber_rx: watch::Receiver<u64>,
    mut observer_rx: watch::Receiver<u64>,
) {
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let ticked = tokio::select! {
            _ = tick.tick() => true,
            _ = work_wake.notified() => false,
            res = subscriber_rx.changed() => {
                if res.is_err() {
                    return;
                }
                false
            }
            res = observer_rx.changed() => {
                if res.is_err() {
                    return;
                }
                false
            }
        };
        let Some(links) = links.upgrade() else {
            return;
        };
        links.reconcile_working();
        if ticked {
            let _ = links.evict_idle_links();
        }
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
                .fetch_host_status_for_member_inner(&pen_node_id, &device_id, false)
                .await;
        }
    }
}

// A sweep can be aborted while its queued probes have not started. Only remove
// reservations owned by this sweep, including when its future is dropped.
struct ProbeReservations {
    links: Weak<PenLinks>,
    generation: u64,
}

impl Drop for ProbeReservations {
    fn drop(&mut self) {
        if let Some(links) = self.links.upgrade() {
            links
                .active_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|_, owner| *owner != self.generation);
        }
    }
}

/// Periodically probes bound, Pen-online, unlinked peers via one-shot `/mesh/host_status` so:
/// 1. A Summary or LRU-evicted peer whose GOAT host is down (at startup or later) flips to `GoatOff`
///    automatically without waiting for an explicit status query.
/// 2. A peer whose Pen came online before GOAT finished starting after a reboot automatically
///    recovers to `Online` once GOAT listens.
/// 3. Reboot recheck wakeups from `sync()` run through this same bounded concurrency-4 worker and
///    coalesce per node across repeated flaps.
///
/// Holds only a [Weak] reference across sleeps so it never prevents [PenLinks] from dropping.
async fn unlinked_probe_loop(
    links: Weak<PenLinks>,
    interval: Duration,
    wake: Arc<tokio::sync::Notify>,
    mut subscriber_rx: watch::Receiver<u64>,
) {
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let full_sweep = tokio::select! {
            _ = tick.tick() => true,
            _ = wake.notified() => false,
            res = subscriber_rx.changed() => {
                if res.is_err() {
                    return;
                }
                true
            }
        };
        let Some(links) = links.upgrade() else {
            return;
        };
        if links.stopped.load(Ordering::SeqCst) {
            return;
        }
        // Client-Gated Star (P0-2): headless hosts with zero UI/phone subscribers and no
        // explicit interest/holds skip periodic full-mesh status probes completely.
        if full_sweep && !links.has_active_observer() {
            continue;
        }
        let reservation_gen = links.next_gen();
        let targets: Vec<(String, String)> = {
            let mut active = links
                .active_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let targets: Vec<(String, String)> = if full_sweep {
                let mut pending: HashMap<String, String> = links
                    .pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .drain()
                    .collect();
                let held = links.members.lock().unwrap_or_else(|p| p.into_inner());
                for (node_id, m) in held.iter() {
                    if !m.info.online || m.connected || links.alerts.claimed(node_id).is_some() {
                        continue;
                    }
                    let Some(device_id) = links.bindings.device_of(node_id) else {
                        continue;
                    };
                    if links.links.has_link(&device_id) {
                        continue;
                    }
                    pending.insert(node_id.clone(), device_id);
                }
                pending.into_iter().collect()
            } else {
                links
                    .pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .drain()
                    .collect()
            };
            targets
                .into_iter()
                .filter(|(node, _)| {
                    if active.contains_key(node) {
                        false
                    } else {
                        active.insert(node.clone(), reservation_gen);
                        true
                    }
                })
                .collect()
        };
        if targets.is_empty() {
            continue;
        }
        let _reservations = ProbeReservations {
            links: Arc::downgrade(&links),
            generation: reservation_gen,
        };
        futures_util::stream::iter(targets)
            .for_each_concurrent(4, |(nid, did)| {
                let links = links.clone();
                async move {
                    let mut changed = links.state_tx.subscribe();
                    let generation = links.members.lock().unwrap_or_else(|p| p.into_inner()).get(&nid).map(|m| (m.member_gen, m.link_gen));
                    if let Some((generation, link_gen)) = generation
                        && links.is_valid_rpc_incarnation(&nid, &did, generation)
                    {
                        let probe = links.probe_unlinked_host_status(&nid, &did);
                        tokio::pin!(probe);
                        loop {
                            tokio::select! {
                                _ = &mut probe => break,
                                result = changed.changed() => if result.is_err() || !links.is_valid_rpc_incarnation(&nid, &did, generation) { break; },
                            }
                        }
                        if links.alerts.claimed(&nid).is_some() {
                            links.set_probe_link_status(&nid, &did, generation, link_gen, idle_link_status());
                        }
                    }
                    let mut active = links.active_rechecks.lock().unwrap_or_else(|p| p.into_inner());
                    if active.get(&nid) == Some(&reservation_gen) { active.remove(&nid); }
                }
            })
            .await;
    }
}

/// Upper bound on an unbound `member()` probe's randomized initial jitter.
///
/// Small meshes (`peers < 4`) return `Duration::ZERO` so interactive single-peer pairing stays
/// immediate; larger fleets spread simultaneous probes over `0..=FIRST_DIAL_JITTER * min(peers/4, 16)`
/// (up to 4 s at 64+ peers) to avoid stampeding `DialGate`.
fn member_probe_initial_jitter_max(peer_count: usize) -> Duration {
    let scale = (peer_count / 4).min(16) as u32;
    goat2_mesh::link::FIRST_DIAL_JITTER.saturating_mul(scale)
}

fn member_probe_initial_jitter(peer_count: usize, random: f64) -> Duration {
    let max = member_probe_initial_jitter_max(peer_count);
    if max.is_zero() {
        return Duration::ZERO;
    }
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    max.mul_f64(r)
}

/// One member: learn and check its machine (a probe dial through the gate, unless its binding is known);
/// once bound, reconcile against UI interest (a refused member is tried again later and stays refused until forgotten).
/// Holds only a [Weak] reference across sleeps so it never prevents [PenLinks] from dropping.
async fn member(weak: Weak<PenLinks>, info: SnapshotMember, member_gen: u64, peer_count: usize) {
    let target = ServiceTarget {
        node_id: info.node_id.clone(),
        noise_pub: info.noise_pub.clone(),
    };
    let initial_wait = weak.upgrade().and_then(|links| {
        if links.stopped.load(Ordering::SeqCst) || links.bindings.device_of(&info.node_id).is_some()
        {
            return None;
        }
        let jitter = member_probe_initial_jitter(peer_count, rand::random());
        if jitter.is_zero() {
            None
        } else {
            Some((jitter, links.state_tx.subscribe()))
        }
    });
    if let Some((jitter, mut changed)) = initial_wait {
        let sleep = tokio::time::sleep(jitter);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                res = changed.changed() => {
                    if res.is_err() {
                        return;
                    }
                    let Some(links) = weak.upgrade() else {
                        return;
                    };
                    if links.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    let still_current = links
                        .members
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(&info.node_id)
                        .is_some_and(|m| m.member_gen == member_gen);
                    if !still_current {
                        return;
                    }
                    if links.bindings.device_of(&info.node_id).is_some() {
                        break;
                    }
                }
            }
        }
    }
    let mut failures = 0u32;
    loop {
        let sleep_for = {
            let Some(links) = weak.upgrade() else {
                return;
            };
            if links.stopped.load(Ordering::SeqCst) {
                return;
            }
            if links.bindings.device_of(&info.node_id).is_some() {
                links.reconcile_links();
                links.notify_change();
                return;
            }
            let probe = async {
                let rank = links.dial_rank_for_node(&info.node_id);
                let _slot = links.links.gate().admit(rank).await;
                tokio::time::timeout(OPEN_MACHINE_TIMEOUT, async {
                    let (mut socket, session_path) =
                        dial_path_with(&links.transport, &target, PEER_CARDS_PATH)
                            .await
                            .ok()?;
                    if let Some(path_watch) = session_path
                        && let Some(seen) = path_watch.borrow().clone()
                    {
                        links.record_observed_path_hint(&info.node_id, &seen);
                    }
                    read_hello(&mut socket, &HelloCheck::default()).await.ok()
                })
                .await
                .ok()
                .flatten()
            };
            match probe.await {
                Some(hello) => {
                    let decision = {
                        let _reconcile = links
                            .reconcile_lock
                            .lock()
                            .unwrap_or_else(|p| p.into_inner());
                        let still_current = !links.stopped.load(Ordering::SeqCst)
                            && links
                                .members
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .get(&info.node_id)
                                .is_some_and(|m| {
                                    m.member_gen == member_gen && m.info.noise_pub == info.noise_pub
                                });
                        if !still_current {
                            return;
                        }
                        let now =
                            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                        let names = |node: &str| links.member_name(node);
                        let decision = decide(
                            &links.bindings,
                            &links.alerts,
                            &info.node_id,
                            &hello,
                            &now,
                            names,
                        );
                        if matches!(decision, Decision::Link(_)) {
                            {
                                let mut held =
                                    links.members.lock().unwrap_or_else(|p| p.into_inner());
                                if let Some(m) = held.get_mut(&info.node_id) {
                                    m.last_hello = Some(hello);
                                    m.last_seen_at = Some(now);
                                }
                            }
                            links.reconcile_links_locked();
                        }
                        decision
                    };
                    match decision {
                        Decision::Link(_) => {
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
