//! The daemon core every lane shares as `Arc<Core>`: the node's keys, its home and config, the mesh (one writer,
//! [`Core::commit_mesh`]), the hub (published view, watchers, admission gate), the relay and direct boards, the bus,
//! the ports and the dial pool.
//!
//! Lock rules. Only `std::sync` locks, and none is held across an `.await`: readers take an `Arc<View>` or a
//! clone and release at once, so a network wait never holds a view lock. When locks nest the order is: link
//! lifecycle, mesh writer, hub, hub published-view leaf `RwLock`, relay board, direct board, config. The link lifecycle lock serializes uplink starts
//! and stops with the board ([`super::ports::LinkDriver`] runs under it); the mesh writer serializes commits with the
//! fail-closed transition. Ports and features are read by cloning out of their `RwLock`; apart from the link driver a
//! port is called with no core lock held. Never enter the fail-closed state or stop uplinks from inside a commit
//! closure or a driver call (the locks are not reentrant).
//!
//! Owner: lane P2-A (runtime + control). Ports the `Daemon` struct of `pen/internal/daemon/daemon.go:224-436` for
//! the fields P2-A serves, `markSeen` (`:1224-1242`) and `Stop` (`:726-732`).

use std::sync::{Arc, Mutex, RwLock};
use std::time::UNIX_EPOCH;

use goat2_pen_proto::control::reply::Unforgotten;
use goat2_pen_proto::control::snapshot::{Snapshot, SnapshotMember};
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::sync::{Notify, Semaphore};

use super::bus::{Bus, Event, StopReason, StopSignal};
use super::closes::WireCloses;
use super::direct::{DirectBoard, DirectRequest};
use super::hub::{AdmitError, Hub, HubState, Line, Live, LiveKey, Seen};
use super::options::{Clock, ControlLimits, LogSink, Options};
use super::ports::Ports;
use super::relays::RelayBoard;
use crate::standby::StandbyPolicy;

/// This node's public keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeKeys {
    pub node_id: String,
    /// signPub, base64url (the key of this node in the view's maps).
    pub sign_pub: String,
    /// noisePub, base64url.
    pub noise_pub: String,
    pub fingerprint: String,
}

/// What `ls` shows from lanes P2-A does not run: pending requests, unforgotten machines (P2-G) and the host keys
/// error (P2-I).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LsExtras {
    pub pending: i64,
    pub unforgotten: Vec<Unforgotten>,
    pub host_keys_error: String,
}

/// The settings the core keeps from [`Options`].
#[derive(Clone)]
pub struct Settings {
    pub log: LogSink,
    pub now: Clock,
    pub zero_relay_anonymous: bool,
    pub strict_relay_entitlement: bool,
    /// [`Options::honour_accounts`]: D7a is lifted for account state.
    pub honour_accounts: bool,
    pub pq_mode: PqMode,
    pub limits: ControlLimits,
    pub version: String,
}

