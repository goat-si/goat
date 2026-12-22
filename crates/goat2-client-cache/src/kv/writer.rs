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
use crate::kv::engine::{Shared, SiblingDbEngine};
use crate::kv::ops::{self, KvSealFence, SealedKvEntry};
use crate::sibling_store::{SchemaHook, configure_sibling_wal_connection, ensure_sibling_schema};
use crate::{CacheConfig, CheckpointResult, ReadClass, WriteClass};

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
                    // Before the checkpoint, which then cuts the file to its new length. Busy or
                    // interrupted leaves the free pages for the next trim.
                    let _ = incremental_vacuum(conn.conn());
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

/// Hands free pages back to the file system, one page per step. Does nothing for a file made before
/// `auto_vacuum = INCREMENTAL` was set.
fn incremental_vacuum(conn: &Connection) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("PRAGMA incremental_vacuum")?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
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

impl SiblingDbEngine {
    /// Writes a sealed, account/pairing-fenced volatile KV entry with TTL (defaults to 7 days)
    /// inside a single `BEGIN IMMEDIATE` transaction on the `0xdead10cc`-safe writer thread.
    #[allow(clippy::too_many_arguments)] // -- mirrors explicit generation/class/KV args on SiblingShellStore
    pub fn kv_set_with_ttl(
        &self,
        generation: u64,
        class: WriteClass,
        namespace: String,
        key: String,
        value: String,
        fence: KvSealFence,
        now_ms: i64,
        ttl_ms: Option<i64>,
    ) -> Result<i64, CacheError> {
        self.write(generation, class, move |conn| {
            ops::kv_set_with_ttl(conn, &namespace, &key, &value, &fence, now_ms, ttl_ms)
        })
    }

    /// Reads and verifies a sealed KV entry (TTL + account/pairing/environment fence) on a pooled
    /// `query_only` reader connection. Fails closed (`Ok(None)`) on expiry or fence mismatch.
    pub fn kv_get_valid(
        &self,
        generation: u64,
        class: ReadClass,
        namespace: &str,
        key: &str,
        expected_fence: &KvSealFence,
        now_ms: i64,
    ) -> Result<Option<SealedKvEntry>, CacheError> {
        self.read(generation, class, |conn| {
            ops::kv_get_valid(conn, namespace, key, expected_fence, now_ms)
        })
    }

    /// Purges all volatile environment-scoped KV entries for `environment_id` (optionally scoped
    /// to one non-protected `namespace`) inside one writer transaction.
    pub fn kv_purge_environment_prefix(
        &self,
        generation: u64,
        class: WriteClass,
        namespace: Option<String>,
        environment_id: String,
    ) -> Result<u64, CacheError> {
        self.write(generation, class, move |conn| {
            ops::kv_purge_environment_prefix(conn, namespace.as_deref(), &environment_id)
        })
    }
}

#[cfg(test)]
mod sealed_writer_tests {
    use std::sync::Arc;

    use rusqlite::Connection;

    use crate::kv::engine::SiblingDbEngine;
    use crate::kv::kv_schema_sql;
    use crate::kv::ops::{DEFAULT_SEALED_KV_TTL_MS, KvSealFence};
    use crate::sibling_store::{SHELL_STORE_FILENAME, SchemaHook};
    use crate::{
        CacheConfig, CacheError, LifecycleOutcome, Phase, QuiesceOutcome, ReadClass, WriteClass,
    };

    struct TestKvSchema;

    impl SchemaHook for TestKvSchema {
        fn schema_version(&self) -> i64 {
            1
        }
        fn apply_schema(&self, conn: &Connection) -> Result<(), CacheError> {
            conn.execute_batch(kv_schema_sql())?;
            Ok(())
        }
    }

    #[test]
    fn sibling_engine_sealed_kv_roundtrip_purge_and_suspension_lifecycle() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = SiblingDbEngine::open_lazy(
            dir.path().join(SHELL_STORE_FILENAME),
            1,
            CacheConfig::default(),
            Arc::new(TestKvSchema),
        );
        let f_env1 = KvSealFence {
            account_id: "acct-live".into(),
            pairing_id: "pair-v1".into(),
            environment_id: "env-studio".into(),
        };
        let f_env2 = KvSealFence {
            account_id: "acct-live".into(),
            pairing_id: "pair-v1".into(),
            environment_id: "env-laptop".into(),
        };
        let t0 = 1_750_000_000_000i64;

