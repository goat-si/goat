//! Dedicated single-writer OS thread and counted `0xdead10cc`-safe SQLite connections for the sibling store.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusqlite::{Connection, InterruptHandle, OpenFlags, Transaction, TransactionBehavior};

use crate::error::{CacheError, is_busy};
use crate::kv::engine::Shared;
use crate::sibling_store::{SchemaHook, configure_sibling_wal_connection, ensure_sibling_schema};
use crate::{CacheConfig, CheckpointResult};

/// Commits between bounded PASSIVE checkpoints outside transactions and outside the epoch gate.
const CHECKPOINT_EVERY: u32 = 128;
/// Re-interrupt cadence if a close checkpoint or statement outlives the quiesce deadline.
const CLOSE_REINTERRUPT_EVERY: Duration = Duration::from_millis(2);

pub(crate) type WriteOp =
    Box<dyn FnOnce(&Connection) -> Result<Box<dyn Any + Send>, CacheError> + Send>;

#[derive(Default)]
pub(crate) struct SiblingCounters {
    pub open: AtomicU32,
    pub transactions: AtomicU32,
    pub close_failures: AtomicU32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnRole {
    Writer,
    Reader,
}

/// A sibling SQLite connection counted from open until `sqlite3_close` succeeds.
pub(crate) struct CountedSiblingConn {
    conn: Option<Connection>,
    counters: Arc<SiblingCounters>,
}

impl CountedSiblingConn {
    pub(crate) fn open(
        path: &Path,
        role: ConnRole,
        config: &CacheConfig,
        counters: &Arc<SiblingCounters>,
    ) -> Result<Self, CacheError> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if role == ConnRole::Writer {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let conn = Connection::open_with_flags(path, flags)?;
        counters.open.fetch_add(1, Ordering::SeqCst);
        let me = Self {
            conn: Some(conn),
            counters: Arc::clone(counters),
        };
        configure_sibling_wal_connection(me.conn(), role == ConnRole::Reader, config)?;
        Ok(me)
    }

    pub(crate) fn conn(&self) -> &Connection {
        match &self.conn {
            Some(conn) => conn,
            None => unreachable!("sibling connection used after close"),
        }
    }
}

impl Drop for CountedSiblingConn {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        conn.flush_prepared_statement_cache();
        match conn.close() {
            Ok(()) => {
                self.counters.open.fetch_sub(1, Ordering::SeqCst);
            }
            Err((conn, _err)) => {
                // Keep leaked handle counted so open_connection_count stays truthful, never panic.
                self.counters.close_failures.fetch_add(1, Ordering::SeqCst);
                std::mem::forget(conn);
            }
        }
    }
}

pub(crate) struct SiblingTxGuard {
    counters: Arc<SiblingCounters>,
}

impl SiblingTxGuard {
    pub(crate) fn new(counters: &Arc<SiblingCounters>) -> Self {
        counters.transactions.fetch_add(1, Ordering::SeqCst);
        Self {
            counters: Arc::clone(counters),
        }
    }
}

impl Drop for SiblingTxGuard {
    fn drop(&mut self) {
        self.counters.transactions.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) enum WriterCommand {
    Write {
        generation: u64,
        durable_sync: bool,
        op: WriteOp,
        reply: SyncSender<Result<Box<dyn Any + Send>, CacheError>>,
    },
    TrimMemory {
        reply: SyncSender<Result<(), CacheError>>,
    },
    Close {
        checkpoint: bool,
        reply: SyncSender<Option<CheckpointResult>>,
    },
}

pub(crate) struct SiblingWriterCancel {
    flag: AtomicBool,
    interrupt: InterruptHandle,
}

impl SiblingWriterCancel {
    pub(crate) fn cancel_and_interrupt(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.interrupt.interrupt();
    }

    fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

pub(crate) struct SiblingWriterHandle {
    sender: Sender<WriterCommand>,
    join: Option<JoinHandle<()>>,
    cancel: Arc<SiblingWriterCancel>,
}

impl SiblingWriterHandle {
    pub(crate) fn spawn(
        shared: &Arc<Shared>,
        schema: &Arc<dyn SchemaHook>,
    ) -> Result<Self, CacheError> {
        let conn = CountedSiblingConn::open(
            &shared.path,
            ConnRole::Writer,
            &shared.config,
            &shared.counters,
        )?;
        ensure_sibling_schema(conn.conn(), schema.as_ref())?;
        let cancel = Arc::new(SiblingWriterCancel {
            flag: AtomicBool::new(false),
            interrupt: conn.conn().get_interrupt_handle(),
        });
        let (sender, receiver) = mpsc::channel();
        let thread_shared = Arc::clone(shared);
        let thread_cancel = Arc::clone(&cancel);
        let join = thread::Builder::new()
            .name("goat2-sibling-store-writer".into())
            .spawn(move || run_writer(conn, receiver, &thread_shared, &thread_cancel))?;
        Ok(Self {
            sender,
            join: Some(join),
            cancel,
        })
    }

    pub(crate) fn sender(&self) -> Sender<WriterCommand> {
        self.sender.clone()
    }

    pub(crate) fn canceller(&self) -> Arc<SiblingWriterCancel> {
        Arc::clone(&self.cancel)
    }

    /// Bounded close matching `conversations.sqlite` (`writer.rs:108`): runs `TRUNCATE` checkpoint
    /// only while time remains before `deadline`; once `deadline` elapses, cancels and interrupts
    /// the writer connection until it closes so iOS suspension never blocks unboundedly (`0xdead10cc`).
    pub(crate) fn close(mut self, checkpoint: bool, deadline: Instant) -> Option<CheckpointResult> {
        let (reply, result) = mpsc::sync_channel(1);
        let ckpt = if self
            .sender
            .send(WriterCommand::Close { checkpoint, reply })
            .is_ok()
        {
            loop {
                let now = Instant::now();
                let wait = if now >= deadline {
                    self.cancel.cancel_and_interrupt();
                    CLOSE_REINTERRUPT_EVERY
                } else {
                    deadline - now
                };
                match result.recv_timeout(wait) {
                    Ok(checkpoint) => break checkpoint,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break None,
                }
            }
        } else {
            None
        };
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        ckpt
    }
}

fn run_writer(
    conn: CountedSiblingConn,
    receiver: Receiver<WriterCommand>,
    shared: &Shared,
    cancel: &SiblingWriterCancel,
) {
    let wal = wal_path(&shared.path);
    let limit = u64::try_from(shared.config.journal_size_limit_bytes).ok();
    let mut since_checkpoint = 0u32;
    for cmd in receiver {
        match cmd {
            WriterCommand::Write {
                generation,
                durable_sync,
                op,
                reply,
            } => {
                let result = panic::catch_unwind(AssertUnwindSafe(|| {
                    execute_write(&conn, shared, cancel, generation, durable_sync, op)
                }))
                .unwrap_or(Err(CacheError::WriterGone));
                if !conn.conn().is_autocommit() {
                    let _ = conn.conn().execute_batch("ROLLBACK");
                }
                let committed = result.is_ok();
                shared.write_finished(result.as_ref().err());
                let _ = reply.send(result);
                if committed {
                    since_checkpoint += 1;
                }
                if !committed || cancel.is_cancelled() {
                    continue;
                }
                if limit.is_some_and(|cap| wal_bytes(&wal) > cap) {
                    since_checkpoint = 0;
                    let _ = truncate_checkpoint(&conn, shared);
                } else if since_checkpoint >= CHECKPOINT_EVERY {
                    since_checkpoint = 0;
                    let _ = passive_checkpoint(&conn);
                }
            }
            WriterCommand::TrimMemory { reply } => {
                let res = if cancel.is_cancelled() {
                    Err(CacheError::Interrupted)
                } else {
                    let _ = truncate_checkpoint(&conn, shared);
                    conn.conn()
                        .execute_batch("PRAGMA shrink_memory;")
                        .map_err(CacheError::from)
                };
                since_checkpoint = 0;
                let _ = reply.send(res);
            }
            WriterCommand::Close { checkpoint, reply } => {
                let ckpt = (checkpoint && !cancel.is_cancelled())
                    .then(|| truncate_checkpoint(&conn, shared))
                    .flatten();
                drop(conn);
                let _ = reply.send(ckpt);
                return;
            }
        }
    }
}

/// RAII guard restoring `PRAGMA synchronous = NORMAL` after a `FULL`-synced durable commit.
struct FullSyncGuard<'a> {
    conn: &'a Connection,
}

impl Drop for FullSyncGuard<'_> {
    fn drop(&mut self) {
        let _ = self.conn.pragma_update(None, "synchronous", "NORMAL");
    }
}