/// The core.
pub struct Core {
    home: Home,
    keys: NodeKeys,
    settings: Settings,
    pid: i64,
    config: Mutex<Config>,
    standby: StandbyPolicy,
    /// The single mesh writer's state (Go's `mesh.Store`); see [`Core::commit_mesh`].
    pub(crate) mesh: Mutex<MeshFile>,
    pub(crate) save_error: Mutex<String>,
    pub(crate) hub: Hub,
    relays: RelayBoard,
    /// Serializes uplink starts and stops with the board (see the module docs).
    links_mu: Mutex<()>,
    direct: DirectBoard,
    direct_request: DirectRequest,
    bus: Bus,
    pub(crate) ports: RwLock<Ports>,
    features: RwLock<Vec<String>>,
    extras: Mutex<LsExtras>,
    pub(crate) reach_poke: Notify,
    dial_slots: Arc<Semaphore>,
    wire_closes: Arc<WireCloses>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("node_id", &self.keys.node_id)
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Go's `Features`, then `DirectServeFeature` (`statusFeatures`, `pen/internal/daemon/boundinvite.go:20-28`).
const GO_FEATURES: [&str; 12] = [
    "invite.subject/1",
    "invite.cancel/1",
    "invite.mint/1",
    "invite.status/1",
    "direct.set/1",
    "direct.mode/1",
    "service.dial/1",
    "join.code.relay/1",
    "join.code.magicdns/1",
    "service.dial.direct/1",
    "service.dial.primary/1",
    "direct.serve/1",
];

impl Core {
    pub(crate) fn new(opts: &Options, keys: NodeKeys, config: Config, mesh: MeshFile) -> Self {
        let view = Arc::new(mesh.set.compute_view());
        let records = mesh.set.len();
        Core {
            home: opts.home.clone(),
            keys,
            settings: Settings {
                log: Arc::clone(&opts.log),
                now: Arc::clone(&opts.now),
                zero_relay_anonymous: opts.zero_relay_anonymous,
                strict_relay_entitlement: opts.strict_relay_entitlement,
                honour_accounts: opts.honour_accounts,
                pq_mode: opts.pq_mode,
                limits: opts.limits.clone(),
                version: opts.version.clone(),
            },
            pid: i64::from(std::process::id()),
            config: Mutex::new(config),
            standby: StandbyPolicy::open(&opts.home, Arc::clone(&opts.now), &*opts.log),
            mesh: Mutex::new(mesh),
            save_error: Mutex::new(String::new()),
            hub: Hub::new(view, records),
            relays: RelayBoard::default(),
            links_mu: Mutex::new(()),
            direct: DirectBoard::default(),
            direct_request: opts.direct.clone(),
            bus: Bus::default(),
            ports: RwLock::new(Ports::default()),
            features: RwLock::new(Vec::new()),
            extras: Mutex::new(LsExtras::default()),
            reach_poke: Notify::new(),
            dial_slots: Arc::new(Semaphore::new(opts.limits.dial_cap)),
            wire_closes: Arc::new(WireCloses::default()),
        }
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    pub fn channel(&self) -> ChannelTag {
        self.home.channel()
    }

    pub fn keys(&self) -> &NodeKeys {
        &self.keys
    }

    /// The close frames the admission gate started and that are not written yet (see [`super::closes`]).
    pub fn wire_closes(&self) -> &Arc<WireCloses> {
        &self.wire_closes
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// This process's id (`os.Getpid`).
    pub fn pid(&self) -> i64 {
        self.pid
    }

    /// Logs one message.
    pub fn log(&self, msg: &str) {
        (self.settings.log)(msg);
    }

    /// The clock, Unix ms.
    pub fn now_ms(&self) -> i64 {
        match (self.settings.now)().duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
        }
    }

    /// config.json as the daemon holds it.
    pub fn config(&self) -> Config {
        lock(&self.config).clone()
    }

    /// Changes the held config (P2-C's relay ops); the caller saves it and restarts the uplinks.
    pub fn update_config<R>(&self, f: impl FnOnce(&mut Config) -> R) -> R {
        f(&mut lock(&self.config))
    }

    /// The relay roles and the standby backoff this node dials with.
    pub fn standby(&self) -> &StandbyPolicy {
        &self.standby
    }

    /// Whether `url` is a standby relay this node holds back for its configured primaries.
    pub fn stands_by(&self, url: &str) -> bool {
        self.standby
            .roles()
            .stands_by(&self.config().relay_list(), url)
    }

    /// The node's primary relay: the first configured one that does not stand by ("" without relays).
    pub fn primary_relay(&self) -> String {
        let list = self.config().relay_list();
        let roles = self.standby.roles();
        list.iter()
            .find(|u| !roles.stands_by(&list, u))
            .cloned()
            .unwrap_or_default()
    }

    /// The published view (`d.view()`): an `Arc` read from the hub's read-optimized snapshot lock,
    /// so readers never contend on the hub mutex and no lock outlives this call.
    pub fn view(&self) -> Arc<View> {
        self.hub.view()
    }

    /// Records in the mesh (`d.mesh().Len()`), as of the last publication.
    pub fn records(&self) -> usize {
        self.hub.records()
    }

    /// The last failed mesh save ("" once one succeeds).
    pub fn save_error(&self) -> String {
        lock(&self.save_error).clone()
    }

    pub fn relays(&self) -> &RelayBoard {
        &self.relays
    }

    pub fn direct(&self) -> &DirectBoard {
        &self.direct
    }

    /// What `GOAT2_PEN_DIRECT` asked for (P2-F's driver starts from it).
    pub fn direct_request(&self) -> &DirectRequest {
        &self.direct_request
    }

    pub(crate) fn links_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        lock(&self.links_mu)
    }

