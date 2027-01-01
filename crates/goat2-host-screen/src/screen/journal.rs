//! Host-authoritative durable SQLite cell journal (`lineageId` replay, unknown-outcome fencing,
//! and idempotency conflict detection) plus ephemeral redacted script storage for Code Mode
//! (`goat_run`, D-2026-12-01-R §9.5).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_contracts::CodeCellCompletedStep;
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api::{CellAbortBlockedCall, CellAbortSummary};

const MAX_LINEAGES: usize = 256;
const DEFAULT_JOURNAL_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const APPROVAL_GRACE_TTL: Duration = Duration::from_secs(60 * 60);
pub const MAX_RECENT_KEYS: usize = 3;
pub const MAX_ARGS_SUMMARY_BYTES: usize = 512;
pub const KV_MAX_KEY_BYTES: usize = 128;
pub const KV_MAX_VALUE_BYTES: usize = 16 * 1024;
pub const KV_MAX_ENTRIES_PER_THREAD: usize = 64;
pub const KV_MAX_TOTAL_BYTES_PER_THREAD: usize = 128 * 1024;
const KV_MAX_THREADS: i64 = 256;
const JOURNAL_SIZE_LIMIT_BYTES: i64 = 67_108_864;
/// An older `auto_vacuum = NONE` journal up to this size converts with one VACUUM in
/// [CellJournalStore::background_upkeep]. The VACUUM holds the journal lock while it rewrites the
/// file, so the cap keeps that hold short; a larger legacy file keeps its mode.
const AUTO_VACUUM_CONVERSION_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Expired lineages [CellJournalStore::background_upkeep] deletes per lock hold.
const UPKEEP_SWEEP_BATCH: i64 = 16;
/// The connection's busy timeout (`init_conn`), restored after the upkeep's no-wait steps.
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

fn io_to_sqlite_err(err: std::io::Error) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
        Some(err.to_string()),
    )
}

fn ensure_not_symlink_or_special(path: &Path) -> Result<(), std::io::Error> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "journal path must be a regular file (symlinks and special files are refused)",
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn is_sqlite_corruption(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

fn quarantine_corrupt_journal(db_path: &Path) -> Result<PathBuf, std::io::Error> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let dest = sidecar_path(
        db_path,
        &format!(".corrupt-{ts}-{}", uuid::Uuid::new_v4().simple()),
    );
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match std::fs::symlink_metadata(sidecar_path(&dest, suffix)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
            Ok(_) => return Err(std::io::ErrorKind::AlreadyExists.into()),
        }
        ensure_not_symlink_or_special(&sidecar_path(db_path, suffix))?;
    }
    std::fs::rename(db_path, &dest)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = sidecar_path(db_path, suffix);
        let to = sidecar_path(&dest, suffix);
        match std::fs::rename(&from, &to) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = goat2_host_kit::durable_fs::sync_parent_dir(parent);
    }
    Ok(dest)
}

