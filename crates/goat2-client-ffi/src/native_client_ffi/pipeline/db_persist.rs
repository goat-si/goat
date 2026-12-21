//! The lazy single-thread SQLite persistence worker behind [`super::DbPersistWorker`]: coalesced
//! always-async conversation baseline writes, bounded idle wait, and clean shutdown.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Instant;

use crate::cache::{CacheWriteClass, CacheWriteOp};

use super::{
    DbPersistQueue, DbPersistShared, DbPersistWorker, MAX_PENDING_DB_BASELINES, MegazordInner,
};

impl DbPersistWorker {
    pub(super) fn new() -> Self {
        Self {
            shared: Arc::new(DbPersistShared {
                queue: Mutex::new(DbPersistQueue {
                    baselines: BTreeMap::new(),
                    committed_seqs: BTreeMap::new(),
                    touch_seq: 0,
                    in_flight: false,
                    shutdown: false,
                }),
                work_cv: Condvar::new(),
                idle_cv: Condvar::new(),
            }),
            thread: Mutex::new(None),
        }
    }

    fn ensure_started(&self, inner_weak: &Weak<MegazordInner>) {
        let mut guard = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let weak = Weak::clone(inner_weak);
        match std::thread::Builder::new()
            .name("goat-db-writer".into())
            .spawn(move || db_persist_worker_loop(shared, weak))
        {
            Ok(handle) => {
                *guard = Some(handle);
            }
            Err(_) => {
                // R1 P2-4: Never leave orphaned baselines behind if OS thread spawn fails so
                // `wait_drained_until_while` does not stall until `flush_deadline`.
                let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                q.baselines.clear();
                self.shared.idle_cv.notify_all();
            }
        }
    }

    pub(crate) fn enqueue_conversation_baseline(
        &self,
        inner_weak: &Weak<MegazordInner>,
        scope: String,
        submitted_gen: u64,
        seq: u64,
        payload: Vec<u8>,
    ) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.shutdown {
                return;
            }
            if q.committed_seq(&scope)
                .is_some_and(|committed| seq < committed)
            {
                return;
            }
            if let Some((_, existing_gen, existing_seq, _)) = q.baselines.get(&scope)
                && (*existing_gen > submitted_gen
                    || (*existing_gen == submitted_gen && *existing_seq > seq))
            {
                return;
            }
            if !q.baselines.contains_key(&scope)
                && q.baselines.len() >= MAX_PENDING_DB_BASELINES
                && let Some(oldest) = q
                    .baselines
                    .iter()
                    .min_by_key(|(_, (t, _, _, _))| *t)
                    .map(|(k, _)| k.clone())
            {
                q.baselines.remove(&oldest);
            }
            let touch = q.next_touch();
            q.baselines
                .insert(scope, (touch, submitted_gen, seq, payload));
            self.shared.work_cv.notify_one();
        }
        self.ensure_started(inner_weak);
    }

    /// Wake any thread blocked in [`Self::wait_drained_until_while`] after a lifecycle transition.
    pub(crate) fn notify_lifecycle_changed(&self) {
        let _q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.idle_cv.notify_all();
    }

    /// Wait until all currently queued baselines (and any in-flight baseline write) complete,
    /// bounded strictly by `deadline` and aborted immediately if `keep_waiting` returns `false`
    /// (e.g. a concurrent lifecycle epoch bump) or shutdown begins.
    pub(crate) fn wait_drained_until_while(
        &self,
        deadline: Instant,
        mut keep_waiting: impl FnMut() -> bool,
    ) -> bool {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        while !q.shutdown && (!q.baselines.is_empty() || q.in_flight) && keep_waiting() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (next_q, wait_res) = self
                .shared
                .idle_cv
                .wait_timeout(q, remaining)
                .unwrap_or_else(|e| e.into_inner());
            q = next_q;
            if wait_res.timed_out() {
                return q.baselines.is_empty() && !q.in_flight;
            }
        }
        q.baselines.is_empty() && !q.in_flight
    }

    /// Non-blockingly discard queued optional baselines before signaling pools.
    pub(crate) fn clear_queued(&self) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.baselines.clear();
        self.shared.idle_cv.notify_all();
    }

    /// Wait until any in-flight DB worker op finishes, bounded by a shared absolute `deadline`.
    pub(crate) fn wait_idle_until(&self, deadline: Instant) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        while q.in_flight {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (next_q, wait_res) = self
                .shared
                .idle_cv
                .wait_timeout(q, remaining)
                .unwrap_or_else(|e| e.into_inner());
            q = next_q;
            if wait_res.timed_out() {
                break;
            }
        }
    }

    /// Phase 1 of shutdown (non-blocking): mark the worker shut down and discard queued optional
    /// baselines BEFORE `conversation_cache.shutdown()` interrupts any in-flight SQLite tx (`P2-2`).
    pub(crate) fn begin_shutdown(&self) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.shutdown = true;
        q.baselines.clear();
        self.shared.work_cv.notify_all();
        self.shared.idle_cv.notify_all();
    }

    /// Phase 2 of shutdown: join the worker thread only when it has been signalled to shut down
    /// and is idle, never stalling unboundedly behind an external SQLite lock (`P2-2`).
    pub(crate) fn join_if_idle(&self) {
        let idle_and_shutting_down = {
            let q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.shutdown && !q.in_flight
        };
        if !idle_and_shutting_down {
            return;
        }
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = handle
            && h.thread().id() != std::thread::current().id()
        {
            let _ = h.join();
        }
    }
}

fn db_persist_worker_loop(shared: Arc<DbPersistShared>, inner_weak: Weak<MegazordInner>) {
    loop {
        let next_job = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(oldest_scope) = q
                    .baselines
                    .iter()
                    .min_by_key(|(_, (t, _, _, _))| *t)
                    .map(|(k, _)| k.clone())
                    && let Some((_, submitted_gen, seq, payload)) =
                        q.baselines.remove(&oldest_scope)
                {
                    q.in_flight = true;
                    break (oldest_scope, submitted_gen, seq, payload);
                }
                q = shared.work_cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };

        let Some(inner) = inner_weak.upgrade() else {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.in_flight = false;
            shared.idle_cv.notify_all();
            return;
        };

        let _ = catch_unwind(AssertUnwindSafe(|| {
            if !inner.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            let (scope, submitted_gen, seq, payload) = next_job;
            let stale = {
                let q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                q.committed_seq(&scope)
                    .is_some_and(|committed| seq < committed)
            };
            if stale
                || !inner.cache_writes_enabled.load(Ordering::Acquire)
                || inner.conversation_cache.generation() != submitted_gen
            {
                return;
            }
            if inner
                .conversation_cache
                .write(
                    submitted_gen,
                    CacheWriteClass::Optional,
                    CacheWriteOp::ReplaceBaseline {
                        scope: scope.clone(),
                        seq,
                        payload,
                    },
                )
                .is_ok()
            {
                let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                q.record_committed_seq(&scope, seq);
            }
        }));

        let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.in_flight = false;
        shared.idle_cv.notify_all();
    }
}
