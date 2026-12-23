//! The single writer actor: one dedicated OS thread (never an async runtime worker) owns the only read-write
//! connection and runs one short `BEGIN IMMEDIATE` transaction per queued write.

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusqlite::{InterruptHandle, Transaction, TransactionBehavior};

use crate::cache::Shared;
use crate::connection::{CountedConnection, Counters, Role, TxCount};
use crate::error::{CacheError, is_busy};
use crate::model::{CacheWrite, WriteReceipt};
use crate::{CheckpointResult, TrimReport, store};

/// Commits between two PASSIVE checkpoints run by the writer outside any transaction and outside the epoch gate
/// (SQLite's own auto-checkpoint is off, see connection.rs). Small writes keep the WAL to a few hundred pages.
const CHECKPOINT_EVERY: u32 = 128;

/// SQLite `PRAGMA auto_vacuum` value of INCREMENTAL.
const AUTO_VACUUM_INCREMENTAL: i64 = 2;
/// Past the close deadline, the writer is interrupted again this often until its connection is closed (an interrupt
/// that lands between two statements is cleared when the next one starts).
const REINTERRUPT_EVERY: Duration = Duration::from_millis(5);

pub(crate) enum Command {
    Write {
        generation: u64,
        op: CacheWrite,
        reply: SyncSender<Result<WriteReceipt, CacheError>>,
    },
    /// A read used this thread: refresh its place in the eviction order. Nobody waits for it, and a database another
    /// process holds is left alone.
    Touch { generation: u64, scope: String },
    /// Memory pressure: free pages, reset and truncate the WAL, and release SQLite's spare heap. `None` when the
    /// writer was cancelled before it ran.
    Trim {
        reply: SyncSender<Option<TrimReport>>,
    },
    Close {
        checkpoint: bool,
        reply: SyncSender<Option<CheckpointResult>>,
    },
}

pub(crate) struct WriterHandle {
    sender: Sender<Command>,
    join: Option<JoinHandle<()>>,
    cancel: Arc<WriterCancel>,
}

/// Stops the writer's current and queued work: the flag fails every write not yet committed (queued ones, one
/// waiting on another process's lock, one between statements) and skips the close-time checkpoint; the interrupt
/// ends the statement running now (a write or the PASSIVE checkpoint itself).
pub(crate) struct WriterCancel {
    flag: AtomicBool,
    interrupt: InterruptHandle,
}

impl WriterCancel {
    pub(crate) fn cancel_and_interrupt(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.interrupt.interrupt();
    }

    fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

impl WriterHandle {
    /// Opens the writer connection on the calling thread (so open errors return here), then hands it to the
    /// writer thread.
    pub(crate) fn spawn(shared: &Arc<Shared>) -> Result<Self, CacheError> {
        let conn =
            CountedConnection::open(&shared.path, Role::Writer, &shared.config, &shared.counters)?;
        store::ensure_schema(conn.conn())?;
        let cancel = Arc::new(WriterCancel {
            flag: AtomicBool::new(false),
            interrupt: conn.conn().get_interrupt_handle(),
        });
        let (sender, receiver) = mpsc::channel();
        let thread_shared = Arc::clone(shared);
        let thread_cancel = Arc::clone(&cancel);
        let join = thread::Builder::new()
            .name("goat2-client-cache-writer".into())
            .spawn(move || run(conn, receiver, &thread_shared, &thread_cancel))?;
        Ok(WriterHandle {
            sender,
            join: Some(join),
            cancel,
        })
    }

    pub(crate) fn sender(&self) -> Sender<Command> {
        self.sender.clone()
    }

    pub(crate) fn canceller(&self) -> Arc<WriterCancel> {
        Arc::clone(&self.cancel)
    }