#[cfg(unix)]
fn restrict_file_0600(path: &Path) -> Result<(), std::io::Error> {
    use std::os::unix::fs::PermissionsExt as _;
    ensure_not_symlink_or_special(path)?;
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn harden_sqlite_files(db_path: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        restrict_file_0600(db_path)?;
        restrict_file_0600(&sidecar_path(db_path, "-wal"))?;
        restrict_file_0600(&sidecar_path(db_path, "-shm"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = db_path;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvError {
    pub code: &'static str,
    pub reason: &'static str,
    pub message: String,
    pub effect_started: bool,
}

impl KvError {
    fn new(code: &'static str, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            reason,
            message: message.into(),
            effect_started: false,
        }
    }
    fn storage(error: impl std::fmt::Display) -> Self {
        Self::new(
            "internal",
            "kv_storage_error",
            format!("KV transaction failed: {error}"),
        )
    }
}

pub fn is_valid_kv_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= KV_MAX_KEY_BYTES && !key.bytes().any(|b| b <= 0x1f || b == 0x7f)
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

fn duration_to_ms(d: Duration) -> i64 {
    d.as_millis().min(i64::MAX as u128) as i64
}

/// Deterministic JSON serialization with recursively sorted object keys.
pub fn canonical_json(value: &Value) -> String {
    fn sort_value(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                let mut out = serde_json::Map::with_capacity(entries.len());
                for (k, v) in entries {
                    out.insert(k.clone(), sort_value(v));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sort_value(value)).unwrap_or_else(|_| "null".to_owned())
}

/// Stable hex SHA-256 fingerprint of `(path, canonical_json(args))`.
pub fn step_fingerprint(path: &str, args: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update([0u8]);
    hasher.update(canonical_json(args).as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Host-assigned deterministic idempotency key for step `step_index` in `lineage_id`.
pub fn step_key(lineage_id: &str, step_index: u32) -> String {
    format!("codecell:{lineage_id}:step:{step_index}")
}

/// Truncate `text` to at most `max_bytes` UTF-8 bytes on a valid character boundary, appending
/// `suffix` whenever truncation occurs.
/// Callers MUST redact secrets BEFORE calling this function so truncation never splits a secret.
fn truncate_utf8_with_suffix(text: &str, max_bytes: usize, suffix: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    if max_bytes <= suffix.len() {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let mut end = max_bytes - suffix.len();
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + suffix.len());
    out.push_str(&text[..end]);
    out.push_str(suffix);
    out
}

/// Truncate `text` to at most `max_bytes` UTF-8 bytes on a valid character boundary.
/// Callers MUST redact secrets BEFORE calling this function so truncation never splits a secret.
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    truncate_utf8_with_suffix(text, max_bytes, "...")
}

/// Truncate redacted tool argument summaries to at most `max_bytes` UTF-8 bytes with an explicit
/// `"… (truncated)"` marker so reviewers always know fields were omitted.
pub fn truncate_args_summary(text: &str, max_bytes: usize) -> String {
    truncate_utf8_with_suffix(text, max_bytes, "… (truncated)")
}

/// Outcome of consulting `CellJournalStore` before executing step `step_index`.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplayDecision {
    /// Step already completed with identical `(path, fingerprint)`; return cached result without
    /// re-executing any side effect.
    ReplayHit { result: Value, key: String },
    /// Step already completed with a different path or argument fingerprint; refuse to return
    /// stale data or execute a divergent step.
    IdempotencyConflict {
        step_index: u32,
        expected_path: String,
        actual_path: String,
    },
    /// Step previously ended with an unknown outcome (e.g. timed-out in-flight write during abort);
    /// fail closed with `ErrorCode::UnknownOutcome` and NEVER re-execute.
    UnknownOutcome { step_index: u32, path: String },
    /// Step has not completed yet; execute with the assigned idempotency key and fingerprint.
    Execute { key: String, fingerprint: String },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct BlockedStepRecord {
    step_index: u32,
    path: String,
    fingerprint: String,
    key: String,
    handoff_id: String,
    line: Option<u32>,
    args_summary: Option<String>,
}

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS code_cell_journals (
    thread_id TEXT NOT NULL,
    lineage_id TEXT NOT NULL,
    journal_id TEXT NOT NULL,
    last_touched_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    open_approval_until_ms INTEGER,
    blocked_json TEXT,
    PRIMARY KEY (thread_id, lineage_id)
);
CREATE TABLE IF NOT EXISTS code_cell_steps (
    thread_id TEXT NOT NULL,
    lineage_id TEXT NOT NULL,
    step_index INTEGER NOT NULL,
    status TEXT NOT NULL,
    path TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    step_key TEXT NOT NULL,
    result_json TEXT,
    PRIMARY KEY (thread_id, lineage_id, step_index),
    FOREIGN KEY (thread_id, lineage_id)
        REFERENCES code_cell_journals(thread_id, lineage_id)
        ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS code_cell_pins (
    request_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL,
    lineage_id TEXT NOT NULL,
    FOREIGN KEY (thread_id, lineage_id)
        REFERENCES code_cell_journals(thread_id, lineage_id)
        ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_code_cell_pins_lineage
    ON code_cell_pins(thread_id, lineage_id);
CREATE TABLE IF NOT EXISTS code_cell_kv (
    thread_id TEXT NOT NULL, key TEXT NOT NULL, value_json TEXT NOT NULL,
    value_bytes INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL,
    PRIMARY KEY (thread_id, key)
);
CREATE INDEX IF NOT EXISTS idx_code_cell_kv_expires ON code_cell_kv(expires_at_ms);
CREATE TABLE IF NOT EXISTS code_cell_deleted_threads (thread_id TEXT PRIMARY KEY);
CREATE TRIGGER IF NOT EXISTS cell_journals_fenced_insert BEFORE INSERT ON code_cell_journals
WHEN EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id=NEW.thread_id)
BEGIN SELECT RAISE(ABORT, 'thread cell state fenced'); END;
CREATE TRIGGER IF NOT EXISTS cell_journals_fenced_update BEFORE UPDATE ON code_cell_journals
WHEN EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id=NEW.thread_id)
BEGIN SELECT RAISE(ABORT, 'thread cell state fenced'); END;
CREATE TRIGGER IF NOT EXISTS cell_steps_fenced_insert BEFORE INSERT ON code_cell_steps
WHEN EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id=NEW.thread_id)
BEGIN SELECT RAISE(ABORT, 'thread cell state fenced'); END;
CREATE TRIGGER IF NOT EXISTS cell_steps_fenced_update BEFORE UPDATE ON code_cell_steps
WHEN EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id=NEW.thread_id)
BEGIN SELECT RAISE(ABORT, 'thread cell state fenced'); END;
CREATE TRIGGER IF NOT EXISTS cell_pins_fenced_insert BEFORE INSERT ON code_cell_pins
WHEN EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id=NEW.thread_id)
BEGIN SELECT RAISE(ABORT, 'thread cell state fenced'); END;
CREATE TRIGGER IF NOT EXISTS cell_pins_fenced_update BEFORE UPDATE ON code_cell_pins
WHEN EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id=NEW.thread_id)
BEGIN SELECT RAISE(ABORT, 'thread cell state fenced'); END;
";

/// Durable SQLite host journal keyed by `(thread_id, lineage_id)` with bounded retention and
/// approval-linked TTL extension. Uses WAL mode for file-backed stores (`open`) and SQLite
/// `:memory:` for unit tests (`new`), exercising the exact same SQL in both paths.
pub struct CellJournalStore {
    conn: Mutex<Connection>,
    ttl_ms: i64,
    max_lineages: usize,
}

impl Default for CellJournalStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CellJournalStore {
    /// Open an in-memory SQLite journal store with default retention limits (for tests).
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_JOURNAL_TTL, MAX_LINEAGES)
    }

    /// Open an in-memory SQLite journal store with custom retention limits (for tests).
    pub fn with_limits(ttl: Duration, max_lineages: usize) -> Self {
        let conn = Connection::open_in_memory().expect("open in-memory code_cell_journals sqlite");
        Self::init_conn(&conn, false).expect("init in-memory code_cell_journals schema");
        Self {
            conn: Mutex::new(conn),
            ttl_ms: duration_to_ms(ttl).max(1),
            max_lineages: max_lineages.max(1),
        }
    }

    /// Open a durable SQLite journal store at `db_path` (WAL mode) with default retention limits.
    pub fn open(db_path: &Path) -> Result<Self, rusqlite::Error> {
        Self::open_with_limits(db_path, DEFAULT_JOURNAL_TTL, MAX_LINEAGES)
    }

    /// Open a durable SQLite journal store at `db_path` (WAL mode) with custom retention limits.
    pub fn open_with_limits(
        db_path: &Path,
        ttl: Duration,
        max_lineages: usize,
    ) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(io_to_sqlite_err)?;
        }
        let resolved;
        let db_path: &Path = match (db_path.parent(), db_path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                resolved = std::fs::canonicalize(parent)
                    .map_err(io_to_sqlite_err)?
                    .join(name);
                &resolved
            }
            _ => db_path,
        };
        ensure_not_symlink_or_special(db_path).map_err(io_to_sqlite_err)?;
        ensure_not_symlink_or_special(&sidecar_path(db_path, "-wal")).map_err(io_to_sqlite_err)?;
        ensure_not_symlink_or_special(&sidecar_path(db_path, "-shm")).map_err(io_to_sqlite_err)?;
        match Self::open_file_conn(db_path) {
            Ok(conn) => Ok(Self {
                conn: Mutex::new(conn),
                ttl_ms: duration_to_ms(ttl).max(1),
                max_lineages: max_lineages.max(1),
            }),
            Err(err) if is_sqlite_corruption(&err) => match quarantine_corrupt_journal(db_path) {
                Ok(kept) => {
                    tracing::warn!(
                        reason = %err,
                        kept = %kept.display(),
                        "corrupt code_cell_journals.sqlite quarantined; recreating clean journal"
                    );
                    match Self::open_file_conn(db_path) {
                        Ok(conn) => Ok(Self {
                            conn: Mutex::new(conn),
                            ttl_ms: duration_to_ms(ttl).max(1),
                            max_lineages: max_lineages.max(1),
                        }),
                        Err(retry_err) => {
                            tracing::error!(
                                reason = %retry_err,
                                "code_cell_journals.sqlite recreate failed after quarantine; falling back to in-memory journal"
                            );
                            Ok(Self::with_limits(ttl, max_lineages))
                        }
                    }
                }
                Err(q_err) => {
                    tracing::error!(
                        reason = %err,
                        quarantine_error = %q_err,
                        "could not quarantine corrupt code_cell_journals.sqlite; falling back to in-memory journal"
                    );
                    Ok(Self::with_limits(ttl, max_lineages))
                }
            },
            Err(err) => Err(err),
        }
    }

    fn open_file_conn(db_path: &Path) -> Result<Connection, rusqlite::Error> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            if !db_path.exists() {
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(db_path)
                {
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        ensure_not_symlink_or_special(db_path).map_err(io_to_sqlite_err)?;
                    }
                    Err(err) => return Err(io_to_sqlite_err(err)),
                }
            }
            restrict_file_0600(db_path).map_err(io_to_sqlite_err)?;
        }
        let open_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(db_path, open_flags)?;
        Self::init_conn(&conn, true)?;
        harden_sqlite_files(db_path).map_err(io_to_sqlite_err)?;
        Ok(conn)
    }

    /// Spawns a background thread to run [Self::background_upkeep] off the startup path.
    pub fn spawn_background_upkeep(self: &Arc<Self>) {
        let journals = Arc::clone(self);
        if let Err(error) = std::thread::Builder::new()
            .name("cell-journal-upkeep".into())
            .spawn(move || journals.background_upkeep())
        {
            tracing::warn!(%error, "code cell journal upkeep not started");
        }
    }

    fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One-time storage upkeep the host runs on a background thread once startup reconciliation is
    /// done; nothing here is needed for correctness.
    ///
    /// - Expired lineages were only removed when a new lineage started, so a host that stopped
    ///   using a thread kept them on disk. They are deleted in batches of [UPKEEP_SWEEP_BATCH],
    ///   releasing the lock between batches. The lineage cap stays an admission rule.
    /// - An older `auto_vacuum = NONE` file up to [AUTO_VACUUM_CONVERSION_MAX_BYTES] converts with
    ///   one VACUUM.
    /// - Then a bounded freelist reclaim and an idle WAL truncate.
    ///
    /// Every step runs with busy timeout 0: a lock held by another process skips the work instead of
    /// holding the journal while it waits.
    pub fn background_upkeep(&self) {
        loop {
            let conn = self.lock_conn();
            let deleted = Self::without_busy_wait(&conn, |conn| {
                Self::delete_expired_locked(conn, now_epoch_ms(), None, UPKEEP_SWEEP_BATCH)
            });
            if deleted < UPKEEP_SWEEP_BATCH as usize {
                break;
            }
        }
        let conn = self.lock_conn();
        Self::without_busy_wait(&conn, |conn| {
            match goat2_thread_store::sqlite_space::convert_to_incremental(
                conn,
                AUTO_VACUUM_CONVERSION_MAX_BYTES,
            ) {
                Ok(true) => {
                    tracing::info!("code cell journal converted to incremental auto_vacuum")
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, "code cell journal auto_vacuum conversion skipped")
                }
            }
            Self::maintain_locked(conn);
        });
    }

    fn without_busy_wait<T>(conn: &Connection, work: impl FnOnce(&Connection) -> T) -> T {
        let _ = conn.busy_timeout(Duration::ZERO);
        let result = work(conn);
        let _ = conn.busy_timeout(BUSY_TIMEOUT);
        result
    }

    /// Bounded freelist reclaim and an idle WAL truncate after rows were deleted. Never inside a
    /// caller's transaction.
    pub(super) fn maintain_locked(conn: &Connection) {
        if !conn.is_autocommit() {
            return;
        }
        if let Err(error) = goat2_thread_store::sqlite_space::maintain(conn) {
            tracing::debug!(%error, "code cell journal space reclaim deferred");
        }
    }

    fn init_conn(conn: &Connection, durable: bool) -> Result<(), rusqlite::Error> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        if durable {
            let check: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            if check != "ok" {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                    Some(format!("code_cell_journals quick_check failed: {check}")),
                ));
            }
            let journal = Journal::prepare(conn, "code-cells")?;
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
            journal.apply(conn, "NORMAL")?;
            conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT_BYTES)?;
        }
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
    }

    /// Fence a thread before publishing its deletion. Serialized with KV transactions.
    pub fn fence_thread(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO code_cell_deleted_threads(thread_id) VALUES (?1)",
                params![thread_id],
            )
            .map_err(|e| format!("could not fence thread: {e}"))?;
        Ok(())
    }

    /// A delete must own a new fence; it must not clear a concurrent restore's fence on failure.
    pub fn begin_thread_delete(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO code_cell_deleted_threads(thread_id) VALUES (?1)",
                params![thread_id],
            )
            .map_err(|e| format!("could not acquire thread deletion fence: {e}"))?;
        Ok(())
    }

    /// Clear a fence only after a failed deletion or a successful restore.
    pub fn unfence_thread(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM code_cell_deleted_threads WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| format!("could not clear thread fence: {e}"))?;
        Ok(())
    }

    /// Purge all retained cell state while leaving the fence in place.
    pub fn purge_fenced_thread(&self, thread_id: &str) -> Result<(), String> {
        self.purge_fenced_thread_with(thread_id, true)
    }

    /// `upkeep`: return freed pages and truncate the WAL after a purge that deleted rows. Startup
    /// reconciliation passes false and leaves that to [Self::background_upkeep].
    fn purge_fenced_thread_with(&self, thread_id: &str, upkeep: bool) -> Result<(), String> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let fenced: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id = ?1)",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !fenced {
            return Err("thread is not fenced".into());
        }
        let mut deleted = tx
            .execute(
                "DELETE FROM code_cell_kv WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| e.to_string())?;
        deleted += tx
            .execute(
                "DELETE FROM code_cell_pins WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| e.to_string())?;
        deleted += tx
            .execute(
                "DELETE FROM code_cell_steps WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| e.to_string())?;
        deleted += tx
            .execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        // An empty purge (a fence with nothing left behind) skips the upkeep.
        if upkeep && deleted > 0 {
            Self::maintain_locked(&conn);
        }
        Ok(())
    }

    pub fn fenced_threads(&self) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT thread_id FROM code_cell_deleted_threads")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Reconcile durable fences against the authoritative card index during host startup.
    pub fn reconcile_fences(&self, card_exists: impl Fn(&str) -> bool) -> Result<(), String> {
        for thread in self.fenced_threads()? {
            if card_exists(&thread) {
                self.unfence_thread(&thread)?;
            } else {
                self.purge_fenced_thread_with(&thread, false)?;
            }
        }
        Ok(())
    }
}

mod steps;

/// Redact a script line-by-line while strictly preserving the exact number of lines so
/// `blockedLine` offsets never drift. Any `\n` or `\r` produced by `redact_line` is stripped.
pub fn redact_preserving_lines(script: &str, redact_line: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(script.len());
    for (idx, raw_line) in script.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let redacted = redact_line(line);
        for ch in redacted.chars() {
            if ch != '\n' && ch != '\r' {
                out.push(ch);
            }
        }
    }
    out
}