        let exp = engine
            .kv_set_with_ttl(
                1,
                WriteClass::Optional,
                "bot_roster".into(),
                "summary".into(),
                r#"[{"id":"bot-1"}]"#.into(),
                f_env1.clone(),
                t0,
                None,
            )
            .expect("write bot roster");
        assert_eq!(exp, t0 + DEFAULT_SEALED_KV_TTL_MS);

        engine
            .kv_set_with_ttl(
                1,
                WriteClass::Optional,
                "artifacts".into(),
                "doc-1".into(),
                "artifact-body".into(),
                f_env2.clone(),
                t0,
                Some(120_000),
            )
            .expect("write env2 artifact");

        // Pause admits Required reads, refuses Optional writes.
        assert_eq!(engine.pause_writes(1), LifecycleOutcome::Applied);
        assert!(matches!(
            engine.kv_set_with_ttl(
                1,
                WriteClass::Optional,
                "pr_cache".into(),
                "pr-1".into(),
                "{}".into(),
                f_env1.clone(),
                t0,
                None,
            ),
            Err(CacheError::Paused)
        ));
        let hit = engine
            .kv_get_valid(
                1,
                ReadClass::Required,
                "bot_roster",
                "summary",
                &f_env1,
                t0 + 5,
            )
            .expect("required read while paused")
            .expect("entry present");
        assert_eq!(hit.value, r#"[{"id":"bot-1"}]"#);

        // Quiesce closes all connections (0xdead10cc invariant).
        let report = engine.quiesce_and_close(1, 200);
        assert_eq!(report.outcome, QuiesceOutcome::Closed);
        assert_eq!(engine.open_connection_count(), 0);
        assert_eq!(engine.phase(), Phase::Quiescent);

        // Resume advances generation; stale generation fails.
        assert_eq!(engine.resume_writes(2), LifecycleOutcome::Applied);
        assert!(matches!(
            engine.kv_get_valid(
                1,
                ReadClass::Required,
                "bot_roster",
                "summary",
                &f_env1,
                t0 + 10
            ),
            Err(CacheError::StaleGeneration { .. })
        ));

        // Reopen lazily on generation 2, verify fence & purge for env1 only.
        let wrong_pairing = KvSealFence {
            account_id: "acct-live".into(),
            pairing_id: "pair-v2".into(),
            environment_id: "env-studio".into(),
        };
        assert!(
            engine
                .kv_get_valid(
                    2,
                    ReadClass::Required,
                    "bot_roster",
                    "summary",
                    &wrong_pairing,
                    t0 + 10
                )
                .expect("wrong pairing")
                .is_none()
        );
        assert_eq!(
            engine
                .kv_purge_environment_prefix(2, WriteClass::Essential, None, "env-studio".into())
                .expect("purge env1"),
            1
        );
        assert!(
            engine
                .kv_get_valid(
                    2,
                    ReadClass::Required,
                    "bot_roster",
                    "summary",
                    &f_env1,
                    t0 + 10
                )
                .expect("env1 purged")
                .is_none()
        );
        assert!(
            engine
                .kv_get_valid(
                    2,
                    ReadClass::Required,
                    "artifacts",
                    "doc-1",
                    &f_env2,
                    t0 + 10
                )
                .expect("env2 preserved")
                .is_some()
        );
    }

