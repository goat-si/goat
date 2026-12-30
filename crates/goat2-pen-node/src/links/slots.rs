//! The link driver: one uplink slot per relay, each its own `goat2-pen-net` [`Uplink`] feeding one shared session
//! queue, its state reported to P2-A's relay board under the board generation of the current slot list.
//!
//! A slot's state changes and its publication happen in one step under the slot state lock, and only a slot in the
//! current list publishes (a retired slot, or a renewal uplink not swapped in yet, keeps its state to itself). The
//! renewal's takeover marks and its settlement take the same lock, so a renewal settling and a socket callback never
//! overwrite each other. Changing the list (learned, fallback on or off) reopens the board with every slot's current
//! state under P2-A's link lifecycle lock. A new dial or redial is admitted only under that lifecycle lock and only
//! while the node neither failed closed nor stops (P2-A marks the D7a state before it takes the lock to stop the
//! driver). Every uplink and renewal task is tracked until it ends: a stop cancels them, the lane task waits for the
//! last one on shutdown, dropping the lane task aborts the rest, and nothing registers once the shutdown closed the
//! tracker.
//!
//! Owner: lane P2-C (links). Ports `pen/internal/daemon/daemon.go:754-1125` (`uplinkSlot`, `startUplinks`,
//! `newSlotLocked`, `setUplinkStateLocked`, `stopUplinks`, `onUplink`, `replacedBackoff`) and `wake.go`'s
//! `redialUplinks`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::uplink::{AcceptQueue, Uplink, UplinkOptions, WebhookBridge};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::strictjson::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, watch};
use tokio::task::AbortHandle;

use super::LinkOptions;
use super::plan::load_learned;
use super::standby::StandbyGate;
use crate::runtime::bus::StopSignal;
use crate::runtime::ports::{LinkDriver, RelayPlan as BoardPlan};
use crate::runtime::relays::{SOURCE_FALLBACK, SOURCE_LEARNED, Slot as BoardSlot, UPLINK_STANDBY};
use crate::runtime::{Core, DAEMON_JSON};

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `tokenDigest`.
pub(super) fn digest(tok: &str) -> [u8; 32] {
    Sha256::digest(tok.as_bytes()).into()
}

/// Whether the node still admits new relay work: neither failed closed (D7a) nor stopping.
pub(super) fn admits(core: &Core) -> bool {
    core.fail_closed().is_none() && !core.stop_signal().is_stopped()
}

#[derive(Debug, Default, Clone)]
pub(super) struct SlotState {
    pub(super) state: String,
    pub(super) rtt_ms: i64,
    pub(super) rtt_at: i64,
    pub(super) dialed: [u8; 32],
}

/// `uplinkSlot`.
pub(super) struct Slot {
    pub(super) url: String,
    /// "" for a configured relay, else learned or fallback (changes only under the slot state lock).
    source: Mutex<String>,
    /// A standby relay held back for the primaries: [`super::standby`] opened it and closes it.
    pub(super) standby: bool,
    pub(super) up: Arc<Uplink>,
    pub(super) cancel: Cancel,
    m: Mutex<SlotState>,
    /// The uplink's own last report, whatever is published for it.
    pub(super) connected: AtomicBool,
    /// Replaced or given up: its late callbacks change nothing.
    pub(super) retired: AtomicBool,
    /// The slot this renewal uplink replaces once its relay took it.
    pub(super) renews: Mutex<Option<Weak<Slot>>>,
    /// The renewal uplink under way for this slot, and whether the relay replaced this socket (4409) meanwhile.
    pub(super) renewal: Mutex<Option<Arc<Slot>>>,
    pub(super) replaced_during_renewal: AtomicBool,
    /// Set once the relay took this renewal uplink (first pong, or the old socket's 4409); under the slot state lock.
    pub(super) taken: watch::Sender<bool>,
    /// Set when a restart of the uplinks ended this renewal uplink before its relay took it.
    pub(super) dropped: watch::Sender<bool>,
}

impl Slot {
    pub(super) fn state(&self) -> String {
        lock(&self.m).state.clone()
    }

    pub(super) fn rtt(&self) -> (i64, i64) {
        let m = lock(&self.m);
        (m.rtt_ms, m.rtt_at)
    }

    pub(super) fn dialed(&self) -> [u8; 32] {
        lock(&self.m).dialed
    }

