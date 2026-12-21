//! Ordered FIFO serializer and lazy single-thread worker for `shell-store.sqlite` pipeline
//! mutations (`apply_shell_persist_actions` and `flush_dirty_shell_cards`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use goat2_client_cache::shell_cards::MAX_SHELL_CARD_BATCH_OPS;

use crate::cache_shell_ffi::types::FfiShellCard;

const MAX_PENDING_SHELL_WRITE_JOBS: usize = 512;
const MAX_SYNTHETIC_ONLY_TRACKED_CARDS: usize = 4_096;
const MAX_COALESCED_UPSERT_CARDS: usize = MAX_SHELL_CARD_BATCH_OPS;

type ShellWriteJob = Box<dyn FnOnce() + Send + 'static>;
type UpsertCardsExecutor = Box<dyn FnOnce(Vec<FfiShellCard>) + Send + 'static>;
/// Two-level index (`environment_id -> (thread_id -> slot)`) for zero-allocation key lookup while
/// coalescing queued `UpsertCards` batches.
type CoalescedCardIndex = HashMap<String, HashMap<String, usize>>;

enum ShellWriteItem {
    /// Opaque FIFO barrier job (`SyncEnvironmentCards`, `DeleteCard`, `CardsReset`, `PutKv`,
    /// or arbitrary serialized work). Coalesced `UpsertCards` batches never cross a barrier.
    Barrier(ShellWriteJob),
    /// Consecutive card upsert batch coalesced by `(environment_id, thread_id)` keeping newest,
    /// executed in one SQLite batch/transaction.
    UpsertCards {
        cards: Vec<FfiShellCard>,
        index: CoalescedCardIndex,
        executor: UpsertCardsExecutor,
    },
}

fn dedup_cards(incoming: Vec<FfiShellCard>) -> (Vec<FfiShellCard>, CoalescedCardIndex) {
    let mut cards = Vec::with_capacity(incoming.len());
    let mut index: CoalescedCardIndex = HashMap::new();
    for card in incoming {
        if let Some(&slot) = index
            .get(card.environment_id.as_str())
            .and_then(|env_map| env_map.get(card.thread_id.as_str()))
        {
            cards[slot] = card;
        } else {
            let slot = cards.len();
            let env_id = card.environment_id.clone();
            let thread_id = card.thread_id.clone();
            cards.push(card);
            index.entry(env_id).or_default().insert(thread_id, slot);
        }
    }
    (cards, index)
}

fn run_write_item(item: ShellWriteItem) {
    match item {
        ShellWriteItem::Barrier(job) => job(),
        ShellWriteItem::UpsertCards {
            cards, executor, ..
        } => executor(cards),
    }
}

struct ShellWriteQueueState {
    jobs: VecDeque<(u64, ShellWriteItem)>,
    enqueued_seq: u64,
    completed_seq: u64,
    in_flight: bool,
    shutdown: bool,
}

struct ShellWriteQueueShared {
    serial: Mutex<()>,
    queue: Mutex<ShellWriteQueueState>,
    synthetic_only_cards: Mutex<HashSet<(String, String)>>,
    work_cv: Condvar,
    idle_cv: Condvar,
}