fn execute_write(
    conn: &CountedSiblingConn,
    shared: &Shared,
    cancel: &SiblingWriterCancel,
    generation: u64,
    durable_sync: bool,
    op: WriteOp,
) -> Result<Box<dyn Any + Send>, CacheError> {
    let started = Instant::now();
    let mut op = Some(op);
    let _sync_guard = if durable_sync {
        conn.conn().pragma_update(None, "synchronous", "FULL")?;
        Some(FullSyncGuard { conn: conn.conn() })
    } else {
        None
    };
    loop {
        if cancel.is_cancelled() {
            return Err(CacheError::Interrupted);
        }
        let current = shared.epoch();
        if current != generation {
            return Err(CacheError::StaleGeneration {
                submitted: generation,
                current,
            });
        }
        let c = conn.conn();
        let _tx_guard = SiblingTxGuard::new(&shared.counters);
        let attempt = Instant::now();
        let tx = match Transaction::new_unchecked(c, TransactionBehavior::Immediate) {
            Ok(tx) => tx,
            Err(err) => {
                let cache_err = CacheError::from(err);
                if is_busy(&cache_err) {
                    let waited = started.elapsed();
                    if waited >= shared.config.write_retry_budget {
                        return Err(CacheError::Busy {
                            waited_ms: u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
                        });
                    }
                    if attempt.elapsed() < Duration::from_millis(1) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    continue;
                }
                return Err(cache_err);
            }
        };
        let Some(func) = op.take() else {
            return Err(CacheError::WriterGone);
        };
        let out = func(c);
        match out {
            Ok(value) => {
                if cancel.is_cancelled() {
                    drop(tx);
                    return Err(CacheError::Interrupted);
                }
                {
                    let _gate = shared.lock_epoch_gate();
                    let current = shared.epoch();
                    if current != generation {
                        drop(tx);
                        return Err(CacheError::StaleGeneration {
                            submitted: generation,
                            current,
                        });
                    }
                    if let Err(err) = tx.commit() {
                        if !c.is_autocommit() {
                            let _ = c.execute_batch("ROLLBACK");
                        }
                        return Err(CacheError::from(err));
                    }
                    shared.record_commit();
                }
                // Release epoch_gate BEFORE optional passive checkpoint so lifecycle transitions never block behind checkpoint I/O.
                if durable_sync && !cancel.is_cancelled() {
                    let _ = passive_checkpoint(conn);
                }
                return Ok(value);
            }
            Err(err) => {
                drop(tx);
                if !c.is_autocommit() {
                    let _ = c.execute_batch("ROLLBACK");
                }
                return Err(err);
            }
        }
    }
}

fn passive_checkpoint(conn: &CountedSiblingConn) -> Option<CheckpointResult> {
    run_checkpoint(conn, "PRAGMA wal_checkpoint(PASSIVE)")
}

/// `wal_checkpoint(TRUNCATE)` with zero busy timeout so a reader never stalls close/trim.
fn truncate_checkpoint(conn: &CountedSiblingConn, shared: &Shared) -> Option<CheckpointResult> {
    let c = conn.conn();
    c.busy_timeout(Duration::ZERO).ok()?;
    let result = run_checkpoint(conn, "PRAGMA wal_checkpoint(TRUNCATE)");
    let _ = c.busy_timeout(shared.config.busy_timeout);
    result
}

fn run_checkpoint(conn: &CountedSiblingConn, sql: &str) -> Option<CheckpointResult> {
    conn.conn()
        .query_row(sql, [], |row| {
            let busy: i64 = row.get(0)?;
            let log_frames: i64 = row.get(1)?;
            let checkpointed_frames: i64 = row.get(2)?;
            Ok(CheckpointResult {
                complete: busy == 0 && log_frames >= 0 && log_frames == checkpointed_frames,
                log_frames,
                checkpointed_frames,
            })
        })
        .ok()
}

fn wal_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_os_string();
    name.push("-wal");
    PathBuf::from(name)
}

fn wal_bytes(wal: &Path) -> u64 {
    std::fs::metadata(wal).map_or(0, |m| m.len())
}
