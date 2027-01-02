//! Run admission with a priority queue, and the cap on concurrent process starts (2).
//!
//! New runs are admitted freely while the host is not under critical pressure (owner decision
//! 2026-11-29, PRD decisions.md: no fixed run cap, dynamic admission from v1's host pressure,
//! never kill running work). Under critical pressure one new run at a time is admitted (G15, v1
//! parity: EffectOutbox.ts:215-219 @916b5ccc1b2 drops its start lane to one slot while critical).
//! A separate hard resource hold queues every new run, including the first, until recovery.
//! As in v1, only starting runs count against that slot: a new run counts as starting from its
//! admission until the engine accepts its turn ([RunSlot::turn_accepted]; owner decision
//! 2026-11-30, "free the slot once the turn starts"), or until its start ends without a turn
//! (declined, refused, failed, stopped, fenced) or it parks on a child wait. While critical, a new
//! run is admitted only when no run is starting, also one admitted before the host turned
//! critical (v1 EffectExecutionFences.ts:109-113 counts every executing start under the reduced
//! capacity). Work whose turn was already accepted never counts and keeps running; a run keeps
//! its place in `running` after acceptance. A waiting person's run takes the slot first; a child's or background run takes it
//! only when no person's run waits. A fixed cap applies only when one is set (GOAT2_MAX_RUNS,
//! tests). A run taking its slot back after a child wait is running work: it skips the pressure
//! check and never holds the critical slot.
//!
//! Waiting order (PRD runtime.md "줄과 상한"): human input first, child results next, background
//! last; a waiter moves up one class after 15 s and two after 30 s, so nothing starves.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use goat2_contracts::ThreadId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

use goat2_host_kit::pressure::Level;

/// Who is waiting for a run slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Human = 0,
    Child = 1,
    Background = 2,
}

struct Waiter {
    priority: Priority,
    since: Instant,
    tx: oneshot::Sender<RunPermit>,
    /// A run taking its slot back after a child wait (not a new run).
    resume: bool,
    /// The thread whose next run waits (new runs only).
    thread: Option<ThreadId>,
}

struct State {
    running: usize,
    waiters: Vec<Waiter>,
    /// The host's pressure level; while it is critical one new run at a time is admitted.
    level: Level,
    hard_hold: bool,
    /// New runs whose turn the engine has not accepted yet, whatever the level they were
    /// admitted at. While critical, a new run is admitted only when this is 0.
    starting: usize,
    /// Live [AdmissionHold]s: while any is held no new run is admitted (automatic updates close
    /// admission before they replace a runtime or the server, as GOAT 1's drain does before a
    /// replacement, sshRuntimeAutoUpdate.ts:669-685 @ origin/dev). Runs already admitted, and
    /// runs taking their slot back after a child wait, are running work and go on.
    held: usize,
    /// Global user/operator pause over all new agent runs (independent of maintenance holds,
    /// pressure holds, and per-thread Stop holds). Child-wait resumptions are never blocked.
    global_paused: bool,
    global_pause_reason: Option<String>,
    /// Hardware-RAM/CPU-aware soft concurrency limit complementing the 32 hard cap.
    soft_concurrency_limit: Option<usize>,
}

/// Holds admission of new runs until dropped ([Scheduler::hold_new_runs]).
pub struct AdmissionHold {
    sched: Arc<Scheduler>,
}

impl Drop for AdmissionHold {
    fn drop(&mut self) {
        {
            let mut state = self.sched.lock_state();
            state.held = state.held.saturating_sub(1);
            self.sched.admit(&mut state);
        }
        self.sched.changed();
    }
}

impl std::fmt::Debug for AdmissionHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AdmissionHold")
    }
}