    pub fn bus(&self) -> &Bus {
        &self.bus
    }

    /// A stop signal (see [`Bus::stop_signal`]).
    pub fn stop_signal(&self) -> StopSignal {
        self.bus.stop_signal()
    }

    /// Tells the daemon to stop (`Stop`); the first reason wins. Admission and watchers close (under the hub lock)
    /// before anyone is woken, so nothing registers between the signal and the shutdown's sweep.
    pub fn stop(&self, reason: StopReason) {
        self.hub.lock().stopping = true;
        self.bus.request_stop(reason);
    }

    /// The ports lanes installed.
    pub fn ports(&self) -> Ports {
        self.ports.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The account lane's gate, only on a node that honours account state ([`Options::honour_accounts`]) and only
    /// once the gate is installed: both are needed before the runtime lifts D7a (the commit check, the sign-out
    /// fail-closed) or follows the gate's uplink decisions. A gate on a node without the flag (an embedder that keeps
    /// D7a) and the flag without a gate (before the account lane is installed) both keep P2-A's rules.
    pub fn account_gate(&self) -> Option<std::sync::Arc<dyn super::ports::AccountGate>> {
        if !self.settings.honour_accounts {
            return None;
        }
        self.ports().accounts
    }

    /// Whether D7a is lifted on this node now ([`Core::account_gate`] is present).
    pub fn honours_accounts(&self) -> bool {
        self.account_gate().is_some()
    }

    /// The features `status` advertises: only what lanes installed (D9), in the order of Go's list
    /// (`statusFeatures`, `boundinvite.go:20-28`) whatever order the lanes installed them in; a feature Go does not
    /// list keeps its place after Go's.
    pub fn features(&self) -> Vec<String> {
        let mut fs = self
            .features
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        fs.sort_by_key(|f| {
            GO_FEATURES
                .iter()
                .position(|g| g == f)
                .unwrap_or(GO_FEATURES.len())
        });
        fs
    }

    pub(crate) fn add_feature(&self, f: &str) {
        let mut fs = self.features.write().unwrap_or_else(|e| e.into_inner());
        if !fs.iter().any(|x| x == f) {
            fs.push(f.to_owned());
        }
    }

    /// The pool `service.dial*` streams take a slot from (P2-E, [`crate::control::ControlConn::take_dial_slot`]).
    pub fn dial_slots(&self) -> &Arc<Semaphore> {
        &self.dial_slots
    }

    /// What `ls` shows from other lanes.
    pub fn ls_extras(&self) -> LsExtras {
        lock(&self.extras).clone()
    }

    /// Changes what `ls` shows from other lanes.
    pub fn update_ls_extras(&self, f: impl FnOnce(&mut LsExtras)) {
        f(&mut lock(&self.extras));
    }

    /// The D7a fail-closed reason, if the node failed closed.
    pub fn fail_closed(&self) -> Option<String> {
        if !self.hub.is_fail_closed() {
            return None;
        }
        self.hub.lock().fail_closed.clone()
    }

    /// Registers a live handle with the admission gate (see [`super::hub`]).
    pub fn admit(&self, live: Live) -> Result<LiveKey, AdmitError> {
        self.hub.lock().admit(live)
    }

    /// Removes a handle that ended by itself.
    pub fn release(&self, key: LiveKey) {
        let _ = self.hub.lock().release(key);
    }

    /// `markSeen` (P2-D): a member's session went online or offline (`noise_pub` base64url); `via` is its relay
    /// ("" keeps the last one). A change of `online` is published in the snapshot.
    pub fn mark_seen(&self, noise_pub: &str, online: bool, via: &str) {
        let Some(sign_pub) = self
            .view()
            .member_by_noise(noise_pub)
            .map(|m| m.sign_pub.clone())
        else {
            return;
        };
        let now = self.now_ms();
        let mut st = self.hub.lock();
        let mut s = st.seen.get(&sign_pub).cloned().unwrap_or_default();
        let changed = s.online != online;
        s.online = online;
        if online {
            s.at_ms = now;
            s.sightings = s.sightings.wrapping_add(1);
        }
        if !via.is_empty() {
            s.relay = via.to_owned();
        }
        st.seen.insert(sign_pub, s);
        if changed {
            st.publish_snapshot(|s| self.snapshot_line(s));
        }
    }

    /// Marks the member with `noise_pub` offline only if it is still marked online with the exact
    /// `seen_before` sighting count (Go's `markDialOffline`), so a newer inbound session or push
    /// sighting is never overwritten.
    pub fn mark_seen_offline_if_unchanged(&self, noise_pub: &str, seen_before: u64) -> bool {
        let Some(sign_pub) = self
            .view()
            .member_by_noise(noise_pub)
            .map(|m| m.sign_pub.clone())
        else {
            return false;
        };
        let mut st = self.hub.lock();
        let Some(s) = st.seen.get_mut(&sign_pub) else {
            return false;
        };
        if !s.online || s.sightings != seen_before {
            return false;
        }
        s.online = false;
        st.publish_snapshot(|s| self.snapshot_line(s));
        true
    }

    /// What a peer's last session left.
    pub fn seen(&self, sign_pub: &str) -> Option<Seen> {
        self.hub.lock().seen.get(sign_pub).cloned()
    }

    /// Sets this run's LAN advice (P2-F) and publishes it.
    pub fn set_lan_advice(&self, advice: &str) {
        let mut st = self.hub.lock();
        if st.lan_advice != advice {
            st.lan_advice = advice.to_owned();
            st.publish_snapshot(|s| self.snapshot_line(s));
        }
    }

    /// This run's LAN advice ("" while undecided).
    pub fn lan_advice(&self) -> String {
        self.hub.lock().lan_advice.clone()
    }

    /// Publishes a snapshot after a change only the snapshot shows (the direct board, P2-F).
    pub fn publish_snapshot(&self) {
        self.hub.lock().publish_snapshot(|s| self.snapshot_line(s));
    }

    /// Sets one uplink's state (P2-C, with its plan's generation) and publishes it.
    pub fn set_uplink(&self, url: &str, generation: u64, state: &str) {
        if self.relays.set_uplink(url, generation, state) {
            self.publish_relays();
        }
    }

    /// Records one uplink's round trip (P2-C); `status` shows it, the snapshot does not.
    pub fn set_rtt(&self, url: &str, generation: u64, rtt_ms: i64, at_ms: i64) {
        self.relays.set_rtt(url, generation, rtt_ms, at_ms);
    }

    /// `publishRelaysLocked`: when the snapshot's relay list changed, publish it and announce `LinkChanged`. The list
    /// is read under the hub's lock, so a slower caller can never publish an older list over a newer one.
    pub fn publish_relays(&self) {
        {
            let mut st = self.hub.lock();
            let configured = self.config().relay_list();
            let states = self.relays.snapshot(&configured);
            if st.snap_relays == states {
                return;
            }
            st.snap_relays = states;
            st.publish_snapshot(|s| self.snapshot_line(s));
        }
        self.bus.emit(Event::LinkChanged);
    }

    /// Asks the reach loop to recheck the zero-relay gate (`pokeReach`); never blocks.
    pub fn poke_reach(&self) {
        self.reach_poke.notify_one();
    }

    /// `snapshotLineLocked`: the current snapshot with `"impl":"rust"` first.
    pub(crate) fn snapshot_line(&self, st: &HubState) -> Line {
        let v = &st.last_view;
        let d = self.direct.get();
        let members = v
            .sorted_members()
            .into_iter()
            .map(|m| SnapshotMember {
                online: m.node_id == self.keys.node_id
                    || st.seen.get(&m.sign_pub).is_some_and(|s| s.online),
                node_id: m.node_id,
                sign_pub: m.sign_pub,
                noise_pub: m.noise_pub,
                name: m.name,
                user: m.user,
                host_keys: m.host_keys.unwrap_or_default(),
            })
            .collect();
        let s = Snapshot {
            generation: st.snap_gen,
            mesh: v.mesh_id.clone(),
            self_id: self.keys.node_id.clone(),
            members,
            revoked: crate::control::status::refs(&v.sorted_revoked()),
            relays: st.snap_relays.clone(),
            direct: d.state,
            direct_error: d.error,
            direct_error_code: d.error_code,
            direct_mode: d.mode,
            lan_advice: st.lan_advice.clone(),
        };
        Arc::from(s.line(true))
    }

    /// The current snapshot line (the first frame of `watch.snapshot`).
    pub fn current_snapshot_line(&self) -> Line {
        let st = self.hub.lock();
        self.snapshot_line(&st)
    }
}