    /// Optionally runs a TRUNCATE checkpoint (never waiting on a reader), closes the connection and joins the thread.
    /// Returns after the connection is closed. The writer may still be running a checkpoint it started after replying
    /// to the last write (no drain waits for that one): at `deadline` it is cancelled (the close checkpoint is skipped)
    /// and interrupted until it closes, so a background drain never outlives its budget by more than one interrupt.
    pub(crate) fn close(mut self, checkpoint: bool, deadline: Instant) -> Option<CheckpointResult> {
        let (reply, result) = mpsc::sync_channel(1);
        let checkpoint = if self
            .sender
            .send(Command::Close { checkpoint, reply })
            .is_ok()
        {
            loop {
                let now = Instant::now();
                let wait = if now >= deadline {
                    self.cancel.cancel_and_interrupt();
                    REINTERRUPT_EVERY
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
            // A writer that panicked already dropped (closed) its connection while unwinding.
            let _ = join.join();
        }
        checkpoint
    }
}

fn run(
    conn: CountedConnection,
    receiver: Receiver<Command>,
    shared: &Shared,
    cancel: &WriterCancel,
) {
    let mut since_checkpoint = 0u32;
    let wal = wal_path(&shared.path);
    let limit = u64::try_from(shared.config.journal_size_limit_bytes).ok();
    for command in receiver {
        match command {
            Command::Write {
                generation,
                op,
                reply,
            } => {
                // A panic inside one write must still release its admission (a drain waits for it): report it as
                // a stopped writer and keep serving. The transaction was rolled back by the unwinding guard or the
                // explicit ROLLBACK below.
                let result = panic::catch_unwind(AssertUnwindSafe(|| {
                    execute(&conn, shared, cancel, generation, &op)
                }))
                .unwrap_or(Err(CacheError::WriterGone));
                if !conn.conn().is_autocommit() {
                    let _ = conn.conn().execute_batch("ROLLBACK");
                }
                let committed = result.is_ok();
                shared.write_finished(&result);
                let _ = reply.send(result);
                if committed {
                    after_commit(&conn, shared, cancel, &wal, limit, &mut since_checkpoint);
                }
            }
            Command::Touch { generation, scope } => {
                let op = CacheWrite::TouchThread { scope };
                let committed = panic::catch_unwind(AssertUnwindSafe(|| {
                    !cancel.is_cancelled()
                        && transact(&conn, shared, cancel, generation, &op).is_ok()
                }))
                .unwrap_or(false);
                if !conn.conn().is_autocommit() {
                    let _ = conn.conn().execute_batch("ROLLBACK");
                }
                shared.maintenance_finished();
                if committed {
                    after_commit(&conn, shared, cancel, &wal, limit, &mut since_checkpoint);
                }
            }
            Command::Trim { reply } => {
                // As for a write: a panic must still release the admission, or a drain would wait on it forever.
                let report = panic::catch_unwind(AssertUnwindSafe(|| {
                    (!cancel.is_cancelled()).then(|| trim(&conn, shared, &wal))
                }))
                .ok()
                .flatten();
                if !conn.conn().is_autocommit() {
                    let _ = conn.conn().execute_batch("ROLLBACK");
                }
                since_checkpoint = 0;
                shared.maintenance_finished();
                let _ = reply.send(report);
            }
            Command::Close { checkpoint, reply } => {
                // Every reader of this cache is closed by now (Inner::close drops them first), so only another
                // process can still hold WAL frames; TRUNCATE then reports busy instead of waiting.
                let result = (checkpoint && !cancel.is_cancelled())
                    .then(|| truncate_checkpoint(&conn, shared))
                    .flatten();
                drop(conn);
                let _ = reply.send(result);
                return;
            }
        }
    }
}

/// Checkpoints a committed transaction leaves behind. It runs after the reply, so no admitted write waits for it; a drain
/// that expires interrupts it. A PASSIVE checkpoint copies frames back but never shrinks the persisted -wal file, and
/// SQLite cuts it to journal_size_limit only when a later write can restart the log: a large baseline or a reader that
/// pinned the log let it grow without bound. Past the limit, TRUNCATE resets it to zero bytes.
fn after_commit(
    conn: &CountedConnection,
    shared: &Shared,
    cancel: &WriterCancel,
    wal: &Path,
    limit: Option<u64>,
    since_checkpoint: &mut u32,
) {
    *since_checkpoint += 1;
    #[cfg(test)]
    shared.run_maintenance_hook(&|| cancel.is_cancelled());
    if cancel.is_cancelled() {
        return;
    }
    if limit.is_some_and(|limit| wal_bytes(wal) > limit) {
        *since_checkpoint = 0;
        let _ = truncate_checkpoint(conn, shared);
    } else if *since_checkpoint >= CHECKPOINT_EVERY {
        *since_checkpoint = 0;
        let _ = passive_checkpoint(conn, &shared.counters);
    }
}

fn execute(
    conn: &CountedConnection,
    shared: &Shared,
    cancel: &WriterCancel,
    generation: u64,
    op: &CacheWrite,
) -> Result<WriteReceipt, CacheError> {
    let started = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(CacheError::Interrupted);
        }
        // Cheap early refusal; the binding check is the one taken with COMMIT in `transact`.
        let current = shared.epoch();
        if current != generation {
            return Err(CacheError::StaleGeneration {
                submitted: generation,
                current,
            });
        }
        let attempt = Instant::now();
        match transact(conn, shared, cancel, generation, op) {
            Err(err) if is_busy(&err) => {
                // Another process holds the write lock; BEGIN IMMEDIATE already waited busy_timeout. Retry while
                // still admitted (the cancel flag ends this at the quiesce deadline) and within the retry budget.
                let waited = started.elapsed();
                if waited >= shared.config.write_retry_budget {
                    return Err(CacheError::Busy {
                        waited_ms: u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
                    });
                }
                if attempt.elapsed() < Duration::from_millis(1) {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            other => return other,
        }
    }
}

fn transact(
    conn: &CountedConnection,
    shared: &Shared,
    cancel: &WriterCancel,
    generation: u64,
    op: &CacheWrite,
) -> Result<WriteReceipt, CacheError> {
    let c = conn.conn();
    // Declared before the transaction so it is dropped after the rollback or commit.
    let _counted = TxCount::new(&shared.counters);
    let result = (|| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        let begun = Instant::now();
        let mut between_ops = || {
            if cancel.is_cancelled() {
                return Err(CacheError::Interrupted);
            }
            #[cfg(test)]
            shared.run_tx_hook();
            if cancel.is_cancelled() {
                return Err(CacheError::Interrupted);
            }
            Ok(())
        };
        store::apply(c, op, generation, &mut between_ops)?;
        {
            // The epoch gate is held only for this decision: resume_writes cannot move the epoch between the check
            // and COMMIT, so a write commits only under the generation it was admitted in, and a resume that lands
            // while the transaction runs turns it into StaleGeneration (rolled back when `tx` drops).
            let _gate = shared.lock_epoch_gate();
            let current = shared.epoch();
            if current != generation {
                return Err(CacheError::StaleGeneration {
                    submitted: generation,
                    current,
                });
            }
            tx.commit()?;
        }
        Ok(u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX))
    })();
    if !c.is_autocommit() {
        // An error inside SQLite can leave the transaction open (an interrupted COMMIT); never keep it.
        let _ = c.execute_batch("ROLLBACK");
    }
    let tx_micros = result?;
    shared.record_tx(tx_micros);
    Ok(WriteReceipt {
        generation,
        tx_micros,
    })
}

pub(crate) fn wal_path(db: &Path) -> PathBuf {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

/// Size of the persisted `-wal` file (0 when it does not exist). A stat takes no SQLite lock.
pub(crate) fn wal_bytes(wal: &Path) -> u64 {
    std::fs::metadata(wal).map_or(0, |meta| meta.len())
}

fn passive_checkpoint(conn: &CountedConnection, counters: &Counters) -> Option<CheckpointResult> {
    let result = conn
        .conn()
        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
            // Column 0 (busy) is always 0 for PASSIVE; completeness is the frame counts.
            let log_frames: i64 = row.get(1)?;
            let checkpointed_frames: i64 = row.get(2)?;
            Ok(CheckpointResult {
                complete: log_frames == checkpointed_frames,
                log_frames,
                checkpointed_frames,
            })
        })
        .ok();
    if result.is_some_and(|result| !result.complete) {
        counters
            .incomplete_checkpoints
            .fetch_add(1, Ordering::Relaxed);
    }
    result
}

