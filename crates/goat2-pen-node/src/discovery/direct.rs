//! The direct listeners' state (Go's `directState`) and the driver P2-A calls at start, at shutdown and when the
//! node fails closed.
//!
//! Two locks, as in Go: `mu` (a `std::sync::Mutex`, never held across an `.await`) guards the state that
//! `status` and snapshots read; `op` (an async mutex) serializes startup, `direct.set`, the watchers' changes and the
//! run's end, and may be held across a listener's close or a Tailscale CLI call. Neither is a core lock: no view lock
//! is ever held while the network is waited on. Lock order: the core's link lifecycle lock (the driver runs under
//! it), then `mu`, then the core's direct board; the hub is never taken while `mu` is held.
//!
//! The run and every listener register with the admission gate ([`Core::admit`]). The gate removes them under the
//! hub's lock in the step that publishes the D7a fail-closed state or a view that revokes this node (its own `leave`
//! included), and calls their close right after that lock is released and before the bus announces the change; at
//! shutdown P2-A stops the driver ([`DirectDriver::stop`]) before its sweep. The stop cancels the run, so every
//! listener, watcher, probe and the mDNS task ends, and nothing opens, binds, announces or signs after it
//! (`stopping`, checked under `mu`, the `ended` flag and the gate all refuse).
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/direct.go` (`directState`, `directStatus`,
//! `startDirect`, `endDirect`, `DirectAddr`, `DirectMode`, `backendListeners`) and `serve.go` (`reachable`,
//! `frontends`).
//!
//! [`Core::admit`]: crate::runtime::Core::admit

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::uplink::AcceptQueue;
use goat2_pen_proto::identity::PenIdentity;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::addrs::AddrsMemo;
use super::lan::Probes;
use super::mdns::Mdns;
use super::options::DiscoveryOptions;
use super::rules::{IfaceAddr, unmap};
use super::serve::Adding;
use super::serve::ServeRoute;
use crate::runtime::Core;
use crate::runtime::direct::{DirectRequest, DirectStatus, MODE_LAN, MODE_OFF, MODE_TAILNET};
use crate::runtime::hub::{Live, LiveKey};
use crate::runtime::ports::DirectDriver;

/// This node's keys as the listeners, the probe and the addrs record need them.
#[derive(Default)]
pub(crate) struct Keys {
    pub node_id: String,
    pub noise_pub: String,
    pub sign_pub: String,
    /// The signing identity (none before the lane is installed: nothing is signed then).
    pub id: Option<Arc<PenIdentity>>,
}

/// One backend listener (Go's `boundListener`): the socket direct sessions arrive on.
pub(crate) struct Bound {
    pub addr: SocketAddr,
    /// Ends its server and every upgraded socket.
    pub life: Cancel,
    pub(crate) done: watch::Receiver<bool>,
}

impl Bound {
    /// Returns once its server and every socket it upgraded are gone.
    pub async fn wait_done(&self) {
        let mut d = self.done.clone();
        let _ = d.wait_for(|v| *v).await;
    }
}

/// A snapshot of what serves direct sessions ([`Direct::serving_now`]).
pub(crate) struct Serving {
    listeners: Vec<Arc<Bound>>,
    serve: Option<ServeRoute>,
    front: Vec<IpAddr>,
}

/// lan mode's diagnosis while its wildcard listener runs (`lanIssue`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LanIssue {
    pub msg: String,
    pub code: String,
}

/// The advertisement budget (`advertBudget`): 4 tokens, one back every 2 hours.
#[derive(Debug, Clone, Default)]
pub(crate) struct AdvertBudget {
    started: bool,
    tokens: u32,
    at: Option<SystemTime>,
}

pub(crate) const ADVERT_BURST: u32 = 4;
pub(crate) const ADVERT_REFILL: Duration = Duration::from_secs(2 * 3600);

impl AdvertBudget {
    /// `take`: spends a token at `now` when one is left, refilling first.
    pub fn take(&mut self, now: SystemTime) -> bool {
        if !self.started {
            (self.started, self.tokens, self.at) = (true, ADVERT_BURST, Some(now));
        }
        let at = self.at.unwrap_or(now);
        let since = now.duration_since(at).unwrap_or_default();
        let n = u32::try_from(since.as_secs() / ADVERT_REFILL.as_secs()).unwrap_or(u32::MAX);
        if n > 0 {
            self.tokens = ADVERT_BURST.min(self.tokens.saturating_add(n));
            self.at = Some(at + ADVERT_REFILL * n);
        }
        if self.tokens == ADVERT_BURST {
            self.at = Some(now);
        }
        if self.tokens == 0 {
            return false;
        }
        self.tokens -= 1;
        true
    }
}

/// The state under `mu`.
#[derive(Default)]
pub(crate) struct State {
    /// The listeners that run now, in the order they opened.
    pub listeners: Vec<Arc<Bound>>,
    /// The mode in force ("" before the start: off).
    pub mode: &'static str,
    /// The last open's error while no listener runs, and its code.
    pub failed: String,
    pub failed_code: String,
    pub lan: LanIssue,
    pub lan_stop: Option<Cancel>,
    pub lan_gen: u64,
    /// The run (Go's `runCtx`): set at the start, taken at the stop; every listener and watcher is its child.
    pub run: Option<Cancel>,
    /// The run's registration with the admission gate: the fail-closed state, a revoke of this node (its own leave)
    /// and the shutdown stop the whole discovery run through it.
    pub run_key: Option<LiveKey>,
    /// Set by the first `direct.set`: from then on mDNS follows the listener.
    pub controlled: bool,
    pub stopping: bool,
    pub tailnet_stop: Option<Cancel>,
    pub budget: AdvertBudget,
    /// The settled Tailscale addresses the addrs record follows.
    pub tailnet: Vec<IpAddr>,
    /// The tailscale serve route in front of the loopback backend (Windows tailnet), the Tailscale addresses it
    /// covers, and when its config was last read.
    pub serve: Option<ServeRoute>,
    /// A route addition under way (`take_serve_route`), which a stop finishes.
    pub adding: Option<Adding>,
    pub front: Vec<IpAddr>,
    pub serve_checked: Option<SystemTime>,
}

impl State {
    pub fn fail(&mut self, msg: &str, code: &str) {
        msg.clone_into(&mut self.failed);
        code.clone_into(&mut self.failed_code);
    }

    fn mode(&self) -> &'static str {
        if self.mode.is_empty() {
            MODE_OFF
        } else {
            self.mode
        }
    }

    /// `directStatus`.
    pub fn status(&self) -> DirectStatus {
        let mode = self.mode().to_owned();
        let failed = |s: &State| DirectStatus {
            state: "failed".into(),
            error: s.failed.clone(),
            error_code: s.failed_code.clone(),
            mode: mode.clone(),
        };
        match (&self.serve, self.listeners.first()) {
            (Some(route), _) if !self.front.is_empty() => DirectStatus {
                state: SocketAddr::new(self.front[0], route.port).to_string(),
                error: String::new(),
                error_code: String::new(),
                mode,
            },
            (Some(_), _) => failed(self),
            (None, Some(l)) if self.mode() == MODE_LAN => DirectStatus {
                state: l.addr.to_string(),
                error: self.lan.msg.clone(),
                error_code: self.lan.code.clone(),
                mode,
            },
            (None, Some(l)) => DirectStatus {
                state: l.addr.to_string(),
                error: String::new(),
                error_code: String::new(),
                mode,
            },
            (None, None) if !self.failed.is_empty() => failed(self),
            (None, None) => DirectStatus {
                mode,
                ..DirectStatus::default()
            },
        }
    }

    /// `backendListeners`: what the listeners serve on (port 0 left out), unmapped.
    pub fn backend(&self) -> Vec<SocketAddr> {
        self.listeners
            .iter()
            .filter(|l| l.addr.port() != 0)
            .map(|l| SocketAddr::new(unmap(l.addr.ip()), l.addr.port()))
            .collect()
    }

    /// `reachable`: the serve route's frontends while one fronts the backend, else the backend listeners.
    pub fn reachable(&self) -> Vec<SocketAddr> {
        match &self.serve {
            Some(r) => self
                .front
                .iter()
                .map(|ip| SocketAddr::new(*ip, r.port))
                .collect(),
            None => self.backend(),
        }
    }
}

/// The lane's shared state.
pub struct Direct {
    pub(crate) opts: DiscoveryOptions,
    pub(crate) keys: OnceLock<Keys>,
    unset: Keys,
    pub(crate) mu: Mutex<State>,
    pub(crate) op: Arc<tokio::sync::Mutex<()>>,
    pub(crate) probes: Mutex<Probes>,
    pub(crate) mdns: Mutex<Option<Arc<Mdns>>>,
    pub(crate) addrs: Mutex<AddrsMemo>,
    pub(crate) addrs_queued: AtomicBool,
    pub(crate) addrs_dirty: AtomicBool,
    pub(crate) accept: Arc<AcceptQueue>,
    /// Background work the lane task waits for when the daemon stops (a serve route's removal).
    pub(crate) pending: Mutex<Vec<JoinHandle<()>>>,
    /// Set by the stop before anything else: no signing, opening or spawning after it.
    pub(crate) ended: AtomicBool,
    /// True once the stop handed every piece of its cleanup to `pending` (the drain's fence).
    stopped: watch::Sender<bool>,
}

impl std::fmt::Debug for Direct {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Direct").finish_non_exhaustive()
    }
}

impl Direct {
    pub(crate) fn new(opts: DiscoveryOptions, accept: Arc<AcceptQueue>) -> Self {
        Direct {
            opts,
            keys: OnceLock::new(),
            unset: Keys::default(),
            mu: Mutex::new(State::default()),
            op: Arc::new(tokio::sync::Mutex::new(())),
            probes: Mutex::new(Probes::default()),
            mdns: Mutex::new(None),
            addrs: Mutex::new(AddrsMemo::default()),
            addrs_queued: AtomicBool::new(false),
            addrs_dirty: AtomicBool::new(false),
            accept,
            pending: Mutex::new(Vec::new()),
            ended: AtomicBool::new(false),
            stopped: watch::channel(false).0,
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.mu.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn keys(&self) -> &Keys {
        // The driver, the op and the task exist only once the lane is installed, which sets the keys first.
        self.keys.get().unwrap_or(&self.unset)
    }

    /// This machine's interface addresses (or the test seam's).
    pub(crate) fn interfaces(&self) -> Vec<IfaceAddr> {
        match &self.opts.interfaces {
            Some(f) => f(),
            None => super::ifaces::system(),
        }
    }

    pub(crate) fn default_route(&self) -> Option<IpAddr> {
        match &self.opts.default_route {
            Some(f) => f(),
            None => super::ifaces::default_route_addr(),
        }
    }

    /// The mode in force.
    pub fn mode(&self) -> &'static str {
        self.lock().mode()
    }

    /// `DirectAddr`: the first listener's address, if one runs.
    pub fn direct_addr(&self) -> Option<SocketAddr> {
        self.lock().listeners.first().map(|l| l.addr)
    }

    pub(crate) fn backend(&self) -> Vec<SocketAddr> {
        self.lock().backend()
    }

    pub(crate) fn reachable(&self) -> Vec<SocketAddr> {
        self.lock().reachable()
    }

    /// What a direct session reaches now and which listeners and route serve it, read in one step. The listeners are
    /// held (not their addresses), so one closed and opened again on the same port compares as different.
    pub(crate) fn serving_now(&self) -> (Vec<SocketAddr>, Serving) {
        let st = self.lock();
        let serving = Serving {
            listeners: st.listeners.clone(),
            serve: st.serve.clone(),
            front: st.front.clone(),
        };
        (st.reachable(), serving)
    }

    /// Whether the listeners and route that serve now are still those of `then`.
    pub(crate) fn still_serving(&self, then: &Serving) -> bool {
        let st = self.lock();
        st.listeners.len() == then.listeners.len()
            && st
                .listeners
                .iter()
                .zip(&then.listeners)
                .all(|(a, b)| Arc::ptr_eq(a, b))
            && st.serve == then.serve
            && st.front == then.front
    }

    pub(crate) fn settled_tailnet(&self) -> Vec<IpAddr> {
        self.lock().tailnet.clone()
    }

    pub(crate) fn settle_tailnet(&self, ips: &[IpAddr]) {
        self.lock().tailnet = ips.to_vec();
    }

    /// The run and whether it ends, read together.
    pub(crate) fn run_state(&self) -> (Option<Cancel>, bool, &'static str) {
        let st = self.lock();
        (st.run.clone(), st.stopping, st.mode())
    }

    /// Writes the state to the core's direct board (under `mu`, so two reports never land out of order) and tells
    /// snapshot watchers.
    pub(crate) fn report(&self, core: &Core) {
        {
            let st = self.lock();
            core.direct().set(st.status());
        }
        core.publish_snapshot();
    }

    /// The listeners' state as `status` shows it.
    pub fn status(&self) -> DirectStatus {
        self.lock().status()
    }

    pub(crate) fn keep_pending(&self, h: JoinHandle<()>) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.retain(|h| !h.is_finished());
        p.push(h);
    }

    /// Whether the run ended (stop, fail-closed, a revoke of this node).
    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// Spawns lane work the drain waits for; nothing is spawned once the run ended.
    pub(crate) fn spawn(&self, f: impl std::future::Future<Output = ()> + Send + 'static) {
        if !self.ended() {
            self.keep_pending(tokio::spawn(f));
        }
    }

    /// The lane task's drain once the daemon stops: waits for the driver's stop (P2-A always calls it at shutdown),
    /// then for an operation under way (its Tailscale calls end with the run), then for every listener, watcher, mDNS
    /// shutdown, signer and route removal the run left, until none is left.
    pub(crate) async fn drain(&self) {
        let mut stopped = self.stopped.subscribe();
        let _ = stopped.wait_for(|s| *s).await;
        drop(self.op.lock().await);
        loop {
            let pending: Vec<JoinHandle<()>> =
                std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
            if pending.is_empty() {
                return;
            }
            for h in pending {
                let _ = h.await;
            }
        }
    }

    /// `startDirect` (under the link lifecycle lock; must not block): publishes the run, opens the listener
    /// `GOAT2_PEN_DIRECT` names at once (so `status` shows it from the first answer) and leaves the rest (tailnet
    /// listeners, a stale serve route, the watchers and mDNS) to a task that holds `op`.
    pub(crate) fn start(self: &Arc<Self>, core: &Arc<Core>, req: &DirectRequest) {
        let run = Cancel::new();
        {
            let mut st = self.lock();
            if st.stopping {
                return;
            }
            st.mode = MODE_OFF;
        }
        // The whole run registers with the gate: a revoke of this node (its leave) stops discovery as the fail-closed
        // state and the shutdown do.
        let self_key = self.keys().sign_pub.clone();
        let (me, weak) = (Arc::clone(self), Arc::downgrade(core));
        let admitted = core.admit(Live {
            keep: Box::new(move |v| !v.revoked.contains_key(&self_key)),
            close: Box::new(move |_| {
                if let Some(core) = weak.upgrade() {
                    me.stop(&core);
                }
            }),
        });
        let key = match admitted {
            Ok(k) => k,
            Err(e) => {
                core.log(&format!("direct: not started: {e}"));
                // Ended before it began: the stop marks it so (and raises the drain's fence).
                self.stop(core);
                return;
            }
        };
        {
            let mut st = self.lock();
            st.run = Some(run.clone());
            st.run_key = Some(key);
        }
        let guard = Arc::clone(&self.op).try_lock_owned().ok();
        let mut opened = false;
        let mut deferred = false;
        if let (
            Some(_),
            DirectRequest::Listen {
                addr,
                private_peers_only,
            },
        ) = (&guard, req)
        {
            self.lock().mode = MODE_LAN;
            if super::listener::relay_only(addr, self.opts.windows) {
                core.log(&format!(
                    "direct: not listening on {addr}: {}",
                    super::listener::ERR_RELAY_ONLY
                ));
                self.lock().fail(
                    super::listener::ERR_RELAY_ONLY,
                    super::listener::ERR_WINDOWS_RELAY_ONLY,
                );
            } else if super::listener::is_literal(addr) {
                opened = self.open(core, &run, addr, *private_peers_only);
            } else {
                // A name needs a lookup, which must not run under the link lifecycle lock: the task opens it.
                deferred = true;
            }
        }
        self.report(core);
        let (me, core, req) = (Arc::clone(self), Arc::clone(core), req.clone());
        self.spawn(async move {
            let _op = match guard {
                Some(g) => g,
                None => Arc::clone(&me.op).lock_owned().await,
            };
            let opened = match (&req, deferred) {
                (
                    DirectRequest::Listen {
                        addr,
                        private_peers_only,
                    },
                    true,
                ) => me.open_named(&core, &run, addr, *private_peers_only).await,
                _ => opened,
            };
            me.startup(&core, &run, &req, opened).await;
        });
    }

    async fn startup(
        self: &Arc<Self>,
        core: &Arc<Core>,
        run: &Cancel,
        req: &DirectRequest,
        opened: bool,
    ) {
        if run.is_cancelled() {
            return;
        }
        let tailnet = matches!(req, DirectRequest::Tailnet);
        if !tailnet || !self.opts.windows {
            self.drop_stale_serve(core, run).await;
        }
        match req {
            DirectRequest::Tailnet => {
                self.lock().mode = MODE_TAILNET;
                let want = super::rules::tailnet_bind_ips(&self.interfaces());
                self.reconcile_tailnet(core, run, &want).await;
                self.start_tailnet_watch(core, run);
            }
            DirectRequest::Listen { .. } if opened => {
                self.start_lan_watch(core, run);
                self.start_lan_tailnet(core, run);
                // `startupMDNS`: only with a listener, never in tailnet mode, never on Windows.
                self.start_mdns_once(core, run).await;
            }
            _ => {}
        }
        self.report(core);
    }

    /// `endDirect` plus `stopMDNS` for shutdown and the fail-closed state (must not block): marks the run as ended,
    /// cancels it (every listener, watcher and probe with it), stops mDNS and leaves the serve route's removal to a
    /// task the lane's drain waits for.
    pub(crate) fn stop(self: &Arc<Self>, core: &Arc<Core>) {
        // One owner of the cleanup: a revoke's close and the shutdown can both call this; the first does it all and
        // raises the fence last, the second returns at once.
        if self.ended.swap(true, Ordering::SeqCst) {
            return;
        }
        let (run, lan_stop, tailnet_stop, route, listeners, key, adding) = {
            let mut st = self.lock();
            st.stopping = true;
            st.lan_gen += 1;
            st.lan = LanIssue::default();
            st.tailnet.clear();
            st.front.clear();
            st.fail("", "");
            (
                st.run.take(),
                st.lan_stop.take(),
                st.tailnet_stop.take(),
                st.serve.take(),
                std::mem::take(&mut st.listeners),
                st.run_key.take(),
                st.adding.take(),
            )
        };
        if let Some(k) = key {
            core.release(k);
        }
        for c in [run, lan_stop, tailnet_stop].into_iter().flatten() {
            c.cancel();
        }
        for l in &listeners {
            l.life.cancel();
        }
        self.stop_mdns();
        // The stop owns every route this node named in tailscale-serve.json: the one in force, one being added (after
        // that call is over), and one a call was about to reuse when the run ended. Each goes only while Tailscale holds
        // exactly GOAT's forward (protect-existing). Bounded by the daemon's drain; a route left over is still named and
        // the next start removes it (`drop_stale_serve`, as Go's).
        if route.is_some_and(|r| r.owned) || adding.is_some() || self.opts.windows {
            let (me, core) = (Arc::clone(self), Arc::clone(core));
            let bound = core
                .settings()
                .limits
                .drain
                .saturating_sub(Duration::from_secs(1));
            let bound = bound.max(Duration::from_secs(1));
            self.keep_pending(tokio::spawn(async move {
                let work = async {
                    // After every operation under way: their Tailscale calls end with the run, and a removal they
                    // already started (`direct.set off`) finishes and forgets its route first, so the sweep never
                    // reads a route that is being removed and never sends a second `off` (Go's `endDirect` takes
                    // `op`). Taken here, in the task, never under the link lifecycle lock.
                    let _op = me.op.lock().await;
                    if let Some(a) = adding {
                        me.finish_adding(&core, a).await;
                    }
                    me.drop_owned_routes(&core).await;
                };
                let _ = tokio::time::timeout(bound, work).await;
            }));
        }
        self.report(core);
        // The drain waits for the closed listeners too.
        for l in listeners {
            self.keep_pending(tokio::spawn(async move { l.wait_done().await }));
        }
        self.stopped.send_replace(true);
    }
}

/// The driver P2-A runs.
pub(crate) struct Driver(pub Arc<Direct>);

impl DirectDriver for Driver {
    fn start(&self, core: &Arc<Core>, request: &DirectRequest) {
        self.0.start(core, request);
    }

    fn stop(&self, core: &Arc<Core>) {
        self.0.stop(core);
    }
}

/// Go's `every` as a ticker: [`Every::next`] resolves every `period` (the first time after one period) and returns
/// false once `stop` ended.
pub(crate) struct Every(tokio::time::Interval);

impl Every {
    pub fn new(period: Duration) -> Self {
        let start = tokio::time::Instant::now() + period;
        let mut t = tokio::time::interval_at(start, period.max(Duration::from_millis(1)));
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Every(t)
    }

    pub async fn next(&mut self, stop: &Cancel) -> bool {
        tokio::select! {
            _ = self.0.tick() => !stop.is_cancelled(),
            () = stop.cancelled() => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_spends_four_and_refills_one_every_two_hours() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut b = AdvertBudget::default();
        for _ in 0..4 {
            assert!(b.take(t0));
        }
        assert!(!b.take(t0 + Duration::from_secs(3600)));
        assert!(b.take(t0 + ADVERT_REFILL));
        assert!(!b.take(t0 + ADVERT_REFILL + Duration::from_secs(60)));
        // a long pause refills to the burst, never beyond
        let later = t0 + ADVERT_REFILL * 20;
        for _ in 0..4 {
            assert!(b.take(later));
        }
        assert!(!b.take(later));
    }

    #[test]
    fn status_reads_like_direct_status() {
        let mut st = State::default();
        assert_eq!(st.status(), DirectStatus::default());
        st.mode = MODE_TAILNET;
        st.fail("no Tailscale address", "no_tailnet");
        let s = st.status();
        assert_eq!(
            (s.state.as_str(), s.error_code.as_str(), s.mode.as_str()),
            ("failed", "no_tailnet", "tailnet")
        );
        st.serve = Some(ServeRoute {
            port: 47021,
            target: "127.0.0.1:47021".into(),
            owned: true,
        });
        st.front = vec!["100.64.0.3".parse().unwrap()];
        assert_eq!(st.status().state, "100.64.0.3:47021");
        assert_eq!(st.reachable(), ["100.64.0.3:47021".parse().unwrap()]);
    }
}