pub struct Scheduler {
    /// A fixed cap on runs at once; None = admission by pressure alone.
    max_runs: Option<usize>,
    state: Mutex<State>,
    starts: Arc<Semaphore>,
    /// Bumped whenever running, waiting or the level changes (for the host status feed).
    changes: tokio::sync::watch::Sender<u64>,
    /// Admitted runs, including those parked on child waits.
    active: tokio::sync::watch::Sender<usize>,
    /// P4-B: holds new runs (an [AdmissionHold]) and UI commands while restart recovery runs.
    pub startup: goat2_host_kit::startup::StartupBarrier,
}

/// What admission looks like now: lane C's HostAdmission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admission {
    pub running: usize,
    pub waiting: usize,
    /// Threads whose next run waits while the host is critical, oldest first, each once.
    pub held_by_pressure: Vec<ThreadId>,
    pub max_runs: Option<usize>,
}

/// Holds one run slot until dropped. [RunPermit::slot] gives the handle used to park it.
pub struct RunPermit {
    slot: Arc<RunSlot>,
    counted: bool,
}

/// One live workspace preparation contributes to keep-awake until its task exits.
pub struct PreparationActivity(tokio::sync::watch::Sender<usize>);

impl Drop for PreparationActivity {
    fn drop(&mut self) {
        self.0.send_modify(|n| {
            debug_assert!(*n > 0 || std::thread::panicking());
            *n = n.saturating_sub(1);
        });
    }
}

/// A run's slot. Parking is owned by the slot: several waits of one run park it once, the run
/// finishing while parked does not release twice, and resuming waits for capacity again.
pub struct RunSlot {
    sched: Arc<Scheduler>,
    st: Mutex<SlotState>,
    /// Wakes resumptions waiting on another resumption's acquisition.
    reacquired: tokio::sync::Notify,
}

impl std::fmt::Debug for RunSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunSlot").finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct SlotState {
    /// This slot is counted in `running`.
    holding: bool,
    /// This run is still starting (counted in `State::starting`).
    starting: bool,
    /// Waits currently parking this slot.
    parks: usize,
    finished: bool,
    /// One resumption is acquiring the slot back; the others wait for it.
    reacquiring: bool,
}

impl RunPermit {
    fn new(sched: &Arc<Scheduler>, starting: bool) -> Self {
        if starting {
            sched.active.send_modify(|n| *n += 1);
        }
        Self {
            slot: Arc::new(RunSlot {
                sched: sched.clone(),
                st: Mutex::new(SlotState {
                    holding: true,
                    starting,
                    parks: 0,
                    finished: false,
                    reacquiring: false,
                }),
                reacquired: tokio::sync::Notify::new(),
            }),
            counted: starting,
        }
    }

    pub fn slot(&self) -> Arc<RunSlot> {
        self.slot.clone()
    }

    /// See [RunSlot::turn_accepted].
    pub fn turn_accepted(&self) {
        self.slot.turn_accepted();
    }

    /// Hand this permit's count over (the caller now accounts for it) without releasing.
    fn disown(mut self) {
        if self.counted {
            self.slot.sched.active.send_modify(|n| {
                debug_assert!(*n > 0 || std::thread::panicking());
                *n = n.saturating_sub(1);
            });
            self.counted = false;
        }
        let mut st = self.slot.lock_state();
        st.holding = false;
        st.starting = false;
        st.finished = true;
    }
}

