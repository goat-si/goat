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
    DEFAULT_MAX_PARALLEL_DIRECT, DirectClass, DirectFailureDiagnostics, DirectFailureReason,
    PathWatch, PenChannel, PenNode, PenPath, ServiceTarget, SnapshotMember, SnapshotRelay,
};
use goat2_mesh::relay_health::{FailoverReason, RelayFailoverTelemetry, RelaySelector};
use goat2_mesh::remote::AttachError;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

use crate::remote_links::{
    CardsAsk, HelloCheck, HelloError, PeerHello, RemoteLinks, WsConn, read_hello, start_cards_with,
};
use crate::ws::peer::{
    LiveHeadsSince, MESH_CAP_MUX, PEER_CARDS_PATH, PEER_HOST_STATUS_PATH, PEER_MEMORY_PATH,
    PEER_MUX_PATH, PeerHostStatus, PeerHostUsage, PeerIo, PeerMuxOp, PeerMuxRequest,
    PeerMuxResponse, peer_status_hash, peer_usage_path,
};

mod bindings;
mod card_source;
mod direct_hint;
mod enabled_transport;
mod fleet_rows;
mod host_status;
mod interest;
mod link_events;
mod live_heads;
mod machines;
mod memory_backoff;
mod mux;
mod mux_conn;
pub(crate) mod peer_rpc;
mod peer_streams;
mod peers;
mod probe_wait;
mod reconcile;
mod relay;
mod relay_uplink;
mod tasks;
mod transport;
mod usage;

pub use bindings::*;
pub use card_source::*;
use interest::*;
use mux_conn::*;
pub use peers::PenHubState;
use relay::PeerRelayState;
use tasks::*;
pub use transport::*;

/// Initial retry delay for a refused node; doubles per consecutive refusal up to [REFUSED_RETRY_MAX]
/// (wakes immediately if a relevant binding changes).
const REFUSED_RETRY: Duration = Duration::from_secs(60);

/// Cap on the exponential backoff between retries of a permanently refused hello (Audit #9 P0-1).
const REFUSED_RETRY_MAX: Duration = Duration::from_secs(60 * 60);

pub(super) fn refused_retry_delay(consecutive_refusals: u32) -> Duration {
    let shift = consecutive_refusals.saturating_sub(1).min(16);
    REFUSED_RETRY
        .saturating_mul(1u32 << shift)
        .min(REFUSED_RETRY_MAX)
}

/// Bounded wait for `open_machine` to establish an authenticated Pen 2 link to a remote peer.
const OPEN_MACHINE_TIMEOUT: Duration = Duration::from_secs(10);

/// Bounded wait for a single Pen 2 `host.status` peer RPC (strict per-peer deadline so dead peers never stall callers).
pub const HOST_STATUS_RPC_TIMEOUT: Duration = Duration::from_secs(3);

/// The budget for opening a peer's stream before a status request can run: a cold Pen dial through a relay plus the
/// mesh hello routinely takes longer than [HOST_STATUS_RPC_TIMEOUT], and spending the round-trip budget on it timed
/// healthy relayed peers out to `MachineState::GoatOff`. A request's whole budget is this plus the round trip.
pub const HOST_STATUS_DIAL_TIMEOUT: Duration = Duration::from_secs(10);

/// Consecutive unreachable status outcomes before a member shows `MachineState::GoatOff`: one lost round trip on a
/// relayed path is not a host that stopped serving.
const UNREACHABLE_AFTER_FAILURES: u32 = 2;

/// Minimum post-gate remote wait required before a caller timeout on `fetch_host_status_for_member`
/// may mark the peer `host_unreachable`. Prevents local `DialGate` / `dial_lock` waits, retries,
/// or legacy fallbacks that leave only milliseconds of caller budget from falsely poisoning a
/// healthy peer to `MachineState::GoatOff`.
const MIN_REMOTE_TIMEOUT_OBSERVATION: Duration = Duration::from_secs(2);

