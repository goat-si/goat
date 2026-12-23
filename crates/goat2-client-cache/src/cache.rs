//! `ClientCache`: admission, the reader pool and the suspension lifecycle around the writer actor.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{Connection, InterruptHandle, Transaction, TransactionBehavior};

use crate::connection::{CountedConnection, Counters, Role, TxCount};
use crate::error::CacheError;
use crate::model::{
    CacheWrite, ConsistencyViolation, ReadClass, ScopeSnapshot, Stamped, WriteClass, WriteReceipt,
};
use crate::saved_page::limit_page_sizes;
use crate::stats::TxTimes;
use crate::writer::{Command, WriterCancel, WriterHandle};
use crate::{
    CacheConfig, CacheStats, CheckpointResult, LifecycleOutcome, Phase, QuiesceOutcome,
    QuiesceReport, TrimReport, store,
};

/// After the deadline, interrupts are repeated this often until every admitted operation has returned: an
/// interrupt that lands between two statements is cleared by SQLite when the next one starts.
const REINTERRUPT_EVERY: Duration = Duration::from_millis(5);
/// A PASSIVE checkpoint before close runs only when at least this much of the deadline is left (and a quarter of
/// the budget). It never decides safety: close happens either way.
const MIN_CHECKPOINT_BUDGET: Duration = Duration::from_millis(5);

pub(crate) struct Shared {
    pub(crate) path: PathBuf,
    pub(crate) config: CacheConfig,
    pub(crate) counters: Arc<Counters>,
    /// Mirror of `State::epoch`, written only while holding both the state lock and `epoch_gate`.
    epoch: AtomicU64,
    /// Held by the writer for one transaction attempt; taken by every epoch change (lock order: state, then gate).
    epoch_gate: Mutex<()>,
    state: Mutex<State>,
    cv: Condvar,
    tx_times: Mutex<TxTimes>,
    #[cfg(test)]
    tx_hook: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Runs on the writer thread right before its post-commit checkpoint, with the writer's "cancelled" test.
    #[cfg(test)]
    maintenance_hook: Mutex<Option<MaintenanceHook>>,
}

#[cfg(test)]
pub(crate) type MaintenanceHook = Box<dyn FnMut(&dyn Fn() -> bool) + Send>;

struct State {
    phase: Phase,
    epoch: u64,
    inner: Option<Inner>,
    incarnation: u64,
    pending_writes: u32,
    reads: Vec<ReadSlot>,
    next_read_id: u64,
    drain: DrainState,
    last_report: Option<QuiesceReport>,
    /// The writer being closed outside the lock at the end of a drain, so a later, shorter quiesce (the expiration
    /// handler) can still cancel its checkpoint.
    closing: Option<Arc<WriterCancel>>,
}

struct DrainState {
    deadline: Instant,
    completed: u32,
    cancelled: u32,
    interrupted_reads: u32,
    expired: bool,
    resume_pending: bool,
}

/// Everything that holds an SQLite handle. `None` while quiescent: no connection, no file lock.
struct Inner {
    incarnation: u64,
    writer: WriterHandle,
    idle_readers: Vec<CountedConnection>,
    readers_open: usize,
}

struct ReadSlot {
    id: u64,
    class: ReadClass,
    interrupt: InterruptHandle,
    interrupted: bool,
}

impl ReadSlot {
    /// Interrupts the read; returns true the first time (for the report's count).
    fn interrupt(&mut self) -> bool {
        self.interrupt.interrupt();
        !std::mem::replace(&mut self.interrupted, true)
    }
}

impl Inner {
    /// Closes every connection. The writer gets until `deadline` to finish what it runs now (a write's post-commit
    /// checkpoint, the close checkpoint); past it, it is cancelled and interrupted until its connection is closed.
    fn close(mut self, checkpoint: bool, deadline: Instant) -> Option<CheckpointResult> {
        self.idle_readers.clear();
        self.writer.close(checkpoint, deadline)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub(crate) fn lock_epoch_gate(&self) -> MutexGuard<'_, ()> {
        lock(&self.epoch_gate)
    }

