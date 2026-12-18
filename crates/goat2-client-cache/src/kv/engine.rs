//! `0xdead10cc`-safe SQLite WAL engine for `shell-store.sqlite`: admission, reader pool,
//! `trim_memory`, and lazy open/reopen (lifecycle transitions live in `kv::quiesce`).

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{Connection, InterruptHandle, Transaction, TransactionBehavior};

use crate::error::CacheError;
use crate::kv::MAX_SIBLING_GENERATION;
use crate::kv::external::ExternalOpGuard;
use crate::kv::quiesce::{DrainState, admit};
use crate::kv::writer::{
    ConnRole, CountedSiblingConn, SiblingCounters, SiblingTxGuard, SiblingWriterCancel,
    SiblingWriterHandle, WriterCommand,
};
use crate::sibling_store::SchemaHook;
use crate::{CacheConfig, CheckpointResult, Phase, QuiesceReport, ReadClass, WriteClass};

/// Live operational stats of the sibling database engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiblingEngineStats {
    pub phase: Phase,
    pub generation: u64,
    pub opened: bool,
    pub open_connections: u32,
    pub active_transactions: u32,
    pub pending_writes: u32,
    pub active_reads: u32,
    pub committed_writes: u64,
    pub close_failures: u32,
}

pub(crate) struct Shared {
    pub(crate) path: PathBuf,
    pub(crate) config: CacheConfig,
    pub(crate) counters: Arc<SiblingCounters>,
    schema: Arc<dyn SchemaHook>,
    epoch: AtomicU64,
    committed_writes: AtomicU64,
    epoch_gate: Mutex<()>,
    pub(crate) state: Mutex<State>,
    pub(crate) cv: Condvar,
}

pub(crate) struct State {
    pub(crate) phase: Phase,
    pub(crate) epoch: u64,
    pub(crate) ever_opened: bool,
    pub(crate) inner: Option<Inner>,
    pub(crate) incarnation: u64,
    pub(crate) pending_writes: u32,
    pub(crate) active_trims: u32,
    pub(crate) reads: Vec<ReadSlot>,
    pub(crate) next_read_id: u64,
    pub(crate) external_ops: Vec<(u64, Arc<AtomicBool>)>,
    pub(crate) next_external_op_id: u64,
    pub(crate) drain: DrainState,
    pub(crate) last_report: Option<QuiesceReport>,
    pub(crate) closing: Option<Arc<SiblingWriterCancel>>,
}

pub(crate) struct Inner {
    pub(crate) incarnation: u64,
    pub(crate) writer: SiblingWriterHandle,
    pub(crate) idle_readers: Vec<CountedSiblingConn>,
    pub(crate) readers_open: usize,
}

impl Inner {
    pub(crate) fn close(mut self, checkpoint: bool, deadline: Instant) -> Option<CheckpointResult> {
        self.idle_readers.clear();
        self.writer.close(checkpoint, deadline)
    }
}

pub(crate) struct ReadSlot {
    pub(crate) id: u64,
    pub(crate) class: ReadClass,
    pub(crate) interrupt: InterruptHandle,
    pub(crate) interrupted: bool,
}

impl ReadSlot {
    pub(crate) fn interrupt(&mut self) -> bool {
        self.interrupt.interrupt();
        !std::mem::replace(&mut self.interrupted, true)
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub(crate) fn lock_epoch_gate(&self) -> MutexGuard<'_, ()> {
        lock(&self.epoch_gate)
    }