impl RunSlot {
    /// This slot's state. A poisoned lock panics at the caller's line.
    #[track_caller]
    fn lock_state(&self) -> MutexGuard<'_, SlotState> {
        self.st.lock().expect("slot")
    }

    /// The engine accepted this run's turn: the run stops counting against the critical slot
    /// and the next waiting run is admitted at once; the run keeps its place in `running`.
    ///
    /// v1 parity: v1's critical start lane (EffectOutbox.ts:215-219 @916b5ccc1b2, capacity 1
    /// while critical) counts every `provider-turn.start` effect still executing, detached ones
    /// included while capacity is reduced (EffectExecutionFences.ts:106-122). That effect
    /// settles when RunExecutionService.startRootRun returns, right after the provider accepts
    /// the turn ("Wait for acceptance", RunExecutionService.ts:1900-1910; the token refresher it
    /// forks there is detached and does not delay the return), before the turn runs. GOAT 2's
    /// matching point is `start_turn` / `start_continuation` answering Accepted, where the
    /// actor writes run.accepted and the run becomes Running. A start that ends without a turn
    /// stops counting when its permit drops (finish).
    pub fn turn_accepted(&self) {
        let starting = std::mem::take(&mut self.lock_state().starting);
        if starting {
            self.sched.release_start();
        }
    }

    fn finish(&self) {
        let (release, starting) = {
            let mut st = self.lock_state();
            st.finished = true;
            (
                std::mem::take(&mut st.holding),
                std::mem::take(&mut st.starting),
            )
        };
        if release {
            self.sched.release(starting);
        }
    }

    /// A run blocked on a child (`thread.wait`, `thread.start {mode: wait}`) lends its slot while
    /// it waits. Without this, four parents waiting on children hold every slot and the children
    /// never start. The critical slot goes with it: the child may need it, and the run taking
    /// its slot back is running work that does not count against it.
    pub fn park(self: &Arc<Self>) -> Parked {
        let (release, starting) = {
            let mut st = self.lock_state();
            if st.finished {
                (false, false)
            } else {
                st.parks += 1;
                // Any wait that starts while the run holds its slot lends it: the run is
                // blocked on a child again, also when an earlier wait is still parked and a
                // resumed one already took the slot back.
                (
                    std::mem::take(&mut st.holding),
                    std::mem::take(&mut st.starting),
                )
            }
        };
        if release {
            self.sched.release(starting);
        }
        Parked {
            slot: Some(self.clone()),
        }
    }

    /// Take the slot back before this wait returns control to the run. Every finished wait does
    /// this, also while other waits of the same run are still parked: a run that runs again
    /// always holds a slot.
    async fn unpark(self: Arc<Self>) {
        {
            let mut st = self.lock_state();
            st.parks = st.parks.saturating_sub(1);
        }
        self.reacquire().await;
    }

    async fn reacquire(self: Arc<Self>) {
        // Several resumptions of one run share a single acquisition: the first acquires, the
        // others wait for it (four parents each queueing twice could otherwise hold every slot).
        loop {
            let notified = self.reacquired.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = self.lock_state();
                if st.finished || st.holding {
                    return;
                }
                if !st.reacquiring {
                    st.reacquiring = true;
                    break;
                }
            }
            notified.await;
        }
        // Cancelled while queued (its MCP call dropped): the guard hands the acquisition to a
        // background task, so the run's other resumptions are not left waiting on it.
        let mut guard = Reacquiring {
            slot: Some(self.clone()),
        };
        let permit = self.sched.acquire_resume().await.ok();
        guard.slot = None;
        let take = {
            let mut st = self.lock_state();
            st.reacquiring = false;
            let take = permit.is_some() && !st.finished && !st.holding;
            if take {
                st.holding = true;
            }
            take
        };
        if let (true, Some(permit)) = (take, permit) {
            permit.disown();
        }
        self.reacquired.notify_waiters();
    }
}

/// Held by the resumption acquiring a run's slot back; see [RunSlot::reacquire].
struct Reacquiring {
    slot: Option<Arc<RunSlot>>,
}

impl Drop for Reacquiring {
    fn drop(&mut self) {
        let Some(slot) = self.slot.take() else {
            return;
        };
        slot.lock_state().reacquiring = false;
        // Wake every resumption waiting on this acquisition now: each one either takes it over
        // or sees the run finished and returns. The background task below may first run only
        // after the run has finished, and then it returns without waking anyone.
        slot.reacquired.notify_waiters();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(slot.reacquire());
        }
    }
}

impl std::fmt::Debug for RunPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunPermit")
    }
}

/// See [RunSlot::park].
pub struct Parked {
    slot: Option<Arc<RunSlot>>,
}