    pub(crate) fn record_tx(&self, micros: u64) {
        lock(&self.tx_times).record(micros);
    }

    /// Called by the writer after each write, before replying.
    pub(crate) fn write_finished(&self, result: &Result<WriteReceipt, CacheError>) {
        let mut st = lock(&self.state);
        st.pending_writes = st.pending_writes.saturating_sub(1);
        if st.phase == Phase::Draining {
            match result {
                Err(CacheError::Interrupted) => st.drain.cancelled += 1,
                _ => st.drain.completed += 1,
            }
        }
        self.cv.notify_all();
    }

    /// Called by the writer after a trim, before replying. A trim is admitted like a write (a drain waits for it and
    /// cancels it at the deadline) but is not counted as a drained or cancelled write.
    pub(crate) fn maintenance_finished(&self) {
        let mut st = lock(&self.state);
        st.pending_writes = st.pending_writes.saturating_sub(1);
        self.cv.notify_all();
    }

    #[cfg(test)]
    pub(crate) fn run_tx_hook(&self) {
        if let Some(hook) = lock(&self.tx_hook).as_mut() {
            hook();
        }
    }

    #[cfg(test)]
    pub(crate) fn run_maintenance_hook(&self, cancelled: &dyn Fn() -> bool) {
        if let Some(hook) = lock(&self.maintenance_hook).as_mut() {
            hook(cancelled);
        }
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.cv.wait(guard).unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for<'a>(
        &self,
        guard: MutexGuard<'a, State>,
        timeout: Duration,
    ) -> MutexGuard<'a, State> {
        self.cv
            .wait_timeout(guard, timeout)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Moves the epoch forward. Waits at most for one in-progress COMMIT (the writer holds the gate only around
    /// its epoch check and COMMIT).
    fn set_epoch(&self, st: &mut State, generation: u64) {
        let _gate = self.lock_epoch_gate();
        st.epoch = generation;
        self.epoch.store(generation, Ordering::SeqCst);
    }
}

/// The client cache. Every method blocks; call it from a background thread or queue, never the main thread and
/// never an async runtime worker. `Send + Sync`: share it behind an `Arc`.
pub struct ClientCache {
    shared: Arc<Shared>,
}

impl ClientCache {
    /// Opens (or creates) the cache file and its writer connection. `generation` is the native lifecycle counter
    /// now; work must be submitted with the generation it was started under.
    pub fn open(
        path: impl Into<PathBuf>,
        generation: u64,
        config: CacheConfig,
    ) -> Result<Self, CacheError> {
        let shared = Arc::new(Shared {
            path: path.into(),
            config,
            counters: Arc::new(Counters::default()),
            epoch: AtomicU64::new(generation),
            epoch_gate: Mutex::new(()),
            state: Mutex::new(State {
                phase: Phase::Active,
                epoch: generation,
                inner: None,
                incarnation: 0,
                pending_writes: 0,
                reads: Vec::new(),
                next_read_id: 0,
                drain: DrainState {
                    deadline: Instant::now(),
                    completed: 0,
                    cancelled: 0,
                    interrupted_reads: 0,
                    expired: false,
                    resume_pending: false,
                },
                last_report: None,
                closing: None,
            }),
            cv: Condvar::new(),
            tx_times: Mutex::new(TxTimes::default()),
            #[cfg(test)]
            tx_hook: Mutex::new(None),
            #[cfg(test)]
            maintenance_hook: Mutex::new(None),
        });
        let cache = ClientCache { shared };
        {
            let mut st = lock(&cache.shared.state);
            cache.ensure_open(&mut st)?;
        }
        Ok(cache)
    }

    pub fn path(&self) -> &Path {
        &self.shared.path
    }

    /// The current lifecycle generation (the epoch work must be stamped with).
    pub fn generation(&self) -> u64 {
        lock(&self.shared.state).epoch
    }

    pub fn phase(&self) -> Phase {
        lock(&self.shared.state).phase
    }

