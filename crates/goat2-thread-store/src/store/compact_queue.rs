//! Compactions off the append path. An append that passes the compaction threshold still decides
//! the plan under its thread lock ([Store::compaction_plan]), then hands it to this queue instead
//! of compressing and rewriting the hot file on the caller's thread: up to 64 MiB of zstd, a
//! rewrite and a full sync, which used to stall whatever async worker thread called `append`.
//! One worker thread per store ([Store::start_background_compaction]) runs the plans one at a
//! time in the order they were made. A thread has at most one plan queued or running
//! ([Slot::compacting] refuses a second one), so the queue holds at most one entry per thread.
//! A store without a worker (tools, tests) compacts inline as before.
//!
//! A queued plan that has not started is taken back by anything that would otherwise wait for it
//! (a delete, a held read, a recovery check): the thread keeps its hot file as it is, and its
//! next checkpoint plans again.

use std::collections::VecDeque;
use std::sync::{Condvar, Weak};

use super::*;

#[derive(Default)]
pub(super) struct CompactQueue {
    state: Mutex<QueueState>,
    /// Signalled when a plan is queued or taken back, when the worker finishes one, and when the
    /// store drops.
    changed: Condvar,
}

#[derive(Default)]
struct QueueState {
    /// A worker was started: appends queue their plans.
    started: bool,
    /// The store is dropping: the worker ends and queued plans are dropped unrun (nothing was
    /// written for them).
    stopping: bool,
    /// Threads in the order their plans were made.
    order: VecDeque<ThreadId>,
    plans: HashMap<ThreadId, (Arc<Mutex<Slot>>, CompactionPlan)>,
    /// The thread whose plan the worker is running.
    running: Option<ThreadId>,
}

impl CompactQueue {
    fn state(&self) -> MutexGuard<'_, QueueState> {
        lock(&self.state)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, QueueState>) -> MutexGuard<'a, QueueState> {
        self.changed
            .wait(guard)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Ends the worker (the store is dropping).
    pub(super) fn stop(&self) {
        self.state().stopping = true;
        self.changed.notify_all();
    }
}

impl Store {
    /// Run compactions planned by appends on a dedicated worker thread from now on, so an append
    /// never compresses or rewrites a log on the caller's thread. The worker holds only a weak
    /// reference between plans, so dropping the store ends it. False when a worker was already
    /// started for this store (or its thread could not be spawned: appends then keep compacting
    /// inline).
    pub fn start_background_compaction(self: &Arc<Self>) -> bool {
        // Held until the worker is running: no append queues a plan for a worker that never
        // started (the spawned thread waits for this lock before it looks at the queue).
        let mut state = self.compact_queue.state();
        if state.started || state.stopping {
            return false;
        }
        let queue = self.compact_queue.clone();
        let store = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("goat2-compactor".into())
            .spawn(move || run_worker(&queue, &store));
        state.started = spawned.is_ok();
        state.started
    }

    /// Stop the compaction worker for good (host shutdown): queued plans are dropped unrun
    /// (nothing was written for them) and a running one is waited for, up to `wait`, so the
    /// worker holds no reference to the store afterwards and the data folder's lock goes with the
    /// last handle. Appends compact inline from now on. Blocking: call it off the async runtime.
    /// False when the running compaction did not end within `wait`.
    pub fn stop_background_compaction(&self, wait: std::time::Duration) -> bool {
        let dropped: Vec<(Arc<Mutex<Slot>>, CompactionPlan)> = {
            let mut state = self.compact_queue.state();
            state.stopping = true;
            state.order.clear();
            state.plans.drain().map(|(_, job)| job).collect()
        };
        self.compact_queue.changed.notify_all();
        for (entry, plan) in dropped {
            let mut slot = lock(&entry);
            slot.compacting = false;
            if slot.last_checkpoint.is_none() {
                slot.last_checkpoint = Some((plan.cut_seq, plan.cut));
            }
        }
        let deadline = std::time::Instant::now() + wait;
        let mut state = self.compact_queue.state();
        while state.running.is_some() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self
                .compact_queue
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        true
    }

    /// Blocks until no compaction is queued or running (tests, and callers that read segment
    /// files directly). After a stop, queued plans are gone but a running one is still waited for.
    pub fn wait_for_compactions(&self) {
        let mut state = self.compact_queue.state();
        while state.running.is_some() || (!state.stopping && !state.order.is_empty()) {
            state = self.compact_queue.wait(state);
        }
    }

    /// Queue a plan for the worker, or run it here when no worker was started. Called without the
    /// thread lock, right after the append that planned it.
    pub(super) fn schedule_compaction(
        &self,
        id: &ThreadId,
        entry: &Arc<Mutex<Slot>>,
        plan: CompactionPlan,
    ) {
        let mut state = self.compact_queue.state();
        if !state.started || state.stopping {
            drop(state);
            return self.compact(entry, plan);
        }
        if state
            .plans
            .insert(id.clone(), (entry.clone(), plan))
            .is_none()
        {
            state.order.push_back(id.clone());
        }
        drop(state);
        self.compact_queue.changed.notify_all();
    }

    /// Take back the queued, not yet started compaction of the thread whose lock the caller holds,
    /// so the caller need not wait for the worker to reach it. A running compaction is left alone.
    pub(super) fn take_back_queued_compaction(&self, slot: &mut Slot) {
        if !slot.compacting {
            return;
        }
        let taken = {
            let mut state = self.compact_queue.state();
            let taken = state.plans.remove(&slot.id);
            if taken.is_some() {
                state.order.retain(|queued| queued != &slot.id);
            }
            taken
        };
        let Some((_, plan)) = taken else {
            return;
        };
        slot.compacting = false;
        // Nothing was written for the plan: its cut is still a checkpoint of this hot file.
        if slot.last_checkpoint.is_none() {
            slot.last_checkpoint = Some((plan.cut_seq, plan.cut));
        }
        self.compact_queue.changed.notify_all();
    }
}

fn run_worker(queue: &CompactQueue, store: &Weak<Store>) {
    loop {
        let (entry, plan) = {
            let mut state = queue.state();
            loop {
                if state.stopping {
                    return;
                }
                if let Some(id) = state.order.pop_front() {
                    if let Some(job) = state.plans.remove(&id) {
                        state.running = Some(id);
                        break job;
                    }
                    continue;
                }
                state = queue.wait(state);
            }
        };
        let Some(store) = store.upgrade() else {
            return;
        };
        let compacted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.compact(&entry, plan);
        }));
        if compacted.is_err() {
            // Never leave the thread marked as compacting (deletes and held reads wait on it). The
            // panic may have come between the segment rename and the swap: like a failed swap,
            // the thread is poisoned until a reopen reconciles its folder.
            let mut slot = lock(&entry);
            slot.compacting = false;
            if matches!(slot.health, Health::Ready) {
                slot.health = Health::Poisoned("compaction panicked".into());
                slot.swap_uncertain = true;
                store.drop_writer(&mut slot);
            }
        }
        // This may be the last strong reference: the store then drops here and stops the queue.
        drop(store);
        queue.state().running = None;
        queue.changed.notify_all();
    }
}

pub(super) fn queued(store: &Store) -> usize {
    store.compact_queue.state().plans.len()
}