    pub(crate) fn record_commit(&self) {
        self.committed_writes.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn write_finished(&self, err: Option<&CacheError>) {
        let mut st = lock(&self.state);
        st.pending_writes = st.pending_writes.saturating_sub(1);
        if st.phase == Phase::Draining {
            match err {
                Some(CacheError::Interrupted) => st.drain.cancelled += 1,
                _ => st.drain.completed += 1,
            }
        }
        self.cv.notify_all();
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.cv.wait(guard).unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn wait_for<'a>(
        &self,
        guard: MutexGuard<'a, State>,
        timeout: Duration,
    ) -> MutexGuard<'a, State> {
        self.cv
            .wait_timeout(guard, timeout)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    pub(crate) fn set_epoch(&self, st: &mut State, generation: u64) {
        let _gate = self.lock_epoch_gate();
        st.epoch = generation;
        self.epoch.store(generation, Ordering::SeqCst);
    }
}

/// Suspension-safe SQLite WAL engine for `shell-store.sqlite`.
pub struct SiblingDbEngine {
    pub(crate) shared: Arc<Shared>,
}

impl SiblingDbEngine {
    /// Creates an engine that opens lazily on the first admitted foreground read or write.
    pub fn open_lazy(
        path: impl Into<PathBuf>,
        generation: u64,
        config: CacheConfig,
        schema: Arc<dyn SchemaHook>,
    ) -> Self {
        let shared = Arc::new(Shared {
            path: path.into(),
            config,
            counters: Arc::new(SiblingCounters::default()),
            schema,
            epoch: AtomicU64::new(generation),
            committed_writes: AtomicU64::new(0),
            epoch_gate: Mutex::new(()),
            state: Mutex::new(State {
                phase: Phase::Active,
                epoch: generation,
                ever_opened: false,
                inner: None,
                incarnation: 0,
                pending_writes: 0,
                active_trims: 0,
                reads: Vec::new(),
                next_read_id: 0,
                external_ops: Vec::new(),
                next_external_op_id: 0,
                drain: DrainState::new(Instant::now()),
                last_report: None,
                closing: None,
            }),
            cv: Condvar::new(),
        });
        Self { shared }
    }

    /// Opens the sibling database immediately and verifies schema version.
    pub fn open(
        path: impl Into<PathBuf>,
        generation: u64,
        config: CacheConfig,
        schema: Arc<dyn SchemaHook>,
    ) -> Result<Self, CacheError> {
        let engine = Self::open_lazy(path, generation, config, schema);
        {
            let mut st = lock(&engine.shared.state);
            engine.ensure_open(&mut st)?;
        }
        Ok(engine)
    }

    pub fn path(&self) -> &Path {
        &self.shared.path
    }

    pub fn generation(&self) -> u64 {
        lock(&self.shared.state).epoch
    }

    pub fn phase(&self) -> Phase {
        lock(&self.shared.state).phase
    }

    pub fn open_connection_count(&self) -> u32 {
        self.shared.counters.open.load(Ordering::SeqCst)
    }

    pub fn active_transaction_count(&self) -> u32 {
        self.shared.counters.transactions.load(Ordering::SeqCst)
    }

    pub fn stats(&self) -> SiblingEngineStats {
        let st = lock(&self.shared.state);
        SiblingEngineStats {
            phase: st.phase,
            generation: st.epoch,
            opened: st.ever_opened,
            open_connections: self.open_connection_count(),
            active_transactions: self.active_transaction_count(),
            pending_writes: st.pending_writes,
            active_reads: u32::try_from(st.reads.len()).unwrap_or(u32::MAX),
            committed_writes: self.shared.committed_writes.load(Ordering::Relaxed),
            close_failures: self.shared.counters.close_failures.load(Ordering::SeqCst),
        }
    }

    /// Runs a write closure inside one `BEGIN IMMEDIATE` transaction on the dedicated writer thread.
    pub fn write<T, F>(&self, generation: u64, class: WriteClass, f: F) -> Result<T, CacheError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, CacheError> + Send + 'static,
    {
        self.write_inner(generation, class, false, f)
    }

    /// Runs a write closure under `PRAGMA synchronous = FULL` (WAL `fsync` on `COMMIT` plus
    /// best-effort passive checkpoint) for irreplaceable durable operations such as legacy cutover.
    pub fn write_durable<T, F>(
        &self,
        generation: u64,
        class: WriteClass,
        f: F,
    ) -> Result<T, CacheError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, CacheError> + Send + 'static,
    {
        self.write_inner(generation, class, true, f)
    }

    /// Admits a suspension-tracked external read operation (used by legacy cutover staging).
    pub(crate) fn begin_external_read(
        &self,
        generation: u64,
    ) -> Result<ExternalOpGuard, CacheError> {
        if generation > MAX_SIBLING_GENERATION {
            return Err(CacheError::InvalidInput(format!(
                "generation {generation} exceeds i64::MAX"
            )));
        }
        ExternalOpGuard::begin(&self.shared, generation)
    }