    /// SQLite connections this cache holds open now (writer plus readers). 0 means no file handle and no lock.
    pub fn open_connection_count(&self) -> u32 {
        self.shared.counters.open.load(Ordering::SeqCst)
    }

    /// Transactions open (or waiting on another process's lock to open) now.
    pub fn active_transaction_count(&self) -> u32 {
        self.shared.counters.transactions.load(Ordering::SeqCst)
    }

    pub fn stats(&self) -> CacheStats {
        let (phase, generation, pending_writes, active_reads) = {
            let st = lock(&self.shared.state);
            (
                st.phase,
                st.epoch,
                st.pending_writes,
                u32::try_from(st.reads.len()).unwrap_or(u32::MAX),
            )
        };
        let times = lock(&self.shared.tx_times);
        CacheStats {
            phase,
            generation,
            open_connections: self.open_connection_count(),
            active_transactions: self.active_transaction_count(),
            pending_writes,
            active_reads,
            committed_writes: times.committed(),
            tx_p99_micros: times.p99_micros(),
            tx_max_micros: times.max_micros(),
            close_failures: self.shared.counters.close_failures.load(Ordering::SeqCst),
            wal_bytes: crate::writer::wal_bytes(&crate::writer::wal_path(&self.shared.path)),
            incomplete_checkpoints: self
                .shared
                .counters
                .incomplete_checkpoints
                .load(Ordering::Relaxed),
            wal_truncations: self.shared.counters.wal_truncations.load(Ordering::Relaxed),
        }
    }

    /// Memory pressure (iOS memory warning, Android onTrimMemory): closes idle reader connections, then on the
    /// writer thread runs `incremental_vacuum`, a TRUNCATE checkpoint that resets the WAL and cuts the `-wal` file to
    /// zero bytes (it never waits on a reader), and `PRAGMA shrink_memory`. Never opens the file: with nothing open,
    /// or while draining or quiescent, it returns `ran: false` at once. Blocks while queued writes ahead of it run;
    /// call it from a background queue like every other method.
    pub fn trim_memory(&self) -> TrimReport {
        let not_run = TrimReport {
            ran: false,
            closed_readers: 0,
            checkpoint: None,
            vacuumed_pages: 0,
            wal_bytes_before: 0,
            wal_bytes_after: 0,
        };
        let (idle, sender) = {
            let mut st = lock(&self.shared.state);
            if !matches!(st.phase, Phase::Active | Phase::Quiescing | Phase::Resuming) {
                return not_run;
            }
            let Some(inner) = st.inner.as_mut() else {
                return not_run;
            };
            let idle = std::mem::take(&mut inner.idle_readers);
            inner.readers_open -= idle.len();
            let sender = inner.writer.sender();
            st.pending_writes += 1;
            // A reader slot freed: a read waiting for one may open a fresh connection now.
            self.shared.cv.notify_all();
            (idle, sender)
        };
        let closed_readers = u32::try_from(idle.len()).unwrap_or(u32::MAX);
        // Closed outside the state lock; each close releases its page cache and its file handles.
        drop(idle);
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        if sender.send(Command::Trim { reply }).is_err() {
            self.shared.maintenance_finished();
            return TrimReport {
                closed_readers,
                ..not_run
            };
        }
        match result.recv().ok().flatten() {
            Some(report) => TrimReport {
                closed_readers,
                ..report
            },
            None => TrimReport {
                closed_readers,
                ..not_run
            },
        }
    }

    /// Commits `op` in one transaction on the writer thread and waits for the result.
    pub fn write(
        &self,
        generation: u64,
        class: WriteClass,
        mut op: CacheWrite,
    ) -> Result<WriteReceipt, CacheError> {
        op.validate()?;
        limit_page_sizes(&mut op);
        if generation > i64::MAX as u64 {
            return Err(CacheError::InvalidInput(format!(
                "generation {generation} exceeds i64::MAX"
            )));
        }
        let sender = {
            let mut st = lock(&self.shared.state);
            admit(&st, generation, class == WriteClass::Essential)?;
            self.ensure_open(&mut st)?;
            let Some(inner) = st.inner.as_ref() else {
                return Err(CacheError::Suspended);
            };
            let sender = inner.writer.sender();
            st.pending_writes += 1;
            sender
        };
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        if sender
            .send(Command::Write {
                generation,
                op,
                reply,
            })
            .is_err()
        {
            self.shared.write_finished(&Err(CacheError::WriterGone));
            return Err(CacheError::WriterGone);
        }
        result.recv().unwrap_or(Err(CacheError::WriterGone))
    }

