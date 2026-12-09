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

mod bindings;
mod card_source;
mod fleet_rows;
mod host_status;
mod link_events;
mod live_heads;
mod machines;
mod mux;
mod peers;
mod reconcile;
mod relay;
mod tasks;
mod transport;
mod usage;

pub use bindings::*;
pub use card_source::*;
use tasks::*;
pub use transport::*;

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
///
/// Live heads (Plane ①, FLEET-WIRE-2, `pen_links/live_heads.rs`) make this cap a cost choice, not a visibility one:
/// every bound machine's running and needs-you threads (up to 64 heads each, the rest counted in `overflow`) reach
/// `FleetMachine.liveHeads` from the 15 s status it already sends, linked or not, so 60-100 busy machines stay
/// listed even with `max_work_links` at 8 or 0. A work link adds only what heads leave out: the full cards (finished
/// threads, previews) and live card changes between statuses. [PenLinksConfig::max_work_links] sets it per host.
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
    /// The authenticated link came up, but the peer's host status could not be read and no earlier status is
    /// cached, so the machine has nothing to show yet. Retrying may succeed.
    StatusUnavailable,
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
        // Counted from the stream's creation, then from each message, whenever the reader task first runs.
        let mut silent_at = tokio::time::Instant::now() + crate::remote_links::PEER_SILENCE_TIMEOUT;
        let reader_task = tokio::spawn(async move {
            // The serving host pings every interval; nothing at all for PEER_SILENCE_TIMEOUT is a dead stream (a
            // half-open socket, or a remote host that stopped serving behind live Pen daemons).
            loop {
                let msg = match tokio::time::timeout_at(silent_at, stream.next()).await {
                    Err(_) => {
                        tracing::info!(
                            "a multiplexed peer stream sent nothing within the silence timeout: closing it"
                        );
                        break;
                    }
                    Ok(None) => break,
                    Ok(Some(msg)) => msg,
                };
                silent_at = tokio::time::Instant::now() + crate::remote_links::PEER_SILENCE_TIMEOUT;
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
    /// Every bound machine's live heads (Plane ①), pulled only when a status announces a hash this hub lacks.
    live_heads: live_heads::LiveHeadsHub,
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
            live_heads: live_heads::LiveHeadsHub::default(),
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

// A sweep can be aborted while its queued probes have not started. Only remove
// reservations owned by this sweep, including when its future is dropped.
struct ProbeReservations {
    links: Weak<PenLinks>,
    generation: u64,
}

#[cfg(test)]
#[path = "pen_links_tests.rs"]
mod tests;