struct EphemeralBlob {
    thread_id: String,
    request_id: String,
    redacted_script: String,
}

/// Ephemeral in-memory store for redacted code cell scripts referenced by `scriptBlobId`.
/// Scripts are NEVER written to `goat.jsonl` or telemetry and are wiped immediately on approval
/// resolution, cancellation, expiration, or thread purge.
#[derive(Default)]
pub struct EphemeralScriptStore {
    inner: Mutex<EphemeralScriptInner>,
}

#[derive(Default)]
struct EphemeralScriptInner {
    blobs: HashMap<String, EphemeralBlob>,
    by_request: HashMap<String, Vec<String>>,
}

impl EphemeralScriptStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store a line-preserving redacted script associated with `(thread_id, request_id)` and
    /// return its opaque `cblob_*` identifier.
    pub fn insert(&self, thread_id: &str, request_id: &str, redacted_script: String) -> String {
        let blob_id = crate::util::new_id("cblob");
        let mut state = self.inner.lock().unwrap();
        state.blobs.insert(
            blob_id.clone(),
            EphemeralBlob {
                thread_id: thread_id.to_owned(),
                request_id: request_id.to_owned(),
                redacted_script,
            },
        );
        state
            .by_request
            .entry(request_id.to_owned())
            .or_default()
            .push(blob_id.clone());
        blob_id
    }

    /// Fetch the redacted script for `script_blob_id`, scoped strictly to `thread_id`.
    pub fn get(&self, thread_id: &str, script_blob_id: &str) -> Option<String> {
        let state = self.inner.lock().unwrap();
        state
            .blobs
            .get(script_blob_id)
            .filter(|blob| blob.thread_id == thread_id)
            .map(|blob| blob.redacted_script.clone())
    }

    /// Returns the existing `scriptBlobId` if a script blob is already bound to `request_id`.
    pub fn blob_id_for_request(&self, request_id: &str) -> Option<String> {
        let state = self.inner.lock().unwrap();
        state
            .by_request
            .get(request_id)
            .and_then(|ids| ids.first())
            .cloned()
    }

    /// Immediately purge all ephemeral script blobs bound to `request_id`.
    /// Returns `true` if at least one blob was removed.
    pub fn purge_request(&self, request_id: &str) -> bool {
        let mut state = self.inner.lock().unwrap();
        let Some(ids) = state.by_request.remove(request_id) else {
            return false;
        };
        let mut removed = false;
        for id in ids {
            if let Some(mut blob) = state.blobs.remove(&id) {
                // Zero-out the heap buffer before dropping.
                // SAFETY: overwriting UTF-8 bytes with ASCII spaces preserves valid UTF-8.
                unsafe {
                    for b in blob.redacted_script.as_bytes_mut() {
                        *b = b' ';
                    }
                }
                removed = true;
            }
        }
        removed
    }

    /// Immediately purge all ephemeral script blobs belonging to `thread_id`.
    pub fn purge_thread(&self, thread_id: &str) {
        let mut state = self.inner.lock().unwrap();
        let victims: Vec<(String, String)> = state
            .blobs
            .iter()
            .filter(|(_, blob)| blob.thread_id == thread_id)
            .map(|(id, blob)| (id.clone(), blob.request_id.clone()))
            .collect();
        for (id, request_id) in victims {
            if let Some(mut blob) = state.blobs.remove(&id) {
                unsafe {
                    for b in blob.redacted_script.as_bytes_mut() {
                        *b = b' ';
                    }
                }
            }
            if let Some(list) = state.by_request.get_mut(&request_id) {
                list.retain(|entry| entry != &id);
                if list.is_empty() {
                    state.by_request.remove(&request_id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod corruption_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quarantine_requires_main_before_moving_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("db-wal");
        std::fs::write(&wal, b"committed").unwrap();
        assert!(quarantine_corrupt_journal(&dir.path().join("db")).is_err());
        assert_eq!(std::fs::read(&wal).unwrap(), b"committed");
    }

    #[test]
    fn cell_journal_open_quarantines_corrupt_db_and_recreates_clean_store() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("code_cell_journals.sqlite");
        std::fs::write(&db_path, b"corrupt non-sqlite garbage bytes").unwrap();
        std::fs::write(sidecar_path(&db_path, "-wal"), b"stale wal").unwrap();
        std::fs::write(sidecar_path(&db_path, "-shm"), b"stale shm").unwrap();

        let store = CellJournalStore::open(&db_path)
            .expect("corrupt code_cell_journals.sqlite must be quarantined and recreated");
        let quarantined: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("code_cell_journals.sqlite.corrupt-"))
            .collect();
        assert!(
            quarantined
                .iter()
                .any(|n| !n.ends_with("-wal") && !n.ends_with("-shm")),
            "expected quarantined corrupt journal db, found {quarantined:?}"
        );
        let wal_bytes = std::fs::read(sidecar_path(&db_path, "-wal")).unwrap_or_default();
        assert_ne!(wal_bytes, b"stale wal");

        let res = store
            .kv_execute_step(
                "thr-1",
                "lin-1",
                0,
                "goat.store",
                &json!({"key": "k", "value": 42}),
            )
            .unwrap();
        assert!(matches!(res, ReplayDecision::ReplayHit { .. }));
        store.reconcile_fences(|_| false).unwrap();
    }
}