    /// Baseline, deltas and cursor of one scope from one read transaction. A `Required` read of a thread also makes it the
    /// last one to leave a full cache; the read does not wait for that.
    pub fn load_scope(
        &self,
        generation: u64,
        class: ReadClass,
        scope: &str,
    ) -> Result<Stamped<Option<ScopeSnapshot>>, CacheError> {
        let read = self.read(generation, class, |conn| {
            let snapshot = store::load_scope(conn, scope)?;
            let is_behind = class == ReadClass::Required
                && snapshot.is_some()
                && store::is_behind_in_eviction_order(conn, scope)?;
            Ok((snapshot, is_behind))
        })?;
        let (snapshot, is_behind) = read.value;
        if is_behind {
            self.touch(generation, scope);
        }
        Ok(Stamped {
            generation: read.generation,
            value: snapshot,
        })
    }

    /// [Self::load_scope] without a change to the eviction order, for reads that do not show the thread.
    pub fn peek_scope(
        &self,
        generation: u64,
        class: ReadClass,
        scope: &str,
    ) -> Result<Stamped<Option<ScopeSnapshot>>, CacheError> {
        self.read(generation, class, |conn| store::load_scope(conn, scope))
    }

    /// Queues the refresh of a thread's place in the eviction order. It is optional work: skipped unless the cache is
    /// active under `generation`, and waited for by a drain like any admitted write.
    fn touch(&self, generation: u64, scope: &str) {
        let sender = {
            let mut st = lock(&self.shared.state);
            if admit(&st, generation, false).is_err() {
                return;
            }
            let Some(inner) = st.inner.as_ref() else {
                return;
            };
            let sender = inner.writer.sender();
            st.pending_writes += 1;
            sender
        };
        let scope = scope.to_owned();
        if sender.send(Command::Touch { generation, scope }).is_err() {
            self.shared.maintenance_finished();
        }
    }

    pub fn list_scopes(
        &self,
        generation: u64,
        class: ReadClass,
    ) -> Result<Stamped<Vec<String>>, CacheError> {
        self.read(generation, class, store::list_scopes)
    }

    /// Every scope whose cursor is not its baseline plus a contiguous run of deltas. Empty when consistent.
    pub fn verify_consistency(
        &self,
        generation: u64,
    ) -> Result<Vec<ConsistencyViolation>, CacheError> {
        self.read(generation, ReadClass::Required, store::verify)
            .map(|stamped| stamped.value)
    }

    /// willResignActive: stop admitting optional writes and speculative reads. Admitted work continues.
    pub fn pause_writes(&self, generation: u64) -> LifecycleOutcome {
        let mut st = lock(&self.shared.state);
        if generation < st.epoch {
            return LifecycleOutcome::Stale;
        }
        if st.phase == Phase::Faulted {
            return LifecycleOutcome::NoChange;
        }
        if generation > st.epoch {
            self.shared.set_epoch(&mut st, generation);
        }
        let outcome = match st.phase {
            Phase::Active | Phase::Resuming => {
                st.phase = Phase::Quiescing;
                LifecycleOutcome::Applied
            }
            Phase::Quiescing | Phase::Draining | Phase::Quiescent | Phase::Faulted => {
                LifecycleOutcome::NoChange
            }
        };
        self.shared.cv.notify_all();
        outcome
    }