    fn write_inner<T, F>(
        &self,
        generation: u64,
        class: WriteClass,
        durable_sync: bool,
        f: F,
    ) -> Result<T, CacheError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, CacheError> + Send + 'static,
    {
        if generation > MAX_SIBLING_GENERATION {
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
        let boxed_op = Box::new(
            move |conn: &Connection| -> Result<Box<dyn Any + Send>, CacheError> {
                let val = f(conn)?;
                Ok(Box::new(val))
            },
        );
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        if sender
            .send(WriterCommand::Write {
                generation,
                durable_sync,
                op: boxed_op,
                reply,
            })
            .is_err()
        {
            self.shared.write_finished(Some(&CacheError::WriterGone));
            return Err(CacheError::WriterGone);
        }
        let raw = rx.recv().unwrap_or(Err(CacheError::WriterGone))?;
        match raw.downcast::<T>() {
            Ok(val) => Ok(*val),
            Err(_) => Err(CacheError::WriterGone),
        }
    }

    /// Runs a read-only closure inside a `DEFERRED` read transaction on a pooled `query_only` reader.
    pub fn read<T>(
        &self,
        generation: u64,
        class: ReadClass,
        query: impl FnOnce(&Connection) -> Result<T, CacheError>,
    ) -> Result<T, CacheError> {
        let lease = self.checkout(generation, class)?;
        let result = (|| {
            let c = lease.conn();
            let _tx_guard = SiblingTxGuard::new(&self.shared.counters);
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
        result
    }

    /// Releases idle reader handles and runs `PRAGMA shrink_memory` on the active writer without
    /// reopening a quiescent/draining/faulted store. Tracked in `active_trims` so a concurrent
    /// `quiesce_and_close` awaits idle reader closure before evaluating `open_connection_count()`.
    pub fn trim_memory(&self) -> Result<u32, CacheError> {
        let (idle, dropped_readers, writer_sender, _trim_guard) = {
            let mut st = lock(&self.shared.state);
            if matches!(
                st.phase,
                Phase::Draining | Phase::Quiescent | Phase::Faulted
            ) {
                return Ok(0);
            }
            let Some(inner) = st.inner.as_mut() else {
                return Ok(0);
            };
            let idle = std::mem::take(&mut inner.idle_readers);
            let count = idle.len();
            inner.readers_open = inner.readers_open.saturating_sub(count);
            let sender = inner.writer.sender();
            st.active_trims += 1;
            let guard = TrimGuard {
                shared: Arc::clone(&self.shared),
            };
            (
                idle,
                u32::try_from(count).unwrap_or(u32::MAX),
                sender,
                guard,
            )
        };
        drop(idle);
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        if writer_sender
            .send(WriterCommand::TrimMemory { reply })
            .is_ok()
            && let Ok(Err(err)) = rx.recv()
            && !matches!(err, CacheError::Interrupted | CacheError::WriterGone)
        {
            return Err(err);
        }
        Ok(dropped_readers)
    }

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
        let writer = SiblingWriterHandle::spawn(&self.shared, &self.shared.schema)?;
        st.incarnation += 1;
        st.ever_opened = true;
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
                    let conn = CountedSiblingConn::open(
                        &self.shared.path,
                        ConnRole::Reader,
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
                    engine: self,
                    conn: Some(conn),
                    slot: id,
                    incarnation,
                });
            }
            st = self.shared.wait(st);
        }
    }

    fn checkin(&self, conn: CountedSiblingConn, slot: u64, incarnation: u64) {
        let mut st = lock(&self.shared.state);
        st.reads.retain(|read| read.id != slot);
        match st.inner.as_mut() {
            Some(inner) if inner.incarnation == incarnation => inner.idle_readers.push(conn),
            _ => drop(conn),
        }
        self.shared.cv.notify_all();
    }
}

struct TrimGuard {
    shared: Arc<Shared>,
}

impl Drop for TrimGuard {
    fn drop(&mut self) {
        let mut st = lock(&self.shared.state);
        st.active_trims = st.active_trims.saturating_sub(1);
        self.shared.cv.notify_all();
    }
}

struct ReadLease<'a> {
    engine: &'a SiblingDbEngine,
    conn: Option<CountedSiblingConn>,
    slot: u64,
    incarnation: u64,
}

impl ReadLease<'_> {
    fn conn(&self) -> &Connection {
        match &self.conn {
            Some(conn) => conn.conn(),
            None => unreachable!("sibling lease used after check-in"),
        }
    }
}

impl Drop for ReadLease<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.engine.checkin(conn, self.slot, self.incarnation);
        }
    }
}

impl Drop for SiblingDbEngine {
    fn drop(&mut self) {
        let inner = {
            let mut st = lock(&self.shared.state);
            st.phase = Phase::Quiescent;
            st.inner.take()
        };
        if let Some(inner) = inner {
            inner.close(false, Instant::now());
        }
    }
}
