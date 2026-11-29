//! Run admission with a priority queue, and the cap on concurrent process starts (2).
//!
//! New runs are admitted while the host is not under critical pressure (owner decision
//! 2026-11-29, PRD decisions.md: no fixed run cap, dynamic admission from v1's host pressure,
//! never kill running work). A fixed cap applies only when one is set (GOAT2_MAX_RUNS, tests).
//! A run taking its slot back after a child wait is running work: it skips the pressure check.
//!
//! Waiting order (PRD runtime.md "줄과 상한"): human input first, child results next, background
//! last; a waiter moves up one class after 15 s and two after 30 s, so nothing starves.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::ThreadId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

use crate::pressure::Level;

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
    /// The host's pressure level; new runs wait while it is critical.
    level: Level,
}

pub struct Scheduler {
    /// A fixed cap on runs at once; None = admission by pressure alone.
    max_runs: Option<usize>,
    state: Mutex<State>,
    starts: Arc<Semaphore>,
    /// Bumped whenever running, waiting or the level changes (for the host status feed).
    changes: tokio::sync::watch::Sender<u64>,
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
    /// Waits currently parking this slot.
    parks: usize,
    finished: bool,
    /// One resumption is acquiring the slot back; the others wait for it.
    reacquiring: bool,
}

impl RunPermit {
    fn new(sched: &Arc<Scheduler>) -> Self {
        Self {
            slot: Arc::new(RunSlot {
                sched: sched.clone(),
                st: Mutex::new(SlotState {
                    holding: true,
                    parks: 0,
                    finished: false,
                    reacquiring: false,
                }),
                reacquired: tokio::sync::Notify::new(),
            }),
        }
    }

    pub fn slot(&self) -> Arc<RunSlot> {
        self.slot.clone()
    }

    /// Hand this permit's count over (the caller now accounts for it) without releasing.
    fn disown(self) {
        let mut st = self.slot.st.lock().expect("slot");
        st.holding = false;
        st.finished = true;
    }
}

impl RunSlot {
    fn finish(&self) {
        let release = {
            let mut st = self.st.lock().expect("slot");
            st.finished = true;
            std::mem::take(&mut st.holding)
        };
        if release {
            self.sched.release();
        }
    }

    /// A run blocked on a child (`thread.wait`, `thread.start {mode: wait}`) lends its slot while
    /// it waits. Without this, four parents waiting on children hold every slot and the children
    /// never start.
    pub fn park(self: &Arc<Self>) -> Parked {
        let release = {
            let mut st = self.st.lock().expect("slot");
            if st.finished {
                false
            } else {
                st.parks += 1;
                // Any wait that starts while the run holds its slot lends it: the run is
                // blocked on a child again, also when an earlier wait is still parked and a
                // resumed one already took the slot back.
                std::mem::take(&mut st.holding)
            }
        };
        if release {
            self.sched.release();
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
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(slot.reacquire());
            }
            Err(_) => slot.reacquired.notify_waiters(),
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
            }),
            starts: Arc::new(Semaphore::new(max_starts)),
            changes: tokio::sync::watch::channel(0).0,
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

    fn admissible(&self, state: &State, resume: bool) -> bool {
        self.max_runs.is_none_or(|max| state.running < max)
            && (resume || state.level != Level::Critical)
    }

    fn enqueue(
        self: &Arc<Self>,
        priority: Priority,
        resume: bool,
        thread: Option<ThreadId>,
    ) -> oneshot::Receiver<RunPermit> {
        let (tx, rx) = oneshot::channel();
        let mut state = self.state.lock().expect("sched");
        // A waiter whose receiver is gone (a stopped thread) never holds up a live one.
        state.waiters.retain(|w| !w.tx.is_closed());
        // Granted at once only when nobody admissible is waiting ahead of it.
        let ahead = state
            .waiters
            .iter()
            .any(|w| self.admissible(&state, w.resume));
        if self.admissible(&state, resume) && !ahead {
            state.running += 1;
            drop(state);
            self.changed();
            // A receiver dropped before the send gets the permit back here; its drop releases.
            let _ = tx.send(RunPermit::new(self));
        } else {
            state.waiters.push(Waiter {
                priority,
                since: Instant::now(),
                tx,
                resume,
                thread,
            });
            drop(state);
            self.changed();
        }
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

    pub fn admission(&self) -> Admission {
        let state = self.state.lock().expect("sched");
        let mut held: Vec<&Waiter> = state
            .waiters
            .iter()
            .filter(|w| !w.resume && w.thread.is_some() && !w.tx.is_closed())
            .filter(|_| state.level == Level::Critical)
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

    /// Would a new run get its slot right now (a fixed cap with room, the host not critical,
    /// nobody admissible waiting ahead)? A snapshot: the answer can change a moment later.
    pub fn admits_new_run(&self) -> bool {
        let state = self.state.lock().expect("sched");
        self.admissible(&state, false)
            && !state
                .waiters
                .iter()
                .any(|w| !w.tx.is_closed() && self.admissible(&state, w.resume))
    }

    /// Wakes when admission changes.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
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
        // Nothing to admit: whether a waiter is admissible depends only on running and the
        // level, which a withdrawal does not change.
        self.changed();
    }

    fn release(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().expect("sched");
            state.running = state.running.saturating_sub(1);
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
                .filter(|(_, w)| self.admissible(state, w.resume))
                .min_by_key(|(_, w)| (effective(w, now), w.since))
                .map(|(i, _)| i)
            else {
                return;
            };
            let waiter = state.waiters.remove(best);
            state.running += 1;
            if let Err(permit) = waiter.tx.send(RunPermit::new(self)) {
                // The waiter went away: undo without re-entering release.
                permit.disown();
                state.running -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(sched.admits_new_run());
        let first = sched.acquire(Priority::Human).await.unwrap();
        assert!(!sched.admits_new_run(), "the fixed cap is full");
        drop(first);
        assert!(sched.admits_new_run());
        sched.set_level(Level::Critical);
        assert!(!sched.admits_new_run(), "critical pressure");
        sched.set_level(Level::Elevated);
        assert!(sched.admits_new_run());
    }

    #[tokio::test]
    async fn critical_pressure_holds_new_runs_but_not_a_run_taking_its_slot_back() {
        let sched = Scheduler::new(None, 1);
        let permit = sched.acquire(Priority::Human).await.unwrap();
        let parked = permit.slot().park();
        assert_eq!(sched.running(), 0);
        sched.set_level(Level::Critical);
        let mut new_run = sched.acquire_for(Priority::Human, ThreadId::from("t"));
        assert!(
            new_run.try_recv().is_err(),
            "a new run waits while critical"
        );
        assert_eq!(
            sched.admission().held_by_pressure,
            vec![ThreadId::from("t")]
        );
        // The parked run resumes at once: it is running work.
        tokio::time::timeout(Duration::from_secs(1), parked.resume())
            .await
            .expect("the resumption is not held by pressure");
        assert_eq!(sched.running(), 1);
        sched.set_level(Level::Elevated);
        let _second = new_run.try_recv().expect("elevated admits");
        assert_eq!(sched.running(), 2);
        assert!(sched.admission().held_by_pressure.is_empty());
        drop(permit);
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