    /// didEnterBackground (and the background task's expiration handler with `deadline_ms = 0`): admit nothing,
    /// interrupt speculative reads, let admitted work finish until the deadline, then interrupt the rest, and
    /// close every connection. Returns once no connection is open. A call while another one drains shortens
    /// that drain's deadline, cancels a resume that arrived during it (the app went to the background again), and
    /// waits for it; once its own deadline passes it also cancels a checkpoint the drain is running before close.
    pub fn quiesce_and_close(&self, generation: u64, deadline_ms: u64) -> QuiesceReport {
        let started = Instant::now();
        let budget = Duration::from_millis(deadline_ms);
        let deadline = started + budget;
        let mut st = lock(&self.shared.state);
        if generation < st.epoch {
            return self.report(&st, QuiesceOutcome::Stale, started);
        }
        if generation > st.epoch {
            self.shared.set_epoch(&mut st, generation);
        }
        match st.phase {
            Phase::Quiescent => return self.report(&st, QuiesceOutcome::AlreadyQuiescent, started),
            Phase::Faulted => return self.report(&st, QuiesceOutcome::CloseFailed, started),
            Phase::Draining => {
                // generation >= epoch here: this background is newer than any resume that arrived during the drain.
                st.drain.resume_pending = false;
                if deadline < st.drain.deadline {
                    st.drain.deadline = deadline;
                }
                self.shared.cv.notify_all();
                while st.phase == Phase::Draining {
                    let now = Instant::now();
                    if now >= deadline {
                        if let Some(closing) = st.closing.as_ref() {
                            closing.cancel_and_interrupt();
                        }
                        st = self.shared.wait_for(st, REINTERRUPT_EVERY);
                    } else {
                        st = self.shared.wait_for(st, deadline - now);
                    }
                }
                let mut report = st
                    .last_report
                    .clone()
                    .unwrap_or_else(|| self.report(&st, QuiesceOutcome::Joined, started));
                if report.outcome == QuiesceOutcome::Closed {
                    report.outcome = QuiesceOutcome::Joined;
                }
                // A resume newer than this call may have arrived while it waited; report the phase as it is now.
                report.phase = st.phase;
                report.generation = st.epoch;
                return report;
            }
            Phase::Active | Phase::Quiescing | Phase::Resuming => {}
        }
        st.phase = Phase::Draining;
        st.drain = DrainState {
            deadline,
            completed: 0,
            cancelled: 0,
            interrupted_reads: 0,
            expired: false,
            resume_pending: false,
        };
        let mut interrupted = 0;
        for slot in st
            .reads
            .iter_mut()
            .filter(|slot| slot.class == ReadClass::Speculative)
        {
            interrupted += u32::from(slot.interrupt());
        }
        st.drain.interrupted_reads += interrupted;
        while st.pending_writes > 0 || !st.reads.is_empty() {
            let now = Instant::now();
            if now >= st.drain.deadline {
                st.drain.expired = true;
                if let Some(inner) = st.inner.as_ref() {
                    inner.writer.canceller().cancel_and_interrupt();
                }
                let mut interrupted = 0;
                for slot in st.reads.iter_mut() {
                    interrupted += u32::from(slot.interrupt());
                }
                st.drain.interrupted_reads += interrupted;
                st = self.shared.wait_for(st, REINTERRUPT_EVERY);
            } else {
                let left = st.drain.deadline - now;
                st = self.shared.wait_for(st, left);
            }
        }
        let inner = st.inner.take();
        let left = st.drain.deadline.saturating_duration_since(Instant::now());
        let checkpoint = !st.drain.expired && left >= MIN_CHECKPOINT_BUDGET.max(budget / 4);
        st.closing = inner.as_ref().map(|inner| inner.writer.canceller());
        let close_by = st.drain.deadline;
        drop(st);
        let checkpoint = inner.and_then(|inner| inner.close(checkpoint, close_by));
        let mut st = lock(&self.shared.state);
        st.closing = None;
        let closed = self.open_connection_count() == 0;
        let resumed = closed && st.drain.resume_pending;
        // A failed sqlite3_close leaves a handle (and its locks) that can never be closed: admit nothing, never reopen.
        st.phase = if !closed {
            Phase::Faulted
        } else if resumed {
            Phase::Resuming
        } else {
            Phase::Quiescent
        };
        let outcome = if closed {
            QuiesceOutcome::Closed
        } else {
            QuiesceOutcome::CloseFailed
        };
        let mut report = self.report(&st, outcome, started);
        report.checkpoint = checkpoint;
        report.resumed_during_drain = resumed;
        st.last_report = Some(report.clone());
        self.shared.cv.notify_all();
        report
    }