/// `wal_checkpoint(TRUNCATE)` with no busy handler: when a reader (another process) still uses WAL frames it copies
/// what it can and reports busy at once instead of stalling the writer for busy_timeout. Complete means the WAL was
/// reset and the `-wal` file cut to zero bytes.
fn truncate_checkpoint(conn: &CountedConnection, shared: &Shared) -> Option<CheckpointResult> {
    let c = conn.conn();
    c.busy_timeout(Duration::ZERO).ok()?;
    let result = c
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            let busy: i64 = row.get(0)?;
            let log_frames: i64 = row.get(1)?;
            let checkpointed_frames: i64 = row.get(2)?;
            Ok(CheckpointResult {
                complete: busy == 0 && log_frames == checkpointed_frames,
                log_frames,
                checkpointed_frames,
            })
        })
        .ok();
    // Restoring the busy handler cannot fail for a valid handle; if it did, the next write's BEGIN IMMEDIATE would
    // still report busy (retried by `execute`) rather than wait, which only shortens waits.
    let _ = c.busy_timeout(shared.config.busy_timeout);
    match result {
        Some(result) if result.complete => {
            shared
                .counters
                .wal_truncations
                .fetch_add(1, Ordering::Relaxed);
        }
        _ => {
            shared
                .counters
                .incomplete_checkpoints
                .fetch_add(1, Ordering::Relaxed);
        }
    }
    result
}

/// Memory pressure on the writer thread: hand free pages back to the file system (incremental auto-vacuum), reset
/// and truncate the WAL, and let SQLite release the writer's spare page cache and heap.
fn trim(conn: &CountedConnection, shared: &Shared, wal: &Path) -> TrimReport {
    let c = conn.conn();
    let wal_bytes_before = wal_bytes(wal);
    let freelist = |c: &rusqlite::Connection| -> i64 {
        c.query_row("PRAGMA freelist_count", [], |row| row.get(0))
            .unwrap_or(0)
    };
    let auto_vacuum: i64 = c
        .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .unwrap_or(0);
    let mut vacuumed_pages = 0u64;
    if auto_vacuum == AUTO_VACUUM_INCREMENTAL {
        let before = freelist(c);
        // A write transaction of its own (it only moves pages, so the epoch gate does not apply). Busy or interrupted
        // leaves the free pages for the next trim.
        if before > 0 && incremental_vacuum(c).is_ok() {
            vacuumed_pages = u64::try_from(before - freelist(c)).unwrap_or(0);
        }
    }
    let checkpoint = truncate_checkpoint(conn, shared);
    let _ = c.execute_batch("PRAGMA shrink_memory");
    TrimReport {
        ran: true,
        closed_readers: 0,
        checkpoint,
        vacuumed_pages,
        wal_bytes_before,
        wal_bytes_after: wal_bytes(wal),
    }
}

/// `PRAGMA incremental_vacuum` frees one page per step: step it until it is done.
fn incremental_vacuum(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    let mut stmt = c.prepare("PRAGMA incremental_vacuum")?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}