    pub(super) fn set_dialed(&self, d: [u8; 32]) {
        lock(&self.m).dialed = d;
    }

    pub(super) fn source(&self) -> String {
        lock(&self.source).clone()
    }

    /// Changes the source (the caller holds the slot state lock).
    pub(super) fn set_source(&self, s: &str) {
        s.clone_into(&mut lock(&self.source));
    }

    fn board(&self) -> BoardSlot {
        let m = lock(&self.m).clone();
        BoardSlot {
            url: self.url.clone(),
            source: self.source(),
            uplink: m.state,
            rtt_ms: m.rtt_ms,
            rtt_at: m.rtt_at,
        }
    }

    pub(super) fn mark_taken(&self) {
        self.taken.send_replace(true);
    }

    pub(super) fn mark_dropped(&self) {
        self.dropped.send_replace(true);
    }
}

/// The driver's state (Go's `upMu` fields).
#[derive(Default)]
pub(super) struct State {
    /// The run of the current uplinks (Go's `runCtx` while uplinks may run); None before a start and after a stop.
    pub(super) run: Option<Cancel>,
    /// The board generation of `slots`.
    pub(super) generation: u64,
    pub(super) slots: Vec<Arc<Slot>>,
    pub(super) renewing: Vec<Arc<Slot>>,
    pub(super) fallback_on: bool,
    pub(super) learned: Vec<String>,
    /// Renewal uplinks given up, by relay (`renewAbandoned`).
    pub(super) abandoned: HashMap<String, Instant>,
}

impl State {
    pub(super) fn current(&self, sl: &Arc<Slot>) -> bool {
        self.slots.iter().any(|s| Arc::ptr_eq(s, sl))
    }
}

/// The renewal under way (`renewCancel`, `renewDone`).
#[derive(Default)]
pub(super) struct RenewRun {
    pub(super) cancel: Option<Cancel>,
    pub(super) done: Option<watch::Receiver<bool>>,
}

/// Every task the links started: abort handles of the running ones and how many have not ended.
#[derive(Default)]
struct Tracker {
    handles: Vec<AbortHandle>,
    live: usize,
    closed: bool,
}

/// The relay links of one node.
pub struct Links {
    pub(super) me: Weak<Links>,
    pub(super) opts: LinkOptions,
    accept: Arc<AcceptQueue>,
    /// The attached host's webhook messages, over every uplink.
    webhooks: Arc<WebhookBridge>,
    id: OnceLock<Arc<PenIdentity>>,
    core: OnceLock<Weak<Core>>,
    pub(super) st: Mutex<State>,
    /// Go's `relaysMu`: orders relay changes with the learners and renewals (taken before the lifecycle lock).
    pub(super) relays_mu: Mutex<()>,
    pub(super) renew: Mutex<RenewRun>,
    /// When the standby uplinks open and close (taken after `st`).
    pub(super) standby: Mutex<StandbyGate>,
    pub(super) standby_changed: Notify,
    tasks: Mutex<Tracker>,
    idle: Notify,
    pub(super) wakes: watch::Sender<u64>,
    pub(super) wake_ticks: watch::Sender<u64>,
    pub(super) recovery_ticks: watch::Sender<u64>,
    ups: watch::Sender<u64>,
    auths: Mutex<HashMap<String, u64>>,
    reached_up: AtomicBool,
    last_up_ms: AtomicI64,
}

impl std::fmt::Debug for Links {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Links").finish_non_exhaustive()
    }
}

impl Links {
    pub(super) fn new(opts: LinkOptions, accept: Arc<AcceptQueue>) -> Arc<Links> {
        Arc::new_cyclic(|me| Links {
            me: me.clone(),
            opts,
            accept,
            webhooks: WebhookBridge::new(),
            id: OnceLock::new(),
            core: OnceLock::new(),
            st: Mutex::new(State::default()),
            relays_mu: Mutex::new(()),
            renew: Mutex::new(RenewRun::default()),
            standby: Mutex::new(StandbyGate::default()),
            standby_changed: Notify::new(),
            tasks: Mutex::new(Tracker::default()),
            idle: Notify::new(),
            wakes: watch::channel(0).0,
            wake_ticks: watch::channel(0).0,
            recovery_ticks: watch::channel(0).0,
            ups: watch::channel(0).0,
            auths: Mutex::new(HashMap::new()),
            reached_up: AtomicBool::new(false),
            last_up_ms: AtomicI64::new(0),
        })
    }