    /// willEnterForeground: `generation` must be newer than the current one. Work stamped with an older
    /// generation never commits after this returns. Connections reopen lazily on the first admitted operation.
    pub fn resume_writes(&self, generation: u64) -> LifecycleOutcome {
        let mut st = lock(&self.shared.state);
        if generation <= st.epoch {
            return LifecycleOutcome::Stale;
        }
        if st.phase == Phase::Faulted {
            return LifecycleOutcome::NoChange;
        }
        self.shared.set_epoch(&mut st, generation);
        let outcome = match st.phase {
            Phase::Quiescing => {
                st.phase = Phase::Active;
                LifecycleOutcome::Applied
            }
            Phase::Quiescent => {
                st.phase = Phase::Resuming;
                LifecycleOutcome::Applied
            }
            Phase::Draining => {
                st.drain.resume_pending = true;
                LifecycleOutcome::Deferred
            }
            Phase::Active | Phase::Resuming => LifecycleOutcome::Applied,
            Phase::Faulted => LifecycleOutcome::NoChange,
        };
        self.shared.cv.notify_all();
        outcome
    }

    fn report(&self, st: &State, outcome: QuiesceOutcome, started: Instant) -> QuiesceReport {
        let closed = matches!(
            outcome,
            QuiesceOutcome::Closed | QuiesceOutcome::CloseFailed
        );
        QuiesceReport {
            outcome,
            generation: st.epoch,
            phase: st.phase,
            drained_writes: if closed { st.drain.completed } else { 0 },
            cancelled_writes: if closed { st.drain.cancelled } else { 0 },
            interrupted_reads: if closed {
                st.drain.interrupted_reads
            } else {
                0
            },
            deadline_expired: closed && st.drain.expired,
            checkpoint: None,
            resumed_during_drain: false,
            open_connections_after: self.open_connection_count(),
            active_transactions_after: self.active_transaction_count(),
            close_failures: self.shared.counters.close_failures.load(Ordering::SeqCst),
            elapsed_micros: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
        }
    }

    /// Opens the writer (and so the file) when the phase admits work and nothing is open. Quiescent and draining
    /// never reopen: only `resume_writes` arms a reopen.
    fn ensure_open(&self, st: &mut State) -> Result<(), CacheError> {
        if st.inner.is_some() {
            return Ok(());
        }
        if matches!(
            st.phase,
            Phase::Draining | Phase::Quiescent | Phase::Faulted
        ) {
            return Err(CacheError::Suspended);
        }
        let writer = WriterHandle::spawn(&self.shared)?;
        st.incarnation += 1;
        st.inner = Some(Inner {
            incarnation: st.incarnation,
            writer,
            idle_readers: Vec::new(),
            readers_open: 0,
        });
        if st.phase == Phase::Resuming {
            st.phase = Phase::Active;
        }
        Ok(())
    }

    pub(crate) fn read<T>(
        &self,
        generation: u64,
        class: ReadClass,
        query: impl FnOnce(&Connection) -> Result<T, CacheError>,
    ) -> Result<Stamped<T>, CacheError> {
        let lease = self.checkout(generation, class)?;
        let result = (|| {
            let c = lease.conn();
            let _counted = TxCount::new(&self.shared.counters);
            let value = {
                let tx = Transaction::new_unchecked(c, TransactionBehavior::Deferred)?;
                let value = query(c);
                drop(tx);
                value
            };
            if !c.is_autocommit() {
                let _ = c.execute_batch("ROLLBACK");
            }
            value
        })();
        drop(lease);
        result.map(|value| Stamped { generation, value })
    }

