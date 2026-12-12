//! The single writer actor: one dedicated OS thread (never an async runtime worker) owns the only read-write
//! connection and runs one short `BEGIN IMMEDIATE` transaction per queued write.

use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusqlite::{InterruptHandle, Transaction, TransactionBehavior};

use crate::cache::Shared;
use crate::connection::{CountedConnection, Role, TxCount};
use crate::error::{CacheError, is_busy};
use crate::model::{CacheWrite, WriteReceipt};
use crate::{CheckpointResult, store};

/// Commits between two PASSIVE checkpoints run by the writer outside any transaction and outside the epoch gate
/// (SQLite's own auto-checkpoint is off, see connection.rs). Small writes keep the WAL to a few hundred pages.
const CHECKPOINT_EVERY: u32 = 128;

pub(crate) enum Command {
    Write {
        generation: u64,
        op: CacheWrite,
        reply: SyncSender<Result<WriteReceipt, CacheError>>,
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

    /// Optionally runs a PASSIVE checkpoint, closes the connection and joins the thread. Returns after the
    /// connection is closed.
    pub(crate) fn close(mut self, checkpoint: bool) -> Option<CheckpointResult> {
        let (reply, result) = mpsc::sync_channel(1);
        let checkpoint = if self
            .sender
            .send(Command::Close { checkpoint, reply })
            .is_ok()
        {
            result.recv().ok().flatten()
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
                    since_checkpoint += 1;
                }
                // After the reply, so no admitted write waits for it; a drain that expires interrupts it.
                if since_checkpoint >= CHECKPOINT_EVERY && !cancel.is_cancelled() {
                    since_checkpoint = 0;
                    let _ = passive_checkpoint(&conn);
                }
            }
            Command::Close { checkpoint, reply } => {
                let result = (checkpoint && !cancel.is_cancelled())
                    .then(|| passive_checkpoint(&conn))
                    .flatten();
                drop(conn);
                let _ = reply.send(result);
                return;
            }
        }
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

fn passive_checkpoint(conn: &CountedConnection) -> Option<CheckpointResult> {
    conn.conn()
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
        .ok()
}