    /// Binds the links to one node at install: its identity (the one the daemon loaded) and the learned relays of its
    /// home (`loadLearnedRelays`).
    pub(super) fn attach(&self, core: &Arc<Core>) -> Result<(), String> {
        let id = core
            .home()
            .load_identity()
            .map_err(|e| format!("links: {e}"))?
            .ok_or("links: no identity in this state directory")?;
        if id.sign_pub_b64() != core.keys().sign_pub || id.noise_pub_b64() != core.keys().noise_pub
        {
            return Err("links: identity.json changed since the daemon loaded it".into());
        }
        if self.id.set(Arc::new(id)).is_err() || self.core.set(Arc::downgrade(core)).is_err() {
            return Err("links: already installed on a daemon".into());
        }
        let learned = load_learned(core.home(), &core.config().relay_list(), &|m| core.log(m));
        self.lock().learned = learned;
        Ok(())
    }

    pub(super) fn core(&self) -> Option<Arc<Core>> {
        self.core.get().and_then(Weak::upgrade)
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.st)
    }

    /// The queue every uplink's relay sessions arrive on (P2-D answers them).
    pub fn accept_queue(&self) -> Arc<AcceptQueue> {
        Arc::clone(&self.accept)
    }

    /// Connects one host with the relays that offer webhooks.
    pub fn webhooks(&self) -> &Arc<WebhookBridge> {
        &self.webhooks
    }

    /// Counts the wakes from sleep (P2-F's addresses, P2-G's entitlement refresh, P2-D's relay winners follow it).
    pub fn wakes(&self) -> watch::Receiver<u64> {
        self.wakes.subscribe()
    }

    /// Counts the wake checks done (tests wait for each one).
    pub fn wake_ticks(&self) -> watch::Receiver<u64> {
        self.wake_ticks.subscribe()
    }

    /// Counts the relay recovery checks done (`recoveryTicks`).
    pub fn recovery_ticks(&self) -> watch::Receiver<u64> {
        self.recovery_ticks.subscribe()
    }

    /// Counts the times a current uplink came up (P2-B pushes the mesh on each, `onUplink`'s `pushAll`).
    pub fn ups(&self) -> watch::Receiver<u64> {
        self.ups.subscribe()
    }

    /// How many times an uplink to `url` authenticated (every socket, renewal ones included).
    pub fn authentications(&self, url: &str) -> u64 {
        lock(&self.auths).get(url).copied().unwrap_or(0)
    }

    /// Whether a current uplink was up since the start (`relayReachedUp`, P2-F's LAN advice).
    pub fn relay_reached_up(&self) -> bool {
        self.reached_up.load(Ordering::SeqCst)
    }

    /// When a current uplink last was up, Unix ms (`relayLastUp`; 0: never).
    pub fn relay_last_up_ms(&self) -> i64 {
        self.last_up_ms.load(Ordering::SeqCst)
    }

    /// Uplink and renewal tasks that have not ended.
    pub fn running_tasks(&self) -> usize {
        lock(&self.tasks).live
    }

    /// The learned relays (`relays-learned.json` as held).
    pub fn learned(&self) -> Vec<String> {
        self.lock().learned.clone()
    }

    pub(super) fn token(&self) -> String {
        self.opts
            .entitlement
            .as_ref()
            .map(|e| e.token())
            .unwrap_or_default()
    }

    /// Starts a tracked task; false (nothing started) once the shutdown closed the tracker.
    pub(super) fn spawn(
        &self,
        fut: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> bool {
        struct Done(Weak<Links>);
        impl Drop for Done {
            fn drop(&mut self) {
                if let Some(l) = self.0.upgrade() {
                    lock(&l.tasks).live -= 1;
                    l.idle.notify_waiters();
                }
            }
        }
        let mut t = lock(&self.tasks);
        if t.closed {
            return false;
        }
        t.live += 1;
        let done = Done(self.me.clone());
        let h = tokio::spawn(async move {
            let _done = done;
            fut.await;
        });
        t.handles.retain(|h| !h.is_finished());
        t.handles.push(h.abort_handle());
        true
    }

    /// Closes the tracker and waits until every task ended (each ends once its slot or renewal is cancelled). If this
    /// future is dropped first (P2-A ends lane tasks past its drain bound), every task still running is aborted.
    pub(super) async fn drain(&self) {
        struct Reap<'a>(&'a Links);
        impl Drop for Reap<'_> {
            fn drop(&mut self) {
                for h in &lock(&self.0.tasks).handles {
                    h.abort();
                }
            }
        }
        let _reap = Reap(self);
        lock(&self.tasks).closed = true;
        loop {
            let idle = self.idle.notified();
            tokio::pin!(idle);
            idle.as_mut().enable();
            if lock(&self.tasks).live == 0 {
                return;
            }
            idle.await;
        }
    }

    /// The lane task: the wake, recovery and standby loops until the stop, then every uplink task is cancelled and waited for.
    pub(super) async fn serve(self: Arc<Self>, core: Arc<Core>, stop: StopSignal) {
        tokio::join!(
            super::wake::wake_loop(Arc::clone(&self), Arc::clone(&core), stop.clone()),
            super::recovery::recovery_loop(Arc::clone(&self), Arc::clone(&core), stop.clone()),
            super::standby::standby_loop(Arc::clone(&self), Arc::clone(&core), stop),
        );
        {
            let mut st = self.lock();
            self.retire_all_locked(&mut st);
        }
        self.drain().await;
    }

    /// Cancels every slot and renewal of the current run (Go's slot cancels in `startUplinks` and `stopUplinks`).
    fn retire_all_locked(&self, st: &mut State) {
        if let Some(run) = st.run.take() {
            run.cancel();
        }
        for s in st.slots.drain(..) {
            s.retired.store(true, Ordering::SeqCst);
            s.cancel.cancel();
        }
        self.cancel_renewals_locked(st);
        if let Some(c) = lock(&self.renew).cancel.take() {
            c.cancel();
        }
    }

    /// Closes the current slots `which` selects, with the renewals under way for them: a renewal has a socket and a
    /// cancel of its own and would come up after its slot is gone.
    pub(super) fn retire_locked(&self, st: &mut State, which: impl Fn(&Slot) -> bool) {
        for s in st.slots.extract_if(.., |s| which(s)) {
            s.retired.store(true, Ordering::SeqCst);
            s.cancel.cancel();
        }
        for s in st.renewing.extract_if(.., |s| which(s)) {
            s.retired.store(true, Ordering::SeqCst);
            s.cancel.cancel();
            s.mark_dropped();
            st.abandoned.insert(s.url.clone(), Instant::now());
        }
    }

    /// `cancelRenewalsLocked`.
    pub(super) fn cancel_renewals_locked(&self, st: &mut State) {
        for s in st.renewing.drain(..) {
            s.retired.store(true, Ordering::SeqCst);
            s.cancel.cancel();
            s.mark_dropped();
            st.abandoned.insert(s.url.clone(), Instant::now());
        }
    }

    /// Publishes the current list with every slot's state, and the configured standby relays without one (the caller holds P2-A's link lifecycle lock): a new board
    /// generation for the slots. Nothing when the node no longer admits relay work or the board refuses (a terminal
    /// or fail-closed halt).
    pub(super) fn reopen_locked(&self, core: &Arc<Core>, st: &mut State) {
        if !admits(core) {
            return;
        }
        let configured = core.config().relay_list();
        let mut slots: Vec<BoardSlot> = st.slots.iter().map(|s| s.board()).collect();
        for u in configured.iter().filter(|u| core.stands_by(u)) {
            if !slots.iter().any(|s| s.url == *u) {
                slots.push(BoardSlot {
                    url: u.clone(),
                    uplink: UPLINK_STANDBY.into(),
                    ..BoardSlot::default()
                });
            }
        }
        // `up` compares the listing with config.json's order
        slots.sort_by_key(|s| {
            configured
                .iter()
                .position(|u| *u == s.url)
                .unwrap_or(usize::MAX)
        });
        if let Some(g) = core.relays().open(slots) {
            st.generation = g;
            core.publish_relays();
        }
    }

    /// `addSlotLocked` (the caller holds the lifecycle lock).
    pub(super) fn add_slot_locked(&self, core: &Core, st: &mut State, url: &str, source: &str) {
        if let Some(sl) = self.new_slot_locked(core, st, url, source, None) {
            st.slots.push(sl);
        }
    }

    fn replaced_backoff(&self) -> (Duration, Duration) {
        let lo = self.opts.replaced_backoff;
        (lo, self.opts.replaced_max_backoff.max(lo))
    }

    /// `newSlotLocked`: starts one uplink to `url` without listing it; `renews` is the slot a renewal replaces. The
    /// caller holds the lifecycle lock; None while uplinks do not run, the node no longer admits relay work, or the
    /// shutdown closed the task tracker.
    pub(super) fn new_slot_locked(
        &self,
        core: &Core,
        st: &mut State,
        url: &str,
        source: &str,
        renews: Option<&Arc<Slot>>,
    ) -> Option<Arc<Slot>> {
        if !admits(core) {
            return None;
        }
        let run = st.run.as_ref()?;
        let id = Arc::clone(self.id.get()?);
        let cancel = run.child();
        let (lo, hi) = self.replaced_backoff();
        let me = self.me.clone();
        let sl = Arc::new_cyclic(|w: &Weak<Slot>| {
            let opts = UplinkOptions {
                on_state: Some(callback(&me, w, |l, s, up: bool| l.on_state(s, up))),
                on_pong: Some(callback(&me, w, |l, s, rtt: Duration| l.on_pong(s, rtt))),
                entitlement: Some({
                    let (me, w) = (me.clone(), w.clone());
                    Arc::new(move || {
                        let Some(l) = me.upgrade() else {
                            return String::new();
                        };
                        let tok = l.token();
                        if let Some(s) = w.upgrade() {
                            s.set_dialed(digest(&tok));
                        }
                        tok
                    })
                }),
                on_auth_rejected: Some(callback(&me, w, |l, _s, code: u16| {
                    l.on_auth_rejected(code)
                })),
                on_not_live_member: Some({
                    let f = callback(&me, w, |l, s, (): ()| l.on_not_live_member(s));
                    Arc::new(move || f(()))
                }),
                logf: Some({
                    let (me, w) = (me.clone(), w.clone());
                    Arc::new(move |line: &str| {
                        if let (Some(l), Some(s)) = (me.upgrade(), w.upgrade()) {
                            l.uplink_log(&s, line);
                        }
                    })
                }),
                replaced_backoff: lo,
                replaced_max_backoff: hi,
                on_replaced: Some(callback(&me, w, |l, s, d: Duration| l.on_replaced(s, d))),
                webhooks: Some(Arc::clone(&self.webhooks)),
                ..UplinkOptions::default()
            };
            Slot {
                url: url.to_owned(),
                source: Mutex::new(source.to_owned()),
                standby: core.stands_by(url),
                up: Uplink::new_into(
                    url,
                    id,
                    self.opts.net.clone(),
                    opts,
                    Arc::clone(&self.accept),
                ),
                cancel: cancel.clone(),
                m: Mutex::new(SlotState {
                    state: "connecting".into(),
                    ..SlotState::default()
                }),
                connected: AtomicBool::new(false),
                retired: AtomicBool::new(false),
                renews: Mutex::new(None),
                renewal: Mutex::new(None),
                replaced_during_renewal: AtomicBool::new(false),
                taken: watch::channel(false).0,
                dropped: watch::channel(false).0,
            }
        });
        let up = Arc::clone(&sl.up);
        // With a 4409 backoff set, run outlives a 4409 and returns only once the slot is cancelled. The uplink dials
        // again by itself after each backoff, inside this task: every poll first checks the D7a mark, so once P2-A
        // marked the node failed closed (before it stops the driver) the future is dropped instead of polled, and no
        // new dial starts. A healthy uplink ends there too, as the fail-closed stop would end it.
        let task_cancel = cancel.clone();
        let watched = self.core.get().cloned().unwrap_or_default();
        if !self.spawn(async move {
            let mut run = std::pin::pin!(up.run(&task_cancel));
            std::future::poll_fn(|cx| {
                if watched.upgrade().is_none_or(|c| c.fail_closed().is_some()) {
                    return std::task::Poll::Ready(());
                }
                run.as_mut().poll(cx).map(|_| ())
            })
            .await;
        }) {
            cancel.cancel();
            return None;
        }
        if let Some(old) = renews {
            *lock(&sl.renews) = Some(Arc::downgrade(old));
            old.replaced_during_renewal.store(false, Ordering::SeqCst);
            *lock(&old.renewal) = Some(Arc::clone(&sl));
        }
        Some(sl)
    }

    /// `setUplinkStateLocked`: the slot's state, and the board's while the slot is current, in one step under the
    /// slot state lock the caller holds.
    pub(super) fn report_locked(&self, core: &Core, st: &State, sl: &Arc<Slot>, state: &str) {
        let was_up = {
            let mut m = lock(&sl.m);
            let was = m.state == "up";
            state.clone_into(&mut m.state);
            was
        };
        if !st.current(sl) {
            return;
        }
        if state == "up" {
            self.reached_up.store(true, Ordering::SeqCst);
            self.last_up_ms.store(core.now_ms(), Ordering::SeqCst);
        } else if was_up {
            self.last_up_ms.store(core.now_ms(), Ordering::SeqCst);
        }
        core.set_uplink(&sl.url, st.generation, state);
        self.observe_primaries(st);
    }

    /// `setUplinkState`.
    pub(super) fn report(&self, sl: &Arc<Slot>, state: &str) {
        if let Some(core) = self.core() {
            let st = self.lock();
            self.report_locked(&core, &st, sl, state);
        }
    }

    /// `writeDaemonJSON(now)`, under the slot state lock and only while uplinks run, so no write lands after the stop
    /// (P2-A removes the file once the lane drained).
    pub(super) fn write_daemon_json(&self) {
        let Some(core) = self.core() else {
            return;
        };
        let st = self.lock();
        if st.run.is_none() || core.stop_signal().is_stopped() {
            return;
        }
        let v = Value::Object(vec![
            ("pid".into(), Value::int(core.pid())),
            ("started".into(), Value::int(core.now_ms())),
            ("uplink".into(), Value::str(core.relays().uplink_state())),
        ]);
        if let Err(e) = core.home().write_json(DAEMON_JSON, &v, 0o600) {
            core.log(&format!("daemon.json: {e}"));
        }
        drop(st);
    }

    fn on_state(&self, sl: &Arc<Slot>, up: bool) {
        sl.connected.store(up, Ordering::SeqCst);
        if up {
            *lock(&self.auths).entry(sl.url.clone()).or_default() += 1;
        }
        let Some(core) = self.core() else {
            return;
        };
        {
            let st = self.lock();
            if sl.retired.load(Ordering::SeqCst) {
                return;
            }
            if !up && lock(&sl.renewal).is_some() {
                // Most likely the relay replacing this socket with the renewal uplink; the renewal settles the state.
                return;
            }
            // onUplink
            if up {
                self.report_locked(&core, &st, sl, "up");
                if st.current(sl) {
                    self.ups.send_modify(|n| *n += 1);
                }
            } else if sl.state() == "up" {
                self.report_locked(&core, &st, sl, "connecting");
            }
        }
        self.write_daemon_json();
    }

    fn on_pong(&self, sl: &Arc<Slot>, rtt: Duration) {
        let Some(core) = self.core() else {
            return;
        };
        let (ms, at) = (
            i64::try_from(rtt.as_millis()).unwrap_or(i64::MAX),
            core.now_ms(),
        );
        let st = self.lock();
        {
            let mut m = lock(&sl.m);
            m.rtt_ms = ms.max(1);
            m.rtt_at = at;
        }
        if st.current(sl) {
            core.set_rtt(&sl.url, st.generation, ms, at);
        }
        if lock(&sl.renews).is_some() {
            // The relay answers a ping only after the authentication answer sent before it.
            sl.mark_taken();
        }
    }

    fn on_auth_rejected(&self, code: u16) {
        if let Some(core) = self.core() {
            core.log(&format!(
                "uplink rejected with HTTP {code}; scheduling entitlement refresh"
            ));
        }
        if let Some(e) = &self.opts.entitlement {
            e.rejected(code);
        }
    }

    fn on_not_live_member(&self, sl: &Arc<Slot>) {
        if sl.retired.load(Ordering::SeqCst) {
            return;
        }
        self.report(sl, "parked");
        if let Some(core) = self.core() {
            core.log(&format!(
                "{}: relay says not-live-member; parking this uplink (direct sessions stay up)",
                sl.url
            ));
        }
    }

    fn uplink_log(&self, sl: &Arc<Slot>, line: &str) {
        if sl.retired.load(Ordering::SeqCst) || lock(&sl.renewal).is_some() {
            // A socket a renewal is replacing: its 4409 and close are the handover, not news.
            return;
        }
        if let Some(core) = self.core() {
            core.log(&format!("{}: {line}", sl.url));
        }
    }

    fn on_replaced(&self, sl: &Arc<Slot>, retry_in: Duration) {
        let Some(core) = self.core() else {
            return;
        };
        {
            // Under the slot state lock: a renewal settles either before this (no renewal left) or after it (taken).
            let _st = self.lock();
            if sl.retired.load(Ordering::SeqCst) {
                return;
            }
            if let Some(fresh) = lock(&sl.renewal).clone() {
                sl.replaced_during_renewal.store(true, Ordering::SeqCst);
                fresh.mark_taken();
                return;
            }
        }
        if self.take_abandoned_renewal(&sl.url) {
            core.log(&format!(
                "{}: the relay took a renewal uplink this node had given up; dialing again at once",
                sl.url
            ));
            self.report(sl, "connecting");
            self.redial(&core, |s| Arc::ptr_eq(s, sl));
            return;
        }
        core.log(&format!(
            "{}: uplink replaced by another pen for this node (4409); dialing again in {}",
            sl.url,
            super::go_secs(retry_in)
        ));
        self.report(sl, "replaced");
        self.write_daemon_json();
    }

    /// Redials the current slots `which` selects, under the lifecycle lock and only while the node admits relay
    /// work and the board is open.
    pub(super) fn redial(&self, core: &Core, which: impl Fn(&Arc<Slot>) -> bool) {
        let _links = core.links_lock();
        if !admits(core) || !core.relays().halted().is_empty() {
            return;
        }
        for s in self.lock().slots.iter().filter(|s| which(s)) {
            s.up.redial();
        }
    }

    /// `redialUplinks`: every current uplink drops its socket and dials at once.
    pub fn redial_uplinks(&self, core: &Core) {
        self.redial(core, |_| true);
    }

    /// Wakes disconnected/backed-off uplinks (e.g. relays in long 404/410 backoff) without
    /// disturbing healthy connected uplinks.
    pub fn redial_disconnected(&self, core: &Core) {
        self.redial(core, |s| !s.connected.load(Ordering::SeqCst));
    }
}

