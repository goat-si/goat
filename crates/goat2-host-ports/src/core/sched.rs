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

use std::sync::{Arc, Mutex};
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
}

/// Holds admission of new runs until dropped ([Scheduler::hold_new_runs]).
pub struct AdmissionHold {
    sched: Arc<Scheduler>,
}

impl Drop for AdmissionHold {
    fn drop(&mut self) {
        {
            let mut state = self.sched.state.lock().expect("sched");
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
        let mut st = self.slot.st.lock().expect("slot");
        st.holding = false;
        st.starting = false;
        st.finished = true;
    }
}

impl RunSlot {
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
        let starting = std::mem::take(&mut self.st.lock().expect("slot").starting);
        if starting {
            self.sched.release_start();
        }
    }

    fn finish(&self) {
        let (release, starting) = {
            let mut st = self.st.lock().expect("slot");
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
            let mut st = self.st.lock().expect("slot");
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
            let mut st = self.st.lock().expect("slot");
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
                let mut st = self.st.lock().expect("slot");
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
            let mut st = self.st.lock().expect("slot");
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
        slot.st.lock().expect("slot").reacquiring = false;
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
            }),
            starts: Arc::new(Semaphore::new(max_starts)),
            changes: tokio::sync::watch::channel(0).0,
            active: tokio::sync::watch::channel(0).0,
            startup: Default::default(),
        })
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

    /// May a waiter of this kind get a slot now? Under critical pressure a new run needs the
    /// critical slot free (no run starting), and a child's or background run also needs no
    /// person's run waiting.
    fn admissible(&self, state: &State, resume: bool, priority: Priority) -> bool {
        if self.max_runs.is_some_and(|max| state.running >= max) {
            return false;
        }
        if !resume && (state.held > 0 || state.hard_hold) {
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
            let mut state = self.state.lock().expect("sched");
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
        self.state.lock().expect("sched").running
    }

    pub fn waiting(&self) -> usize {
        self.state.lock().expect("sched").waiters.len()
    }

    /// Whether an [AdmissionHold] keeps new runs out now.
    pub fn holds_new_runs(&self) -> bool {
        self.state.lock().expect("sched").held > 0
    }

    /// Close admission of new runs until the returned hold drops; they queue and start then, in
    /// their usual order. Running work is not touched.
    pub fn hold_new_runs(self: &Arc<Self>) -> AdmissionHold {
        self.state.lock().expect("sched").held += 1;
        self.changed();
        AdmissionHold {
            sched: Arc::clone(self),
        }
    }

    /// Set the host's pressure level; waiting runs start once it falls below critical.
    pub fn set_level(self: &Arc<Self>, level: Level) {
        {
            let mut state = self.state.lock().expect("sched");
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
            let mut state = self.state.lock().expect("sched");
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
        self.state.lock().expect("sched").hard_hold
    }

    pub fn admission(&self) -> Admission {
        let state = self.state.lock().expect("sched");
        let mut held: Vec<&Waiter> = state
            .waiters
            .iter()
            .filter(|w| !w.resume && w.thread.is_some() && !w.tx.is_closed())
            .filter(|_| {
                state.hard_hold
                    || (state.held == 0
                        && self.max_runs.is_none_or(|max| state.running < max)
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
        let state = self.state.lock().expect("sched");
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
            let mut state = self.state.lock().expect("sched");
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
            let mut state = self.state.lock().expect("sched");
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
            let mut state = self.state.lock().expect("sched");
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
mod tests {

    #[tokio::test]
    async fn hard_pressure_holds_first_run_and_resumes_parked_work() {
        let sched = Scheduler::new(None, 1);
        let running = sched.acquire(Priority::Human).await.unwrap();
        running.turn_accepted();
        let parked = running.slot().park();
        assert!(sched.set_pressure(Level::Critical, true));
        let mut first = sched.acquire_for(Priority::Human, ThreadId::from("first"));
        assert!(first.try_recv().is_err());
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("first")]
        );
        parked.resume().await;
        assert!(first.try_recv().is_err());
        assert!(sched.set_pressure(Level::Ok, false));
        let _first = first.try_recv().expect("released on recovery");
        assert!(sched.admission().held_by_pressure.is_empty());
    }

    #[tokio::test]
    async fn hard_pressure_and_maintenance_holds_are_independent() {
        let sched = Scheduler::new(None, 1);
        let hold = sched.hold_new_runs();
        let mut first = sched.acquire_for(Priority::Human, ThreadId::from("first"));
        assert!(sched.admission().held_by_pressure.is_empty());
        assert!(sched.set_pressure(Level::Ok, true));
        assert!(!sched.set_pressure(Level::Ok, true));
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("first")]
        );
        drop(hold);
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("first")]
        );
        assert!(first.try_recv().is_err());
        assert!(sched.set_pressure(Level::Ok, false));
        assert!(first.try_recv().is_ok());
    }

    #[tokio::test]
    async fn hard_pressure_names_waiters_even_at_capacity() {
        let sched = Scheduler::new(Some(1), 1);
        let running = sched.acquire(Priority::Human).await.unwrap();
        running.turn_accepted();
        let mut waiting = sched.acquire_for(Priority::Human, ThreadId::from("waiting"));
        assert!(sched.admission().held_by_pressure.is_empty());
        assert!(sched.set_pressure(Level::Critical, true));
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("waiting")]
        );
        assert!(waiting.try_recv().is_err());
        assert!(sched.set_pressure(Level::Ok, false));
        assert!(sched.admission().held_by_pressure.is_empty());
        drop(running);
        assert!(waiting.try_recv().is_ok());
    }

    #[tokio::test]
    async fn a_hold_queues_new_runs_and_releases_them_in_order_when_dropped() {
        let sched = Scheduler::new(None, 2);
        let running = sched
            .acquire(Priority::Human)
            .await
            .expect("first run admitted");
        let hold = sched.hold_new_runs();
        assert!(!sched.admits_new_run(Priority::Human));
        let mut queued = sched.acquire(Priority::Human);
        assert!(
            queued.try_recv().is_err(),
            "a new run waits while admission is held"
        );
        assert_eq!(sched.running(), 1, "running work goes on");
        drop(running);
        assert!(
            queued.try_recv().is_err(),
            "a freed slot does not lift the hold"
        );
        drop(hold);
        assert!(
            queued.try_recv().is_ok(),
            "the queued run starts when the hold drops"
        );
    }

    use super::*;

    #[tokio::test]
    async fn active_run_watch_counts_parked_runs_until_the_permit_ends() {
        let sched = Scheduler::new(Some(1), 1);
        let active = sched.watch_active();
        assert_eq!(*active.borrow(), 0);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        assert_eq!(*active.borrow(), 1);
        let parked = permit.slot().park();
        assert_eq!(sched.running(), 0);
        assert_eq!(*active.borrow(), 1);
        drop(permit);
        assert_eq!(*active.borrow(), 0);
        parked.resume().await;
        assert_eq!(*active.borrow(), 0);
    }

    #[tokio::test]
    async fn grants_up_to_max_then_queues_by_priority() {
        let sched = Scheduler::new(Some(2), 2);
        let a = sched.acquire(Priority::Background).await.unwrap();
        let _b = sched.acquire(Priority::Background).await.unwrap();
        let mut bg = sched.acquire(Priority::Background);
        let mut child = sched.acquire(Priority::Child);
        let mut human = sched.acquire(Priority::Human);
        assert_eq!(sched.running(), 2);
        assert_eq!(sched.waiting(), 3);
        drop(a);
        let human_permit = human.try_recv().expect("human first");
        assert!(child.try_recv().is_err() && bg.try_recv().is_err());
        drop(human_permit);
        let _child_permit = child.try_recv().expect("child next");
        assert!(bg.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_withdrawn_request_leaves_the_queue_and_wakes_the_feed_at_once() {
        let sched = Scheduler::new(None, 1);
        sched.set_level(Level::Critical);
        // G15: the one critical slot is taken, so the next new run waits.
        let _slot = sched
            .acquire(Priority::Human)
            .try_recv()
            .expect("one new run while critical");
        let t = ThreadId::from("t");
        let _held = sched.acquire_for(Priority::Human, t.clone());
        assert_eq!(sched.admission().held_by_pressure, vec![t.clone()]);
        let mut feed = sched.watch();
        feed.borrow_and_update();
        // The receiver is still alive (the actor's wait task is only aborted): without
        // withdraw the waiter stays listed until the next reading.
        sched.withdraw(&t);
        assert!(feed.has_changed().unwrap(), "the status feed wakes");
        let admission = sched.admission();
        assert_eq!(admission.waiting, 0);
        assert!(admission.held_by_pressure.is_empty());
        // Another thread's request is untouched.
        let _other = sched.acquire_for(Priority::Human, ThreadId::from("u"));
        sched.withdraw(&t);
        assert_eq!(sched.admission().waiting, 1);
    }

    #[tokio::test]
    async fn admits_new_run_follows_the_cap_the_level_and_waiters() {
        let sched = Scheduler::new(Some(1), 1);
        assert!(sched.admits_new_run(Priority::Human));
        let first = sched.acquire(Priority::Human).await.unwrap();
        assert!(
            !sched.admits_new_run(Priority::Human),
            "the fixed cap is full"
        );
        drop(first);
        assert!(sched.admits_new_run(Priority::Human));
        sched.set_level(Level::Critical);
        // G15: critical pressure keeps one slot for a new run.
        assert!(
            sched.admits_new_run(Priority::Human),
            "the critical slot is free"
        );
        let held = sched
            .acquire(Priority::Human)
            .try_recv()
            .expect("one new run while critical");
        assert!(
            !sched.admits_new_run(Priority::Human),
            "the critical slot is taken"
        );
        drop(held);
        assert!(sched.admits_new_run(Priority::Background));
        sched.set_level(Level::Elevated);
        assert!(sched.admits_new_run(Priority::Human));
    }

    #[tokio::test]
    async fn critical_pressure_admits_one_new_run_and_never_holds_a_run_taking_its_slot_back() {
        let sched = Scheduler::new(None, 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let parked = permit.slot().park();
        assert_eq!(sched.running(), 0);
        sched.set_level(Level::Critical);
        // G15: the first new run takes the critical slot; the second waits for it.
        let first = sched
            .acquire_for(Priority::Human, ThreadId::from("s"))
            .try_recv()
            .expect("one new run while critical");
        let mut new_run = sched.acquire_for(Priority::Human, ThreadId::from("t"));
        assert!(
            new_run.try_recv().is_err(),
            "a second new run waits while critical"
        );
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("t")]
        );
        // The parked run resumes at once: it is running work.
        tokio::time::timeout(Duration::from_secs(1), parked.resume())
            .await
            .expect("the resumption is not held by pressure");
        assert_eq!(sched.running(), 2);
        assert!(
            new_run.try_recv().is_err(),
            "a resumption is not the critical slot"
        );
        sched.set_level(Level::Elevated);
        let _second = new_run.try_recv().expect("elevated admits");
        assert_eq!(sched.running(), 3);
        assert!(sched.admission().held_by_pressure.is_empty());
        drop(first);
        drop(permit);
    }

    #[tokio::test]
    async fn critical_pressure_admits_one_new_run_at_a_time() {
        let sched = Scheduler::new(None, 1);
        sched.set_level(Level::Critical);
        let first = sched
            .acquire_for(Priority::Human, ThreadId::from("a"))
            .try_recv()
            .expect("nothing running: one new run is admitted");
        let mut second = sched.acquire_for(Priority::Human, ThreadId::from("b"));
        let mut third = sched.acquire_for(Priority::Human, ThreadId::from("c"));
        assert!(second.try_recv().is_err() && third.try_recv().is_err());
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("b"), ThreadId::from("c")],
            "the waiting threads are named"
        );
        // The slot holder's turn is accepted (v1: its start effect settles): the next waiter
        // takes the slot while the first keeps running, the one after still waits.
        first.turn_accepted();
        let second = second
            .try_recv()
            .expect("admitted when the first's turn is accepted");
        assert!(third.try_recv().is_err());
        assert_eq!(sched.running(), 2, "the first run keeps its run slot");
        // A second acceptance of the same run frees nothing more, and the first run ending
        // does not free the slot the second holds.
        first.turn_accepted();
        drop(first);
        assert!(third.try_recv().is_err());
        assert_eq!(sched.running(), 1);
        // Pressure drops: everything waiting is admitted.
        sched.set_level(Level::Ok);
        let _third = third.try_recv().expect("admitted when pressure drops");
        assert_eq!(sched.running(), 2);
        drop(second);
    }

    #[tokio::test]
    async fn a_start_that_ends_before_its_turn_is_accepted_frees_the_critical_slot() {
        // Declined, refused, failed, stopped or fenced: the actor drops the permit.
        let sched = Scheduler::new(None, 1);
        sched.set_level(Level::Critical);
        let first = sched
            .acquire_for(Priority::Human, ThreadId::from("a"))
            .try_recv()
            .expect("one new run while critical");
        let mut second = sched.acquire_for(Priority::Human, ThreadId::from("b"));
        assert!(second.try_recv().is_err());
        drop(first);
        let second = second.try_recv().expect("the slot is free again");
        assert_eq!(sched.running(), 1);
        // An accepted turn's later end does not release the critical slot a second time.
        second.turn_accepted();
        let third = sched
            .acquire_for(Priority::Human, ThreadId::from("c"))
            .try_recv()
            .expect("the slot is free after the acceptance");
        let mut fourth = sched.acquire_for(Priority::Human, ThreadId::from("d"));
        drop(second);
        assert!(fourth.try_recv().is_err(), "the third still starts");
        drop(third);
        let _fourth = fourth.try_recv().expect("then the fourth");
    }

    #[tokio::test]
    async fn the_slot_an_accepted_turn_frees_goes_to_a_waiting_person_before_a_child() {
        let sched = Scheduler::new(None, 1);
        sched.set_level(Level::Critical);
        let holder = sched
            .acquire_for(Priority::Human, ThreadId::from("holder"))
            .try_recv()
            .expect("one new run while critical");
        let mut child = sched.acquire_for(Priority::Child, ThreadId::from("child"));
        let mut person = sched.acquire_for(Priority::Human, ThreadId::from("person"));
        assert!(child.try_recv().is_err() && person.try_recv().is_err());
        holder.turn_accepted();
        let person_run = person.try_recv().expect("the waiting person goes first");
        assert!(
            child.try_recv().is_err(),
            "the child waits behind the person"
        );
        person_run.turn_accepted();
        let _child = child.try_recv().expect("then the child");
        assert_eq!(sched.running(), 3);
        drop(holder);
    }

    #[tokio::test]
    async fn runs_already_running_do_not_hold_the_critical_slot() {
        // v1 counted only starts against its critical start lane, never turns already running.
        let sched = Scheduler::new(None, 1);
        let a = sched.acquire(Priority::Background).await.unwrap();
        let b = sched.acquire(Priority::Child).await.unwrap();
        a.turn_accepted();
        b.turn_accepted();
        sched.set_level(Level::Critical);
        let _person = sched
            .acquire_for(Priority::Human, ThreadId::from("p"))
            .try_recv()
            .expect("a person's run starts beside work already running");
        assert_eq!(sched.running(), 3);
        let mut next = sched.acquire_for(Priority::Human, ThreadId::from("q"));
        assert!(next.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_start_admitted_before_the_host_turned_critical_still_holds_the_slot() {
        // v1 EffectExecutionFences.ts:109-113 @916b5ccc1b2: under the reduced (critical) start
        // capacity every executing start counts, whenever it was claimed.
        let sched = Scheduler::new(None, 1);
        let early = sched
            .acquire_for(Priority::Human, ThreadId::from("early"))
            .try_recv()
            .expect("not critical: admitted");
        sched.set_level(Level::Critical);
        let mut next = sched.acquire_for(Priority::Human, ThreadId::from("next"));
        assert!(
            next.try_recv().is_err(),
            "the earlier start is still starting"
        );
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("next")]
        );
        early.turn_accepted();
        let _next = next
            .try_recv()
            .expect("admitted once the early turn is accepted");
        assert_eq!(sched.running(), 2);
    }

    #[tokio::test]
    async fn a_child_or_background_run_never_takes_the_critical_slot_ahead_of_a_waiting_person() {
        let sched = Scheduler::new(None, 1);
        sched.set_level(Level::Critical);
        let holder = sched
            .acquire(Priority::Human)
            .try_recv()
            .expect("one new run while critical");
        let mut background = sched.acquire_for(Priority::Background, ThreadId::from("bg"));
        let mut child = sched.acquire_for(Priority::Child, ThreadId::from("child"));
        // A child that has waited long enough to age past a person's class.
        let (aged_tx, mut aged) = oneshot::channel();
        sched.state.lock().unwrap().waiters.push(Waiter {
            priority: Priority::Child,
            since: Instant::now() - Duration::from_secs(31),
            tx: aged_tx,
            resume: false,
            thread: Some(ThreadId::from("aged")),
        });
        let mut person = sched.acquire_for(Priority::Human, ThreadId::from("person"));
        drop(holder);
        let person_run = person.try_recv().expect("the waiting person goes first");
        assert!(aged.try_recv().is_err() && child.try_recv().is_err());
        assert!(background.try_recv().is_err());
        // With no person waiting, a child may take the slot (v1: any start took its lane).
        drop(person_run);
        let aged_run = aged.try_recv().expect("the oldest child next");
        assert!(child.try_recv().is_err() && background.try_recv().is_err());
        drop(aged_run);
        let _child = child.try_recv().expect("then the child");
        assert!(background.try_recv().is_err());
    }

    #[tokio::test]
    async fn parking_lends_the_critical_slot_to_the_child() {
        let sched = Scheduler::new(None, 1);
        sched.set_level(Level::Critical);
        let parent = sched
            .acquire(Priority::Human)
            .try_recv()
            .expect("one new run while critical");
        let parked = parent.slot().park();
        let child = tokio::time::timeout(Duration::from_secs(1), sched.acquire(Priority::Child))
            .await
            .expect("the parked parent lends the critical slot")
            .unwrap();
        // The parent takes its slot back as running work, beside the child's critical slot.
        tokio::time::timeout(Duration::from_secs(1), parked.resume())
            .await
            .expect("not held by pressure");
        assert_eq!(sched.running(), 2);
        let mut next = sched.acquire(Priority::Human);
        assert!(
            next.try_recv().is_err(),
            "the child holds the critical slot"
        );
        drop(child);
        let _next = next.try_recv().expect("free again when the child ends");
        drop(parent);
    }

    #[tokio::test]
    async fn dropped_waiter_passes_the_slot_on() {
        let sched = Scheduler::new(Some(1), 1);
        let a = sched.acquire(Priority::Human).await.unwrap();
        let gone = sched.acquire(Priority::Human);
        let mut next = sched.acquire(Priority::Background);
        drop(gone);
        drop(a);
        let _permit = next.try_recv().expect("slot passed on");
        assert_eq!(sched.running(), 1);
    }

    #[tokio::test]
    async fn parking_is_owned_by_the_run_and_counts_once() {
        let sched = Scheduler::new(Some(1), 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let slot = permit.slot();
        // Two waits of the same run park it once.
        let a = slot.park();
        let b = slot.park();
        assert_eq!(sched.running(), 0);
        let child = sched.acquire(Priority::Child).await.unwrap();
        assert_eq!(sched.running(), 1);
        // The first wait to finish takes the slot back before it returns, even though the
        // other wait is still parked: it waits for capacity, the child holds the only slot.
        let resume_a = tokio::spawn(a.resume());
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!resume_a.is_finished());
        drop(child);
        resume_a.await.unwrap();
        assert_eq!(sched.running(), 1);
        // The second wait finishing finds the slot held and changes nothing.
        b.resume().await;
        assert_eq!(sched.running(), 1);
        // A new wait while the run holds the slot and no other wait is parked lends it again.
        let c = slot.park();
        assert_eq!(sched.running(), 0);
        c.resume().await;
        assert_eq!(sched.running(), 1);
        // Finishing the run releases exactly once.
        drop(permit);
        assert_eq!(sched.running(), 0);
    }

    #[tokio::test]
    async fn a_wait_started_after_a_resume_lends_the_slot_again() {
        // park a, park b, resume a (takes the slot back), park c: the run is blocked on b and c,
        // so its slot must be free for a child.
        let sched = Scheduler::new(Some(1), 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let slot = permit.slot();
        let a = slot.park();
        let b = slot.park();
        a.resume().await;
        assert_eq!(sched.running(), 1);
        let c = slot.park();
        assert_eq!(sched.running(), 0, "the new wait lends the slot");
        let child = tokio::time::timeout(Duration::from_secs(1), sched.acquire(Priority::Child))
            .await
            .expect("a child gets the slot")
            .unwrap();
        drop(child);
        b.resume().await;
        c.resume().await;
        assert_eq!(sched.running(), 1);
        drop(permit);
        assert_eq!(sched.running(), 0);
    }

    #[tokio::test]
    async fn concurrent_resumptions_of_one_run_share_one_acquisition() {
        // Two runs, one slot each, both parked with two waits; two children take the slots.
        let sched = Scheduler::new(Some(2), 1);
        let p1 = sched.acquire(Priority::Human).await.unwrap();
        let p2 = sched.acquire(Priority::Human).await.unwrap();
        let (w1a, w1b) = (p1.slot().park(), p1.slot().park());
        let (w2a, w2b) = (p2.slot().park(), p2.slot().park());
        let c1 = sched.acquire(Priority::Child).await.unwrap();
        let c2 = sched.acquire(Priority::Child).await.unwrap();
        assert_eq!(sched.running(), 2);
        // All four resumptions start at once; only one acquisition per run may queue.
        let resumes: Vec<_> = [w1a, w1b, w2a, w2b]
            .into_iter()
            .map(|w| tokio::spawn(w.resume()))
            .collect();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(sched.waiting(), 2, "one queued acquisition per run");
        drop(c1);
        drop(c2);
        for r in resumes {
            tokio::time::timeout(Duration::from_secs(2), r)
                .await
                .expect("no deadlock")
                .unwrap();
        }
        assert_eq!(sched.running(), 2);
        drop(p1);
        drop(p2);
        assert_eq!(sched.running(), 0);
    }

    #[tokio::test]
    async fn a_run_finishing_while_parked_does_not_release_twice() {
        let sched = Scheduler::new(Some(2), 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let parked = permit.slot().park();
        assert_eq!(sched.running(), 0);
        drop(permit);
        parked.resume().await;
        assert_eq!(sched.running(), 0);
    }

    #[tokio::test]
    async fn a_cancelled_reacquisition_leaves_no_resumption_waiting() {
        // The run is parked by two waits; a child holds the only slot. The first resumption
        // starts acquiring and is cancelled (its MCP call dropped) while the child still runs.
        let sched = Scheduler::new(Some(1), 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let (a, b) = (permit.slot().park(), permit.slot().park());
        let child = sched.acquire(Priority::Child).await.unwrap();
        let cancelled = tokio::spawn(a.resume());
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!cancelled.is_finished());
        cancelled.abort();
        let _ = cancelled.await;
        // The other resumption still gets the run its slot once the child ends.
        let resume_b = tokio::spawn(b.resume());
        drop(child);
        tokio::time::timeout(Duration::from_secs(2), resume_b)
            .await
            .expect("the second resumption is not left waiting")
            .unwrap();
        assert_eq!(sched.running(), 1);
        drop(permit);
        assert_eq!(sched.running(), 0);
    }

    /// Poll a future once with the calling task's waker.
    async fn poll_once<F: std::future::Future + Unpin>(f: &mut F) -> std::task::Poll<F::Output> {
        std::future::poll_fn(|cx| std::task::Poll::Ready(std::pin::Pin::new(&mut *f).poll(cx)))
            .await
    }

    #[tokio::test]
    async fn a_cancelled_reacquisition_wakes_a_waiting_resumption_when_the_run_ends_first() {
        // The run is parked by two waits; a child holds the only slot. Resumption a starts
        // acquiring, b waits on a's acquisition, then a's call is dropped. The run and the child
        // end before the background task a's cancellation spawned is first polled (this test
        // never yields until then), so that task sees the run finished and returns: b must
        // already have been woken by the cancellation itself.
        let sched = Scheduler::new(Some(1), 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let (a, b) = (permit.slot().park(), permit.slot().park());
        let child = sched.acquire(Priority::Child).await.unwrap();
        let mut resume_a = Box::pin(a.resume());
        assert!(poll_once(&mut resume_a).await.is_pending(), "a queues");
        assert_eq!(sched.waiting(), 1);
        let mut resume_b = Box::pin(b.resume());
        assert!(poll_once(&mut resume_b).await.is_pending(), "b waits on a");
        assert_eq!(sched.waiting(), 1, "b shares a's acquisition");
        drop(resume_a);
        drop(permit);
        drop(child);
        assert_eq!(sched.running(), 0);
        // Hang guard only: b returns at its next poll.
        tokio::time::timeout(Duration::from_secs(2), resume_b)
            .await
            .expect("the waiting resumption returns once the run has ended");
        assert_eq!(sched.running(), 0);
    }

    #[test]
    fn aging_moves_waiters_up() {
        let now = Instant::now();
        let (tx, _rx) = oneshot::channel();
        let old = Waiter {
            priority: Priority::Background,
            since: now - Duration::from_secs(31),
            tx,
            resume: false,
            thread: None,
        };
        assert_eq!(effective(&old, now), Priority::Human as i32);
    }
}