impl Parked {
    /// Take the slot back before the run continues; waits for capacity under the cap.
    pub async fn resume(mut self) {
        if let Some(slot) = self.slot.take() {
            slot.unpark().await;
        }
    }
}

impl Drop for Parked {
    fn drop(&mut self) {
        // Dropped without resume (cancelled call): take the slot back in the background.
        if let Some(slot) = self.slot.take()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(slot.unpark());
        }
    }
}

impl Drop for RunPermit {
    fn drop(&mut self) {
        self.slot.finish();
        if self.counted {
            self.slot.sched.active.send_modify(|n| {
                debug_assert!(*n > 0 || std::thread::panicking());
                *n = n.saturating_sub(1);
            });
        }
    }
}

const AGE_ONE: Duration = Duration::from_secs(15);
const AGE_TWO: Duration = Duration::from_secs(30);

fn effective(w: &Waiter, now: Instant) -> i32 {
    let waited = now.saturating_duration_since(w.since);
    let boost = if waited >= AGE_TWO {
        2
    } else if waited >= AGE_ONE {
        1
    } else {
        0
    };
    w.priority as i32 - boost
}

impl Scheduler {
    /// The admission state. A poisoned lock panics at the caller's line.
    #[track_caller]
    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("sched")
    }

    pub fn new(max_runs: Option<usize>, max_starts: usize) -> Arc<Self> {
        Arc::new(Self {
            max_runs,
            state: Mutex::new(State {
                running: 0,
                waiters: Vec::new(),
                level: Level::Ok,
                hard_hold: false,
                starting: 0,
                held: 0,
                global_paused: false,
                global_pause_reason: None,
                soft_concurrency_limit: None,
            }),
            starts: Arc::new(Semaphore::new(max_starts)),
            changes: tokio::sync::watch::channel(0).0,
            active: tokio::sync::watch::channel(0).0,
            startup: Default::default(),
        })
    }

    /// Production constructor: probes machine RAM/CPU capacity and installs the hardware-aware
    /// soft concurrency limit when no explicit `max_runs` override was supplied.
    pub fn new_with_hardware_limit(max_runs: Option<usize>, max_starts: usize) -> Arc<Self> {
        let sched = Self::new(max_runs, max_starts);
        if max_runs.is_none() {
            let cap = goat2_host_kit::agent_control::probe_hardware_capacity();
            sched.apply_hardware_soft_limit(cap, None);
        }
        sched
    }

    /// Ask for a run slot for a new run. The receiver resolves when the slot is granted;
    /// dropping it gives the slot to the next waiter.
    pub fn acquire(self: &Arc<Self>, priority: Priority) -> oneshot::Receiver<RunPermit> {
        self.enqueue(priority, false, None)
    }

    /// [Scheduler::acquire] for a thread's next run, named in [Scheduler::admission].
    pub fn acquire_for(
        self: &Arc<Self>,
        priority: Priority,
        thread: ThreadId,
    ) -> oneshot::Receiver<RunPermit> {
        self.enqueue(priority, false, Some(thread))
    }

    /// A running run taking its slot back after a child wait: only a fixed cap holds it.
    fn acquire_resume(self: &Arc<Self>) -> oneshot::Receiver<RunPermit> {
        self.enqueue(Priority::Child, true, None)
    }

    /// Effective concurrency ceiling combining any fixed `max_runs` and hardware soft limit.
    fn effective_limit(&self, state: &State) -> Option<usize> {
        match (self.max_runs, state.soft_concurrency_limit) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// May a waiter of this kind get a slot now? Under critical pressure a new run needs the
    /// critical slot free (no run starting), and a child's or background run also needs no
    /// person's run waiting.
    fn admissible(&self, state: &State, resume: bool, priority: Priority) -> bool {
        if self
            .effective_limit(state)
            .is_some_and(|max| state.running >= max)
        {
            return false;
        }
        if !resume && (state.held > 0 || state.hard_hold || state.global_paused) {
            return false;
        }
        if resume || state.level != Level::Critical {
            return true;
        }
        state.starting == 0
            && (priority == Priority::Human
                || !state
                    .waiters
                    .iter()
                    .any(|w| !w.resume && w.priority == Priority::Human && !w.tx.is_closed()))
    }

    fn enqueue(
        self: &Arc<Self>,
        priority: Priority,
        resume: bool,
        thread: Option<ThreadId>,
    ) -> oneshot::Receiver<RunPermit> {
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.lock_state();
            // Queued, then granted at once when it is the best admissible waiter (admit also
            // drops waiters whose receiver is gone, so a stopped thread never holds up a live
            // one). The grant is sent before this returns: `try_recv` sees it.
            state.waiters.push(Waiter {
                priority,
                since: Instant::now(),
                tx,
                resume,
                thread,
            });
            self.admit(&mut state);
        }
        self.changed();
        rx
    }

    /// A process-start slot if one is free now (a snapshot for admission).
    pub fn start_slot_free(&self) -> bool {
        self.starts.available_permits() > 0
    }

    /// A process-start slot now, without waiting.
    pub fn try_start_slot(&self) -> Option<OwnedSemaphorePermit> {
        self.starts.clone().try_acquire_owned().ok()
    }

    /// One process-start slot (awaits).
    pub async fn start_slot(&self) -> OwnedSemaphorePermit {
        self.starts
            .clone()
            .acquire_owned()
            .await
            .expect("start semaphore never closes")
    }

    pub fn running(&self) -> usize {
        self.lock_state().running
    }

    pub fn waiting(&self) -> usize {
        self.lock_state().waiters.len()
    }

    /// Pause all new agent run admissions globally without cancelling active turns or blocking
    /// child-wait resumptions. Returns `true` if the pause state changed.
    pub fn pause_agents(self: &Arc<Self>, reason: Option<String>) -> bool {
        let reason = reason
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty());
        let changed = {
            let mut state = self.lock_state();
            if state.global_paused && state.global_pause_reason == reason {
                return false;
            }
            state.global_paused = true;
            state.global_pause_reason = reason;
            true
        };
        if changed {
            self.changed();
        }
        changed
    }

    /// Resume globally paused agent admissions without clearing per-thread or pressure holds.
    /// Returns `true` if agents were paused.
    pub fn resume_agents(self: &Arc<Self>) -> bool {
        {
            let mut state = self.lock_state();
            if !state.global_paused {
                return false;
            }
            state.global_paused = false;
            state.global_pause_reason = None;
            self.admit(&mut state);
        }
        self.changed();
        true
    }

    /// Whether global agent pause is currently active.
    pub fn agents_paused(&self) -> bool {
        self.lock_state().global_paused
    }

    /// Optional reason associated with an active global agent pause.
    pub fn agents_pause_reason(&self) -> Option<String> {
        self.lock_state().global_pause_reason.clone()
    }

    /// Configures a hardware-aware soft concurrency limit (`1..=32`) complementing the 32 hard cap.
    /// Raising or clearing the limit immediately admits queued waiters.
    pub fn set_soft_concurrency_limit(self: &Arc<Self>, limit: Option<usize>) {
        let clamped =
            limit.map(|n| n.clamp(1, goat2_host_kit::agent_control::HARD_CONCURRENCY_CAP));
        {
            let mut state = self.lock_state();
            if state.soft_concurrency_limit == clamped {
                return;
            }
            state.soft_concurrency_limit = clamped;
            self.admit(&mut state);
        }
        self.changed();
    }

    /// Applies the hardware-RAM/CPU-aware soft concurrency limit from `capacity` and optional
    /// explicit override, returning the computed limit.
    pub fn apply_hardware_soft_limit(
        self: &Arc<Self>,
        capacity: goat2_host_kit::agent_control::HardwareCapacity,
        explicit_override: Option<usize>,
    ) -> usize {
        let limit = goat2_host_kit::agent_control::compute_soft_concurrency_limit(
            capacity,
            explicit_override,
        );
        self.set_soft_concurrency_limit(Some(limit));
        limit
    }

    /// Currently active hardware-aware soft concurrency limit, if set.
    pub fn soft_concurrency_limit(&self) -> Option<usize> {
        self.lock_state().soft_concurrency_limit
    }

    /// Whether an [AdmissionHold] keeps new runs out now.
    pub fn holds_new_runs(&self) -> bool {
        let state = self.lock_state();
        state.held > 0 || state.global_paused
    }

    /// Close admission of new runs until the returned hold drops; they queue and start then, in
    /// their usual order. Running work is not touched.
    pub fn hold_new_runs(self: &Arc<Self>) -> AdmissionHold {
        self.lock_state().held += 1;
        self.changed();
        AdmissionHold {
            sched: Arc::clone(self),
        }
    }

    /// Set the host's pressure level; waiting runs start once it falls below critical.
    pub fn set_level(self: &Arc<Self>, level: Level) {
        {
            let mut state = self.lock_state();
            if state.level == level {
                return;
            }
            state.level = level;
            self.admit(&mut state);
        }
        self.changed();
    }

    /// Atomically update pressure admission and wake waiters when it changes.
    pub fn set_pressure(self: &Arc<Self>, level: Level, hard_hold: bool) -> bool {
        {
            let mut state = self.lock_state();
            if state.level == level && state.hard_hold == hard_hold {
                return false;
            }
            state.level = level;
            state.hard_hold = hard_hold;
            self.admit(&mut state);
        }
        self.changed();
        true
    }

    pub fn hard_pressure_held(&self) -> bool {
        self.lock_state().hard_hold
    }

    pub fn admission(&self) -> Admission {
        let state = self.lock_state();
        let mut held: Vec<&Waiter> = state
            .waiters
            .iter()
            .filter(|w| !w.resume && w.thread.is_some() && !w.tx.is_closed())
            .filter(|_| {
                state.hard_hold
                    || (state.held == 0
                        && !state.global_paused
                        && self
                            .effective_limit(&state)
                            .is_none_or(|max| state.running < max)
                        && state.level == Level::Critical
                        && state.starting > 0)
            })
            .collect();
        held.sort_by_key(|w| w.since);
        let mut ids: Vec<ThreadId> = Vec::new();
        for w in held {
            if let Some(id) = &w.thread
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
        Admission {
            running: state.running,
            waiting: state.waiters.iter().filter(|w| !w.tx.is_closed()).count(),
            held_by_pressure: ids,
            max_runs: self.max_runs,
        }
    }

    /// Would a new run of this priority get its slot right now (a fixed cap with room, the
    /// critical slot free while the host is critical, nobody admissible waiting ahead)? A
    /// snapshot: the answer can change a moment later.
    pub fn admits_new_run(&self, priority: Priority) -> bool {
        let state = self.lock_state();
        self.admissible(&state, false, priority)
            && !state
                .waiters
                .iter()
                .any(|w| !w.tx.is_closed() && self.admissible(&state, w.resume, w.priority))
    }

    /// Wakes when admission changes.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn watch_active(&self) -> tokio::sync::watch::Receiver<usize> {
        self.active.subscribe()
    }

    pub fn preparation_activity(&self) -> PreparationActivity {
        self.active.send_modify(|n| *n += 1);
        PreparationActivity(self.active.clone())
    }

    fn changed(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Wake [Scheduler::watch] for a change outside admission (a new pressure reading).
    pub fn touch(&self) {
        self.changed();
    }

    /// Withdraw a thread's waiting new-run request (a Stop, or a permit that already started
    /// its run): it leaves the queue at once and the host status feed wakes, so `waiting` and
    /// `waitingThreadIds` do not keep naming it until the next reading. A run taking its slot
    /// back is never withdrawn here.
    pub fn withdraw(self: &Arc<Self>, thread: &ThreadId) {
        {
            let mut state = self.lock_state();
            let before = state.waiters.len();
            state
                .waiters
                .retain(|w| w.resume || w.thread.as_ref() != Some(thread));
            if state.waiters.len() == before {
                return;
            }
        }
        // Nothing to admit: a waiter's admission depends on running, the level and the critical
        // slot, which a withdrawal does not change. (A person's run waits only while the cap or
        // the critical slot holds every new run, so its leaving frees nothing for a child.)
        self.changed();
    }

    fn release(self: &Arc<Self>, starting: bool) {
        {
            let mut state = self.lock_state();
            state.running = state.running.saturating_sub(1);
            if starting {
                state.starting = state.starting.saturating_sub(1);
            }
            self.admit(&mut state);
        }
        self.changed();
    }

    /// A run's turn was accepted: it no longer counts as starting, the run stays counted.
    fn release_start(self: &Arc<Self>) {
        {
            let mut state = self.lock_state();
            state.starting = state.starting.saturating_sub(1);
            self.admit(&mut state);
        }
        self.changed();
    }

    /// Grant waiters, best first, while one is admissible.
    fn admit(self: &Arc<Self>, state: &mut State) {
        state.waiters.retain(|w| !w.tx.is_closed());
        loop {
            let now = Instant::now();
            let Some(best) = state
                .waiters
                .iter()
                .enumerate()
                .filter(|(_, w)| self.admissible(state, w.resume, w.priority))
                .min_by_key(|(_, w)| (effective(w, now), w.since))
                .map(|(i, _)| i)
            else {
                return;
            };
            let waiter = state.waiters.remove(best);
            // A new run counts as starting (the critical slot) until its turn is accepted, or
            // until it ends or parks before that, at any level: it still counts if the host
            // turns critical meanwhile. A run taking its slot back is running work.
            let starting = !waiter.resume;
            state.running += 1;
            if starting {
                state.starting += 1;
            }
            if let Err(permit) = waiter.tx.send(RunPermit::new(self, starting)) {
                // The waiter went away: undo without re-entering release.
                permit.disown();
                state.running -= 1;
                if starting {
                    state.starting -= 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod agent_control_tests {
    use super::*;
    use goat2_host_kit::agent_control::{GIB_BYTES, HardwareCapacity};

    #[tokio::test]
    async fn global_pause_holds_new_runs_without_blocking_active_or_resumes() {
        let sched = Scheduler::new(None, 2);
        let active = sched.acquire(Priority::Human).await.unwrap();
        active.turn_accepted();
        let parked = active.slot().park();
        assert!(sched.pause_agents(Some("operator pause".into())));
        assert!(sched.agents_paused());
        assert_eq!(
            sched.agents_pause_reason().as_deref(),
            Some("operator pause")
        );
        assert!(!sched.admits_new_run(Priority::Human));
        let mut queued = sched.acquire_for(Priority::Human, ThreadId::from("new_run"));
        assert!(queued.try_recv().is_err());
        parked.resume().await;
        assert!(queued.try_recv().is_err());
        assert!(sched.resume_agents());
        assert!(!sched.agents_paused());
        assert!(queued.try_recv().is_ok());
    }

    #[tokio::test]
    async fn hardware_soft_concurrency_limit_enforces_tier_and_override() {
        let sched = Scheduler::new(None, 4);
        let cap = HardwareCapacity {
            total_ram_bytes: Some(8 * GIB_BYTES),
            cpu_cores: Some(8),
        };
        assert_eq!(sched.apply_hardware_soft_limit(cap, None), 4);
        assert_eq!(sched.soft_concurrency_limit(), Some(4));
        let mut held = Vec::new();
        for _ in 0..4 {
            let p = sched.acquire(Priority::Human).await.unwrap();
            p.turn_accepted();
            held.push(p);
        }
        let mut fifth = sched.acquire(Priority::Human);
        assert!(fifth.try_recv().is_err());
        assert_eq!(sched.apply_hardware_soft_limit(cap, Some(8)), 8);
        assert!(fifth.try_recv().is_ok());
    }
}