/// Wraps a callback so it holds neither the links nor the slot alive (the slot owns the uplink that owns it).
fn callback<A: 'static>(
    me: &Weak<Links>,
    w: &Weak<Slot>,
    f: impl Fn(&Arc<Links>, &Arc<Slot>, A) + Send + Sync + 'static,
) -> Arc<dyn Fn(A) + Send + Sync> {
    let (me, w) = (me.clone(), w.clone());
    Arc::new(move |a| {
        if let (Some(l), Some(s)) = (me.upgrade(), w.upgrade()) {
            f(&l, &s, a);
        }
    })
}

impl LinkDriver for Links {
    /// `startUplinks` with the gate open: the plan's configured slots (the board already lists them as connecting),
    /// the learned ones, and the fallback ones while fallback is on. Runs under P2-A's link lifecycle lock.
    fn start(&self, core: &Arc<Core>, plan: &BoardPlan) {
        let mut st = self.lock();
        self.retire_all_locked(&mut st);
        st.run = Some(Cancel::new());
        st.generation = plan.generation;
        let p = super::plan::relay_plan(
            &plan.configured,
            &st.learned,
            self.opts.fallback_relays.as_deref(),
        );
        let now_on = |u: &&String| !core.stands_by(u);
        for u in plan.configured.iter().filter(now_on) {
            self.add_slot_locked(core, &mut st, u, "");
        }
        let own = st.slots.len();
        for u in p.learned.iter().filter(now_on) {
            self.add_slot_locked(core, &mut st, u, SOURCE_LEARNED);
        }
        if st.fallback_on {
            for u in p.fallback.iter().filter(now_on) {
                self.add_slot_locked(core, &mut st, u, SOURCE_FALLBACK);
            }
        }
        self.restart_standby_gate(core, &st);
        if st.slots.len() != own || own != plan.configured.iter().filter(now_on).count() {
            self.reopen_locked(core, &mut st);
        }
    }

    /// `stopUplinks`: every slot and renewal ends and fallback turns off; the board's halt is already set.
    fn stop(&self, core: &Arc<Core>, _why: &str) {
        let mut st = self.lock();
        self.retire_all_locked(&mut st);
        self.restart_standby_gate(core, &st);
        st.fallback_on = false;
    }
}