/// Periodic refresh cadence for live status of machines with active UI interest (`Focus`/`Visible`).
const STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(15);
/// The refresh cadence of a linked machine no one has in focus after [QUIET_POLLS_TO_SLOW] quiet
/// statuses in a row (the same slow-changing part, thread counts and live heads; nothing running
/// or waiting), and after twice as many. Any change, or focus, brings it back to
/// [STATUS_REFRESH_INTERVAL].
const STATUS_REFRESH_QUIET: Duration = Duration::from_secs(45);
const STATUS_REFRESH_IDLE: Duration = Duration::from_secs(60);
const QUIET_POLLS_TO_SLOW: u32 = 2;

/// Periodic reachability probe cadence for bound, Pen-online, unlinked peers (Summary or LRU-evicted),
/// so a dead GOAT host flips to `MachineState::GoatOff` and a late-starting GOAT host recovers to
/// `MachineState::Online` without keeping persistent links or pooled mux streams open.
const DEFAULT_UNLINKED_PROBE_INTERVAL: Duration = Duration::from_secs(15);

/// How long a status the machine itself sent counts as live for a machine shown online without a card link: three
/// unlinked probe rounds. Within it the fleet row is not `cached` (a last-known record), so a reachable machine
/// that has no link yet is not shown greyed out as last known and stays pickable (#5517).
const LIVE_STATUS_FOR: Duration = Duration::from_secs(45);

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
            links.observer_arrived();
        }
    }

    pub fn track(self: &Arc<Self>, inner: PeerIo) -> PeerIo {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.notify(PenLinks::observer_arrived);
        Box::pin(TrackedClientIo {
            inner,
            tracker: Arc::clone(self),
        })
    }

    fn notify(&self, change: fn(&PenLinks)) {
        if let Some(links) = self
            .links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
        {
            change(&links);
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
        self.tracker.notify(PenLinks::notify_observer_change);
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
    /// See [CardsAsk::text_only].
    text_only: Arc<std::sync::atomic::AtomicBool>,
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
/// Callback invoked when a bound Pen peer link connects (receives the peer's `device_id`).
pub type PeerConnectedCallback = Arc<dyn Fn(String) + Send + Sync>;

/// Every member's link for one Pen service run (dropped with the run: links and tasks stop).
pub struct PenLinks {
    transport: Arc<dyn PeerTransport>,
    pen_node: Option<(PenChannel, PathBuf)>,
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
    /// Ticks when a UI connection puts a machine in focus: a status monitor slowed by quiet
    /// statuses wakes and comes back to [STATUS_REFRESH_INTERVAL] at once.
    focus_tx: watch::Sender<u64>,
    members: Mutex<HashMap<String, Member>>,
    /// Per-Pen-node relay and direct transport telemetry state.
    relay_counters: Mutex<BTreeMap<String, PeerRelayState>>,
    /// Leaf-locked multi-relay health scorer (EWMA latency, circuit breaker, failover telemetry).
    relay_health: Mutex<RelaySelector>,
    /// Last snapshot relay list observed via `sync_relays` or `pen_snapshot::node_info`.
    last_snapshot_relays: Mutex<Vec<SnapshotRelay>>,
    /// Monotonic origin used to compute deterministic millisecond timestamps for `relay_health`.
    relay_health_epoch: std::time::Instant,
    /// Per-Pen-node structured diagnostics explaining direct-path outcomes and relay fallbacks.
    direct_diagnostics: Mutex<BTreeMap<String, DirectFailureDiagnostics>>,
    /// Negative cache for peers that answered `no_direct_path` (`DirectMode::Off`); cleared on
    /// direct-mode changes or snapshot updates so upgrades do not hammer Pen needlessly.
    no_direct_path_until: Mutex<HashMap<String, tokio::time::Instant>>,
    /// Bounded concurrency gate across concurrent direct-upgrade probes (prevents `busy` storms).
    direct_upgrade_semaphore: Arc<tokio::sync::Semaphore>,
    /// Wakeup signal that resets direct-upgrade backoff on `DirectMode` or relay-recovery events.
    direct_upgrade_wake: Arc<tokio::sync::Notify>,
    /// Direct-path hints by Pen node, for the remote thread views that watch them (direct_hint.rs).
    direct_hints: Mutex<HashMap<String, watch::Sender<direct_hint::DirectPathHint>>>,
    /// Last successful local Pen traffic report, keyed by Pen node, never by a peer RPC.
    relay_day_bytes: Mutex<Option<BTreeMap<String, u64>>>,
    relay_sample_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Per-device drain states observed from peer status or updated locally.
    drain_states: Mutex<BTreeMap<String, DrainState>>,
    mux_pool: Mutex<MuxPoolState>,
    mux_dials: AtomicU64,
    mux_reuses: AtomicU64,
    lru_evictions: AtomicU64,
    /// Peer usage ledgers read over /mesh/usage in the last [usage::PEER_USAGE_CACHE_TTL], keyed by
    /// device id, so repeated Usage page reads do not dial every peer again (usage.rs).
    usage_cache: Mutex<HashMap<String, usage::CachedPeerUsage>>,
    /// Outbound memory sync waits per peer after failed rounds (memory_backoff.rs).
    memory_backoff: Mutex<memory_backoff::MemorySyncBackoff>,
    /// Live Pen peer capability access table for fail-closed outbound `/mesh/memory` gating.
    peer_access: Mutex<Option<Arc<crate::ws::peer::PeerAccess>>>,
    /// Verified Pen founder `node_id` (Pen Hub) loaded from `<pen_dir>/mesh.json`, if available.
    founder_node_id: Mutex<Option<String>>,
    /// Optional hook invoked whenever a bound peer link connects (e.g. to trigger memory sync).
    on_peer_connected: Mutex<Option<PeerConnectedCallback>>,
    /// Optional predicates for additional active local UI/phone clients (e.g. paired phone streams,
    /// active `subscribe_fleet*` UI feeds).
    active_client_checks: Mutex<Vec<ActiveClientCheck>>,
    /// Reference-counted active observer guards acquired via [`PenLinks::acquire_observer`].
    observer_count: Arc<AtomicUsize>,
    reaper_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    unlinked_probe_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pending_rechecks: Mutex<HashMap<String, String>>,
    active_rechecks: Mutex<HashMap<String, u64>>,
    /// How long unlinked machines that answer no probe wait for the next one. Locked after `members`.
    probe_waits: Mutex<probe_wait::ProbeWaits>,
    /// Observers that attached so far; a new one ends the probe waits.
    observer_arrivals: AtomicU64,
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
    /// Runs once between the relay-lost retire's first read and its lock (relay_uplink_tests).
    #[cfg(test)]
    retire_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Background-loop timer wakeups and relay sample attempts (Perf-R7 idle tests count them).
    #[cfg(test)]
    timer_wakes: AtomicU64,
    #[cfg(test)]
    relay_samples: AtomicU64,
    #[cfg(test)]
    probe_sweeps: AtomicU64,
    /// Status refreshes the status monitor ran (quiet cadence tests).
    #[cfg(test)]
    status_refreshes: AtomicU64,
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
    /// When `last_status` arrived from the machine (a link's status refresh or an unlinked probe).
    last_status_at: Option<std::time::Instant>,
    /// [peer_status_hash] of `last_status`, sent as `ifStatusHash` so an unchanged status comes
    /// back without its slow-changing part.
    last_status_hash: Option<String>,
    /// Quiet statuses in a row (see [STATUS_REFRESH_QUIET]).
    quiet_polls: u32,
    version_mismatch: bool,
    /// Set when dialing or streaming this member's `goat2` service fails or drops unexpectedly
    /// (not on clean LRU/interest detach), so an unlinked Pen-online peer whose GOAT host is down
    /// reports `MachineState::GoatOff` instead of `MachineState::Online` with stale counters.
    host_unreachable: bool,
    /// Unreachable status outcomes in a row since the last applied status or connect ([UNREACHABLE_AFTER_FAILURES]).
    rpc_failures: u32,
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
        let pen_meta = (node.channel, node.dir.clone());
        Self::with_transport_channel_and_config(
            (
                Arc::new(PenServiceTransport::new(node, binary)),
                Some(pen_meta),
            ),
            self_id,
            links,
            bindings,
            alerts,
            None,
            PenLinksConfig::default(),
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
        let pen_meta = (node.channel, node.dir.clone());
        let links = Self::with_transport_channel_and_config(
            (
                Arc::new(PenServiceTransport::new(node.clone(), binary)),
                Some(pen_meta),
            ),
            self_id,
            links,
            bindings,
            alerts,
            on_change,
            PenLinksConfig::default(),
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
        Self::with_transport_channel_and_config(
            (transport, None),
            self_id,
            links,
            bindings,
            alerts,
            on_change,
            config,
        )
    }

    fn with_transport_channel_and_config(
        (transport, pen_node): (Arc<dyn PeerTransport>, Option<(PenChannel, PathBuf)>),
        self_id: String,
        links: Arc<RemoteLinks>,
        bindings: Arc<Bindings>,
        alerts: Arc<IdentityAlerts>,
        on_change: Option<ChangeHook>,
        config: PenLinksConfig,
    ) -> Arc<Self> {
        let this = Arc::new(PenLinks {
            transport,
            pen_node,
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
            focus_tx: watch::channel(0u64).0,
            members: Mutex::new(HashMap::new()),
            relay_counters: Mutex::new(BTreeMap::new()),
            relay_health: Mutex::new(RelaySelector::default()),
            last_snapshot_relays: Mutex::new(Vec::new()),
            relay_health_epoch: std::time::Instant::now(),
            direct_diagnostics: Mutex::new(BTreeMap::new()),
            no_direct_path_until: Mutex::new(HashMap::new()),
            direct_upgrade_semaphore: Arc::new(tokio::sync::Semaphore::new(
                DEFAULT_MAX_PARALLEL_DIRECT,
            )),
            direct_upgrade_wake: Arc::new(tokio::sync::Notify::new()),
            direct_hints: Mutex::new(HashMap::new()),
            relay_day_bytes: Mutex::new(None),
            relay_sample_task: Mutex::new(None),
            drain_states: Mutex::new(BTreeMap::new()),
            mux_pool: Mutex::new(MuxPoolState::default()),
            mux_dials: AtomicU64::new(0),
            mux_reuses: AtomicU64::new(0),
            lru_evictions: AtomicU64::new(0),
            usage_cache: Mutex::new(HashMap::new()),
            memory_backoff: Mutex::default(),
            peer_access: Mutex::new(None),
            founder_node_id: Mutex::new(None),
            on_peer_connected: Mutex::new(None),
            active_client_checks: Mutex::new(Vec::new()),
            observer_count: Arc::new(AtomicUsize::new(0)),
            reaper_task: Mutex::new(None),
            unlinked_probe_task: Mutex::new(None),
            pending_rechecks: Mutex::new(HashMap::new()),
            active_rechecks: Mutex::new(HashMap::new()),
            probe_waits: Mutex::default(),
            observer_arrivals: AtomicU64::new(0),
            probe_wake: Arc::new(tokio::sync::Notify::new()),
            work_wake: Arc::new(tokio::sync::Notify::new()),
            observer_tx: watch::channel(0u64).0,
            last_working: Mutex::new(HashSet::new()),
            reconcile_lock: Mutex::new(()),
            stopped: AtomicBool::new(false),
            live_heads: live_heads::LiveHeadsHub::default(),
            #[cfg(test)]
            retire_hook: Mutex::new(None),
            #[cfg(test)]
            timer_wakes: AtomicU64::new(0),
            #[cfg(test)]
            status_refreshes: AtomicU64::new(0),
            #[cfg(test)]
            relay_samples: AtomicU64::new(0),
            #[cfg(test)]
            probe_sweeps: AtomicU64::new(0),
        });
        if let Some((ch, ref dir)) = this.pen_node {
            crate::pen_snapshot::register_relay_wake(
                ch,
                &this.self_id,
                Some(dir.clone()),
                Arc::downgrade(&this.direct_upgrade_wake),
            );
        }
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
                this.observer_tx.subscribe(),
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
                self.observer_tx.subscribe(),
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
            self.observer_arrived();
        }
    }

    /// Acquire a RAII observer guard (e.g. while a UI `subscribe_fleet*` feed is open) so
    /// Client-Gated Star wakes immediately and returns to idle when the last observer drops.
    pub fn acquire_observer(self: &Arc<Self>) -> PenObserverGuard {
        self.observer_count.fetch_add(1, Ordering::Relaxed);
        self.observer_arrived();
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

    /// [Self::notify_observer_change] for a client that attached: it sees every machine probed afresh.
    fn observer_arrived(&self) {
        self.observer_arrivals.fetch_add(1, Ordering::Relaxed);
        self.notify_observer_change();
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
