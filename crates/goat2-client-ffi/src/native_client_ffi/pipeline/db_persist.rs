//! The lazy single-thread SQLite persistence worker behind [`super::DbPersistWorker`]: coalesced
//! conversation baseline writes, dirty shell card flushes, and its bounded idle wait and shutdown.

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
                    flush_dirty_cards: false,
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
        if let Ok(handle) = std::thread::Builder::new()
            .name("goat-db-writer".into())
            .spawn(move || db_persist_worker_loop(shared, weak))
        {
            *guard = Some(handle);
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

    /// Execute a synchronous baseline write serialized against offloaded writes for the same scope,
    /// discarding any older queued offloaded baseline and rejecting stale sequences.
    pub(crate) fn write_conversation_baseline_sync(
        &self,
        inner: &MegazordInner,
        scope: String,
        conv_gen: u64,
        seq: u64,
        payload: Vec<u8>,
    ) {
        let _serial = inner
            .conv_write_serial
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.committed_seq(&scope)
                .is_some_and(|committed| seq < committed)
            {
                return;
            }
            if let Some((_, pending_gen, pending_seq, _)) = q.baselines.get(&scope) {
                if *pending_gen > conv_gen || (*pending_gen == conv_gen && *pending_seq > seq) {
                    return;
                }
                q.baselines.remove(&scope);
            }
        }
        if !inner.cache_writes_enabled.load(Ordering::Acquire) {
            return;
        }
        if inner
            .conversation_cache
            .write(
                conv_gen,
                CacheWriteClass::Optional,
                CacheWriteOp::ReplaceBaseline {
                    scope: scope.clone(),
                    seq,
                    payload,
                },
            )
            .is_ok()
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.record_committed_seq(&scope, seq);
        }
    }

    pub(crate) fn enqueue_flush_dirty_cards(&self, inner_weak: &Weak<MegazordInner>) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.shutdown {
                return;
            }
            q.flush_dirty_cards = true;
            self.shared.work_cv.notify_one();
        }
        self.ensure_started(inner_weak);
    }

    /// Non-blockingly discard queued optional baselines and dirty card signals before signaling pools.
    pub(crate) fn clear_queued(&self) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.baselines.clear();
        q.flush_dirty_cards = false;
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

    pub(crate) fn shutdown(&self) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.shutdown = true;
            q.baselines.clear();
            q.flush_dirty_cards = false;
            self.shared.work_cv.notify_all();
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
                if q.flush_dirty_cards {
                    q.flush_dirty_cards = false;
                    q.in_flight = true;
                    break Some(None);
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
                    break Some(Some((oldest_scope, submitted_gen, seq, payload)));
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
            match next_job {
                Some(None) => {
                    let _ = inner.flush_dirty_shell_cards_sync();
                }
                Some(Some((scope, submitted_gen, seq, payload))) => {
                    let _serial = inner
                        .conv_write_serial
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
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
                }
                None => {}
            }
        }));

        let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.in_flight = false;
        shared.idle_cv.notify_all();
    }
}