/// Ordered FIFO serializer and lazy off-Tokio single-thread worker for `shell-store.sqlite`
/// pipeline mutations (`apply_shell_persist_actions` and `flush_dirty_shell_cards`).
///
/// Guarantees:
/// - Zero blocking SQLite I/O on Pen's 2-thread Tokio worker pool or native callback threads.
/// - Strict FIFO ordering across shell card syncs, deletes, KV puts, and dirty-card flushes so
///   concurrent flushes can NEVER resurrect cards deleted by `card_removed` / `cards_reset`.
/// - Bounded quiesce drain & clean thread shutdown before OS suspension (`0xdead10cc` safe).
pub(crate) struct ShellWriteQueue {
    shared: Arc<ShellWriteQueueShared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ShellWriteQueue {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(ShellWriteQueueShared {
                serial: Mutex::new(()),
                queue: Mutex::new(ShellWriteQueueState {
                    jobs: VecDeque::new(),
                    enqueued_seq: 0,
                    completed_seq: 0,
                    in_flight: false,
                    shutdown: false,
                }),
                synthetic_only_cards: Mutex::new(HashSet::new()),
                work_cv: Condvar::new(),
                idle_cv: Condvar::new(),
            }),
            thread: Mutex::new(None),
        }
    }

    fn ensure_started(&self) -> bool {
        let mut guard = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_some() {
            return true;
        }
        let shared = Arc::clone(&self.shared);
        if let Ok(handle) = std::thread::Builder::new()
            .name("goat-shell-writer".into())
            .spawn(move || shell_write_worker_loop(shared))
        {
            *guard = Some(handle);
            return true;
        }
        false
    }

    /// Enqueue a FIFO barrier write job (`SyncEnvironmentCards`, `DeleteCard`, `CardsReset`,
    /// `PutKv`, or arbitrary serialized work) non-blockingly for execution on the dedicated worker.
    /// Queued `UpsertCards` batches never coalesce across a barrier.
    pub(crate) fn enqueue(&self, job: impl FnOnce() + Send + 'static) {
        let mut evicted: Option<(u64, ShellWriteItem)> = None;
        let mut rejected_job: Option<ShellWriteJob> = None;
        {
            let mut q = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if q.shutdown {
                rejected_job = Some(Box::new(job));
            } else {
                if q.jobs.len() >= MAX_PENDING_SHELL_WRITE_JOBS {
                    evicted = q.jobs.pop_front();
                }
                q.enqueued_seq = q.enqueued_seq.saturating_add(1);
                let seq = q.enqueued_seq;
                q.jobs
                    .push_back((seq, ShellWriteItem::Barrier(Box::new(job))));
                self.shared.work_cv.notify_one();
            }
        }
        drop(evicted);
        if rejected_job.is_some() {
            drop(rejected_job);
            return;
        }
        if !self.ensure_started() {
            // Fallback if OS thread creation fails so the enqueued job is never orphaned.
            self.run_serialized_sync(|| ());
        }
    }

    /// Enqueue a batch of `UpsertCards` mutations non-blockingly. Consecutive queued `UpsertCards`
    /// batches coalesce into a single deduplicated batch (keyed by `(environment_id, thread_id)`,
    /// keeping the newest card) before executing in one transaction, while strictly preserving FIFO
    /// barriers (`enqueue` for `SyncEnvironmentCards`, `DeleteCard`, `CardsReset`, `PutKv`, and
    /// `run_serialized_sync` flush barriers).
    #[allow(
        dead_code,
        reason = "wired by Wave 17-R sibling lane R-17B in native_client_ffi/ingest and tested directly"
    )]
    pub(crate) fn enqueue_upsert_cards(
        &self,
        cards: Vec<FfiShellCard>,
        executor: impl FnOnce(Vec<FfiShellCard>) + Send + 'static,
    ) {
        if cards.is_empty() {
            return;
        }
        let (deduped_cards, deduped_index) = dedup_cards(cards);
        let mut evicted: Option<(u64, ShellWriteItem)> = None;
        let mut replaced_executor: Option<UpsertCardsExecutor> = None;
        let mut rejected_after_shutdown = false;
        {
            let mut q = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if q.shutdown {
                rejected_after_shutdown = true;
            } else {
                q.enqueued_seq = q.enqueued_seq.saturating_add(1);
                let seq = q.enqueued_seq;
                let can_coalesce = matches!(
                    q.jobs.back(),
                    Some((_, ShellWriteItem::UpsertCards { cards: tail_cards, index: tail_index, .. }))
                    if {
                        let new_keys = deduped_cards
                            .iter()
                            .filter(|c| {
                                !tail_index
                                    .get(c.environment_id.as_str())
                                    .is_some_and(|m| m.contains_key(c.thread_id.as_str()))
                            })
                            .count();
                        tail_cards.len().saturating_add(new_keys) <= MAX_COALESCED_UPSERT_CARDS
                    }
                );
                if can_coalesce
                    && let Some((
                        tail_seq,
                        ShellWriteItem::UpsertCards {
                            cards: tail_cards,
                            index: tail_index,
                            executor: tail_executor,
                        },
                    )) = q.jobs.back_mut()
                {
                    for card in deduped_cards {
                        if let Some(&slot) = tail_index
                            .get(card.environment_id.as_str())
                            .and_then(|env_map| env_map.get(card.thread_id.as_str()))
                        {
                            tail_cards[slot] = card;
                        } else {
                            let slot = tail_cards.len();
                            let env_id = card.environment_id.clone();
                            let thread_id = card.thread_id.clone();
                            tail_cards.push(card);
                            tail_index
                                .entry(env_id)
                                .or_default()
                                .insert(thread_id, slot);
                        }
                    }
                    *tail_seq = seq;
                    replaced_executor = Some(std::mem::replace(tail_executor, Box::new(executor)));
                } else {
                    if q.jobs.len() >= MAX_PENDING_SHELL_WRITE_JOBS {
                        evicted = q.jobs.pop_front();
                    }
                    q.jobs.push_back((
                        seq,
                        ShellWriteItem::UpsertCards {
                            cards: deduped_cards,
                            index: deduped_index,
                            executor: Box::new(executor),
                        },
                    ));
                }
                self.shared.work_cv.notify_one();
            }
        }
        drop(evicted);
        drop(replaced_executor);
        if rejected_after_shutdown {
            return;
        }
        if !self.ensure_started() {
            // Fallback if OS thread creation fails so the enqueued batch is never orphaned.
            self.run_serialized_sync(|| ());
        }
    }

    /// Convenience single-card coalescing enqueue (`UpsertCard`), delegating to
    /// [`Self::enqueue_upsert_cards`].
    #[allow(
        dead_code,
        reason = "wired by Wave 17-R sibling lane R-17B in native_client_ffi/ingest and tested directly"
    )]
    pub(crate) fn enqueue_upsert_card(
        &self,
        card: FfiShellCard,
        executor: impl FnOnce(Vec<FfiShellCard>) + Send + 'static,
    ) {
        self.enqueue_upsert_cards(vec![card], executor);
    }

    /// Drain all earlier queued FIFO jobs and run `job` synchronously under the single serializer
    /// mutex, preserving strict causal order with any earlier offloaded writes.
    pub(crate) fn run_serialized_sync<T>(&self, job: impl FnOnce() -> T) -> T {
        let _serial = self
            .shared
            .serial
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            let pending = {
                let mut q = self
                    .shared
                    .queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let Some(entry) = q.jobs.pop_front() else {
                    break;
                };
                // Mark `in_flight = true` across execution of popped jobs so concurrent
                // `clear_queued()` / `wait_idle_until()` / `wait_drained_until()` never observe
                // the queue as idle while this synchronous caller is still running SQLite writes.
                q.in_flight = true;
                entry
            };
            let (seq, next) = pending;
            let _ = catch_unwind(AssertUnwindSafe(|| run_write_item(next)));
            let mut q = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            q.in_flight = false;
            if q.jobs.is_empty() {
                q.completed_seq = q.enqueued_seq;
            } else {
                q.completed_seq = q.completed_seq.max(seq);
            }
            self.shared.idle_cv.notify_all();
        }
        job()
    }

    /// Check whether `(env, thread_id)` is known to be a synthetic-only card (not backed by an
    /// authoritative host `ThreadCard` row in `shell-store.sqlite`), avoiding a redundant read tx.
    pub(crate) fn is_synthetic_only(&self, env: &str, thread_id: &str) -> bool {
        let set = self
            .shared
            .synthetic_only_cards
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        set.contains(&(env.to_owned(), thread_id.to_owned()))
    }

    pub(crate) fn mark_synthetic_only(&self, env: String, thread_id: String) {
        let mut set = self
            .shared
            .synthetic_only_cards
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if set.len() < MAX_SYNTHETIC_ONLY_TRACKED_CARDS {
            set.insert((env, thread_id));
        }
    }

    pub(crate) fn clear_synthetic_only(&self, env: &str, thread_id: &str) {
        let mut set = self
            .shared
            .synthetic_only_cards
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        set.remove(&(env.to_owned(), thread_id.to_owned()));
    }

    pub(crate) fn clear_synthetic_only_for_env(&self, env: &str) {
        let mut set = self
            .shared
            .synthetic_only_cards
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        set.retain(|(e, _)| e != env);
    }

    /// Discard queued optional jobs immediately without blocking.
    pub(crate) fn clear_queued(&self) {
        let dropped = {
            let mut q = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let dropped = std::mem::take(&mut q.jobs);
            if !q.in_flight {
                q.completed_seq = q.enqueued_seq;
                self.shared.idle_cv.notify_all();
            }
            dropped
        };
        drop(dropped);
    }

    /// Wake any thread blocked in [`Self::wait_drained_until_while`] after a lifecycle transition.
    pub(crate) fn notify_lifecycle_changed(&self) {
        let _q = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.shared.idle_cv.notify_all();
    }

    /// Wait until all jobs enqueued prior to this call (including any currently in-flight job)
    /// have completed, bounded strictly by `deadline` and aborted immediately if `keep_waiting`
    /// returns `false` (e.g. a concurrent lifecycle epoch bump) or the queue shuts down.
    /// Returns `true` only when every pre-existing job actually completed.
    pub(crate) fn wait_drained_until_while(
        &self,
        deadline: Instant,
        mut keep_waiting: impl FnMut() -> bool,
    ) -> bool {
        let mut q = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let target_seq = q.enqueued_seq;
        while !q.shutdown && q.completed_seq < target_seq && keep_waiting() {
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
                .unwrap_or_else(PoisonError::into_inner);
            q = next_q;
            if wait_res.timed_out() {
                return q.completed_seq >= target_seq;
            }
        }
        q.completed_seq >= target_seq
    }

    /// Wait until any currently in-flight worker job finishes, bounded by `deadline`.
    /// Returns `true` if no job is in flight on return.
    pub(crate) fn wait_idle_until(&self, deadline: Instant) -> bool {
        let mut q = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while q.in_flight {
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
                .unwrap_or_else(PoisonError::into_inner);
            q = next_q;
            if wait_res.timed_out() {
                return !q.in_flight;
            }
        }
        true
    }

    /// Mark the queue shut down and drop all pending queued jobs without blocking or joining.
    pub(crate) fn begin_shutdown(&self) {
        let dropped = {
            let mut q = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            q.shutdown = true;
            let dropped = std::mem::take(&mut q.jobs);
            self.shared.work_cv.notify_all();
            self.shared.idle_cv.notify_all();
            dropped
        };
        drop(dropped);
    }

    /// Join the worker thread if it has already been signalled to shut down and is idle.
    /// Never blocks unboundedly behind a stuck in-flight SQLite operation.
    pub(crate) fn join_if_idle(&self) {
        let idle_and_shutting_down = {
            let q = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            q.shutdown && !q.in_flight
        };
        if !idle_and_shutting_down {
            return;
        }
        let handle = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(h) = handle
            && h.thread().id() != std::thread::current().id()
        {
            let _ = h.join();
        }
    }
}

fn shell_write_worker_loop(shared: Arc<ShellWriteQueueShared>) {
    loop {
        // Wait for work without holding `serial` so synchronous callers never block on an idle
        // worker.
        {
            let mut q = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if q.shutdown {
                    return;
                }
                if !q.jobs.is_empty() {
                    break;
                }
                q = shared
                    .work_cv
                    .wait(q)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }

        // Acquire `serial` BEFORE popping from `q.jobs` so `run_serialized_sync` can never
        // overtake an already-popped job before it executes.
        let _serial = shared.serial.lock().unwrap_or_else(PoisonError::into_inner);
        let (job_seq, next_job) = {
            let mut q = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            if q.shutdown {
                return;
            }
            let Some((seq, job)) = q.jobs.pop_front() else {
                continue;
            };
            q.in_flight = true;
            (seq, job)
        };

        let _ = catch_unwind(AssertUnwindSafe(|| run_write_item(next_job)));

        let mut q = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
        q.in_flight = false;
        if q.jobs.is_empty() {
            q.completed_seq = q.enqueued_seq;
        } else {
            q.completed_seq = q.completed_seq.max(job_seq);
        }
        shared.idle_cv.notify_all();
    }
}