    fn mem_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(kv_schema_sql()).expect("kv schema");
        conn
    }

    fn fence(account: &str, pairing: &str, env: &str) -> KvSealFence {
        KvSealFence {
            account_id: account.into(),
            pairing_id: pairing.into(),
            environment_id: env.into(),
        }
    }

    #[test]
    fn sealed_kv_default_7d_ttl_roundtrip_and_exact_expiry_boundary() {
        let conn = mem_conn();
        let f = fence("acct-1", "pair-1", "env-mbp");
        let t0 = 1_700_000_000_000i64;
        let exp = crate::kv::ops::kv_set_with_ttl(
            &conn,
            "artifacts",
            "art-42",
            r#"{"title":"Spec"}"#,
            &f,
            t0,
            None,
        )
        .expect("set sealed artifact");
        assert_eq!(exp, t0 + DEFAULT_SEALED_KV_TTL_MS);
        assert_eq!(DEFAULT_SEALED_KV_TTL_MS, 7 * 24 * 60 * 60 * 1000);

        let hit = crate::kv::ops::kv_get_valid(&conn, "artifacts", "art-42", &f, exp - 1)
            .expect("get before expiry")
            .expect("live entry");
        assert_eq!(hit.value, r#"{"title":"Spec"}"#);
        assert_eq!(hit.updated_at_ms, t0);
        assert_eq!(hit.expires_at_ms, exp);
        assert_eq!(hit.fence, f);
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "artifacts", "art-42", &f, exp)
                .expect("get at exact expiry")
                .is_none()
        );
        assert_eq!(
            crate::kv::ops::purge_expired(&conn, exp).expect("purge expired"),
            1
        );
    }

    #[test]
    fn sealed_kv_enforces_account_pairing_and_environment_fence_fail_closed() {
        let conn = mem_conn();
        let owner = fence("acct-A", "pair-1", "env-mac");
        let t0 = 5_000i64;
        crate::kv::ops::kv_set_with_ttl(
            &conn,
            "pr_cache",
            "pr:123",
            r#"{"number":123}"#,
            &owner,
            t0,
            Some(60_000),
        )
        .expect("set pr");

        for bad in [
            fence("acct-B", "pair-1", "env-mac"),
            fence("acct-A", "pair-2", "env-mac"),
            fence("acct-A", "pair-1", "env-linux"),
        ] {
            assert!(
                crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:123", &bad, t0 + 1)
                    .expect("wrong fence")
                    .is_none()
            );
        }

        let scoped =
            crate::kv::ops::scoped_environment_key("env-mac", "pr:123").expect("scoped key");
        conn.execute(
            "UPDATE kv_entries SET value = '{\"raw\":true}' WHERE namespace = 'pr_cache' AND key = ?1",
            rusqlite::params![scoped],
        )
        .expect("tamper unsealed");
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:123", &owner, t0 + 1)
                .expect("unsealed fails closed")
                .is_none()
        );

        crate::kv::ops::kv_set_with_ttl(
            &conn,
            "pr_cache",
            "pr:123",
            "ok",
            &owner,
            t0,
            Some(60_000),
        )
        .expect("re-set");
        conn.execute(
            "UPDATE kv_entries SET expires_at_ms = NULL WHERE namespace = 'pr_cache' AND key = ?1",
            rusqlite::params![scoped],
        )
        .expect("clear expires_at_ms");
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:123", &owner, t0 + 1)
                .expect("null ttl fails closed")
                .is_none()
        );

        // Tamper: durable = 1 row is rejected by kv_get_valid (strict volatile isolation).
        crate::kv::ops::kv_set_with_ttl(
            &conn,
            "pr_cache",
            "pr:123",
            "ok",
            &owner,
            t0,
            Some(60_000),
        )
        .expect("re-set");
        conn.execute(
            "UPDATE kv_entries SET durable = 1 WHERE namespace = 'pr_cache' AND key = ?1",
            rusqlite::params![scoped],
        )
        .expect("mark durable");
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:123", &owner, t0 + 1)
                .expect("durable row rejected")
                .is_none()
        );

        // Tamper: TTL exceeding MAX_SEALED_KV_TTL_MS or severe backward clock skew fails closed.
        crate::kv::ops::kv_set_with_ttl(
            &conn,
            "pr_cache",
            "pr:123",
            "ok",
            &owner,
            t0,
            Some(60_000),
        )
        .expect("re-set");
        let far_future = t0 + crate::kv::ops::MAX_SEALED_KV_TTL_MS + 10;
        let forged = serde_json::json!({
            "v": 1, "namespace": "pr_cache", "key": "pr:123",
            "accountId": "acct-A", "pairingId": "pair-1", "environmentId": "env-mac",
            "expiresAtMs": far_future, "payload": "forged"
        })
        .to_string();
        conn.execute(
            "UPDATE kv_entries SET value = ?1, expires_at_ms = ?2 WHERE namespace = 'pr_cache' AND key = ?3",
            rusqlite::params![forged, far_future, scoped],
        )
        .expect("forge far future");
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:123", &owner, t0 + 1)
                .expect("tampered TTL ceiling fails closed")
                .is_none()
        );
    }

    #[test]
    fn sealed_kv_purge_environment_prefix_isolates_similar_env_ids_and_preserves_durable() {
        let conn = mem_conn();
        let f_mac = fence("acct-1", "pair-1", "mac");
        let f_mac2 = fence("acct-1", "pair-1", "mac:2");
        let f_wild = fence("acct-1", "pair-1", "100%_env");
        let t0 = 1_000i64;

        for (ns, k, v, f) in [
            ("pr_cache", "pr:1", "p1", &f_mac),
            ("artifacts", "a:1", "art1", &f_mac),
            ("bot_roster", "bots", "[1]", &f_mac),
            ("pr_cache", "pr:2", "p2", &f_mac2),
            ("bot_roster", "bots", "[2]", &f_mac2),
            ("artifacts", "a:wild", "w", &f_wild),
        ] {
            crate::kv::ops::kv_set_with_ttl(&conn, ns, k, v, f, t0, None).expect("seed");
        }

        let durable_key = crate::kv::ops::scoped_environment_key("mac", "pinned").expect("scoped");
        for (ns, dur) in [
            ("artifacts", crate::kv::KvDurability::Durable),
            ("preferences", crate::kv::KvDurability::Volatile),
        ] {
            crate::kv::ops::set(
                &conn,
                &crate::kv::KvWrite {
                    namespace: ns.into(),
                    key: durable_key.clone(),
                    value: "keep".into(),
                    durability: dur,
                    expires_at_ms: None,
                    updated_at_ms: t0,
                },
            )
            .expect("seed durable");
        }

        assert_eq!(
            crate::kv::ops::kv_purge_environment_prefix(&conn, Some("pr_cache"), "mac")
                .expect("purge pr_cache"),
            1
        );
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:1", &f_mac, t0 + 1)
                .expect("gone")
                .is_none()
        );
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "artifacts", "a:1", &f_mac, t0 + 1)
                .expect("still there")
                .is_some()
        );
        assert_eq!(
            crate::kv::ops::kv_purge_environment_prefix(&conn, None, "mac").expect("purge all mac"),
            2
        );
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "pr_cache", "pr:2", &f_mac2, t0 + 1)
                .expect("mac:2 intact")
                .is_some()
        );
        assert!(
            crate::kv::ops::kv_get_valid(&conn, "artifacts", "a:wild", &f_wild, t0 + 1)
                .expect("wild intact")
                .is_some()
        );
        assert!(
            crate::kv::ops::get(&conn, "artifacts", &durable_key, t0 + 1)
                .expect("durable kept")
                .is_some()
        );
        assert!(
            crate::kv::ops::get(&conn, "preferences", &durable_key, t0 + 1)
                .expect("pref kept")
                .is_some()
        );
    }

    #[test]
    fn sealed_kv_rejects_invalid_inputs_protected_namespaces_and_ttl_bounds() {
        let conn = mem_conn();
        let valid = fence("acct-1", "pair-1", "env-1");
        let max_ttl = crate::kv::ops::MAX_SEALED_KV_TTL_MS;
        for res in [
            crate::kv::ops::kv_set_with_ttl(&conn, "cutover", "k", "v", &valid, 10, None),
            crate::kv::ops::kv_set_with_ttl(&conn, "preferences", "k", "v", &valid, 10, None),
            crate::kv::ops::kv_set_with_ttl(
                &conn,
                "artifacts",
                "k",
                "v",
                &fence("", "p", "e"),
                10,
                None,
            ),
            crate::kv::ops::kv_set_with_ttl(
                &conn,
                "artifacts",
                "k",
                "v",
                &fence("a", "p\n1", "e"),
                10,
                None,
            ),
            crate::kv::ops::kv_set_with_ttl(&conn, "artifacts", "k", "v", &valid, 10, Some(0)),
            crate::kv::ops::kv_set_with_ttl(
                &conn,
                "artifacts",
                "k",
                "v",
                &valid,
                10,
                Some(max_ttl + 1),
            ),
            crate::kv::ops::kv_set_with_ttl(&conn, "artifacts", "k", "v", &valid, i64::MAX, None),
        ] {
            assert!(matches!(res, Err(CacheError::InvalidInput(_))));
        }
        assert!(matches!(
            crate::kv::ops::kv_purge_environment_prefix(&conn, Some("cutover"), "env-1"),
            Err(CacheError::InvalidInput(_))
        ));
        assert!(matches!(
            crate::kv::ops::kv_purge_environment_prefix(&conn, Some("preferences"), "env-1"),
            Err(CacheError::InvalidInput(_))
        ));
    }
}