    fn checkout(&self, generation: u64, class: ReadClass) -> Result<ReadLease<'_>, CacheError> {
        let mut st = lock(&self.shared.state);
        loop {
            admit(&st, generation, class == ReadClass::Required)?;
            self.ensure_open(&mut st)?;
            let max_readers = self.shared.config.max_readers.max(1);
            let Some(inner) = st.inner.as_mut() else {
                return Err(CacheError::Suspended);
            };
            let conn = match inner.idle_readers.pop() {
                Some(conn) => Some(conn),
                None if inner.readers_open < max_readers => {
                    let conn = CountedConnection::open(
                        &self.shared.path,
                        Role::Reader,
                        &self.shared.config,
                        &self.shared.counters,
                    )?;
                    inner.readers_open += 1;
                    Some(conn)
                }
                None => None,
            };
            if let Some(conn) = conn {
                let incarnation = inner.incarnation;
                let id = st.next_read_id;
                st.next_read_id += 1;
                st.reads.push(ReadSlot {
                    id,
                    class,
                    interrupt: conn.conn().get_interrupt_handle(),
                    interrupted: false,
                });
                return Ok(ReadLease {
                    cache: self,
                    conn: Some(conn),
                    slot: id,
                    incarnation,
                });
            }
            st = self.shared.wait(st);
        }
    }

    fn checkin(&self, conn: CountedConnection, slot: u64, incarnation: u64) {
        let mut st = lock(&self.shared.state);
        st.reads.retain(|read| read.id != slot);
        match st.inner.as_mut() {
            Some(inner) if inner.incarnation == incarnation => inner.idle_readers.push(conn),
            // Quiesce waits for every checked-out reader, so this only happens if that invariant breaks: close it.
            _ => drop(conn),
        }
        self.shared.cv.notify_all();
    }

    #[cfg(test)]
    pub(crate) fn set_tx_hook(&self, hook: Option<Box<dyn FnMut() + Send>>) {
        *lock(&self.shared.tx_hook) = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_maintenance_hook(&self, hook: Option<MaintenanceHook>) {
        *lock(&self.shared.maintenance_hook) = hook;
    }

    #[cfg(test)]
    pub(crate) fn resume_pending(&self) -> bool {
        lock(&self.shared.state).drain.resume_pending
    }
}

fn admit(st: &State, generation: u64, essential: bool) -> Result<(), CacheError> {
    if st.phase == Phase::Faulted {
        return Err(CacheError::Faulted);
    }
    if generation != st.epoch {
        return Err(CacheError::StaleGeneration {
            submitted: generation,
            current: st.epoch,
        });
    }
    match st.phase {
        Phase::Active | Phase::Resuming => Ok(()),
        Phase::Quiescing if essential => Ok(()),
        Phase::Quiescing => Err(CacheError::Paused),
        Phase::Draining | Phase::Quiescent | Phase::Faulted => Err(CacheError::Suspended),
    }
}

/// A checked-out reader. Dropping it (also while unwinding) returns the connection and removes the read slot, so a
/// drain never waits on a read that is gone.
struct ReadLease<'a> {
    cache: &'a ClientCache,
    conn: Option<CountedConnection>,
    slot: u64,
    incarnation: u64,
}

impl ReadLease<'_> {
    fn conn(&self) -> &Connection {
        match &self.conn {
            Some(conn) => conn.conn(),
            None => unreachable!("lease used after check-in"),
        }
    }
}

impl Drop for ReadLease<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.cache.checkin(conn, self.slot, self.incarnation);
        }
    }
}

impl Drop for ClientCache {
    fn drop(&mut self) {
        let inner = {
            let mut st = lock(&self.shared.state);
            st.phase = Phase::Quiescent;
            st.inner.take()
        };
        if let Some(inner) = inner {
            // Nothing waits for a dropped cache: whatever the writer runs now is interrupted at once.
            inner.close(false, Instant::now());
        }
    }
}
