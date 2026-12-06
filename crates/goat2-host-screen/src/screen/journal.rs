//! Host-authoritative durable SQLite cell journal (`lineageId` replay, unknown-outcome fencing,
//! and idempotency conflict detection) plus ephemeral redacted script storage for Code Mode
//! (`goat_run`, D-2026-12-01-R §9.5).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_contracts::CodeCellCompletedStep;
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
        Ok(Self {
            conn: Mutex::new(conn),
            ttl_ms: duration_to_ms(ttl).max(1),
            max_lineages: max_lineages.max(1),
        })
    }

    fn init_conn(conn: &Connection, durable: bool) -> Result<(), rusqlite::Error> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        if durable {
            conn.execute_batch(&format!(
                "PRAGMA auto_vacuum = INCREMENTAL; \
                 PRAGMA journal_mode = WAL; \
                 PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT_BYTES}; \
                 PRAGMA synchronous = NORMAL;"
            ))?;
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
        tx.execute(
            "DELETE FROM code_cell_kv WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM code_cell_pins WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM code_cell_steps WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM code_cell_journals WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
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
                self.purge_fenced_thread(&thread)?;
            }
        }
        Ok(())
    }

    /// Atomically replay or execute a KV operation and record its exact reply.
    /// `args` is the guest's object, and `path` is goat.store/load/delete.
    pub fn kv_execute_step(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        args: &Value,
    ) -> Result<ReplayDecision, KvError> {
        use serde_json::json;
        let key = args
            .get("key")
            .and_then(Value::as_str)
            .filter(|k| is_valid_kv_key(k))
            .ok_or_else(|| KvError::new("invalid_argument", "invalid_kv_key", "Invalid KV key."))?;
        if !matches!(path, "goat.store" | "goat.load" | "goat.delete") {
            return Err(KvError::new(
                "invalid_argument",
                "invalid_kv_args",
                "Invalid KV operation.",
            ));
        }
        let stored_json = if path == "goat.store" {
            let value = args.get("value").ok_or_else(|| {
                KvError::new(
                    "invalid_argument",
                    "invalid_kv_args",
                    "KV value is required.",
                )
            })?;
            let serialized = canonical_json(value);
            if serialized.len() > KV_MAX_VALUE_BYTES {
                return Err(KvError::new(
                    "kv_limit",
                    "kv_value_too_large",
                    "KV value exceeds the size limit.",
                ));
            }
            Some(serialized)
        } else {
            None
        };
        let now = now_epoch_ms();
        let fingerprint = step_fingerprint(path, args);
        let step_key = step_key(lineage_id, step_index);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(KvError::storage)?;
        let fenced: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id = ?1)",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(KvError::storage)?;
        if fenced {
            return Err(KvError::new(
                "unavailable",
                "thread_deleted",
                "Thread cell state is fenced for deletion.",
            ));
        }
        self.ensure_lineage_locked(&tx, thread_id, lineage_id, now);
        let previous: Option<(String, String, String, String, Option<String>)> = tx.query_row(
            "SELECT status, path, fingerprint, step_key, result_json FROM code_cell_steps WHERE thread_id=?1 AND lineage_id=?2 AND step_index=?3",
            params![thread_id, lineage_id, i64::from(step_index)], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
        ).optional().map_err(KvError::storage)?;
        if let Some((status, old_path, old_fp, old_key, result)) = previous {
            if status == "unknown_outcome" {
                return Ok(ReplayDecision::UnknownOutcome {
                    step_index,
                    path: old_path,
                });
            }
            if old_path != path || old_fp != fingerprint {
                return Ok(ReplayDecision::IdempotencyConflict {
                    step_index,
                    expected_path: old_path,
                    actual_path: path.into(),
                });
            }
            let raw = result.ok_or_else(|| KvError::storage("missing recorded KV result"))?;
            return Ok(ReplayDecision::ReplayHit {
                result: serde_json::from_str(&raw).map_err(KvError::storage)?,
                key: old_key,
            });
        }
        tx.execute(
            "DELETE FROM code_cell_kv WHERE expires_at_ms <= ?1",
            params![now],
        )
        .map_err(KvError::storage)?;
        let result = match path {
            "goat.store" => {
                let value = stored_json.as_ref().expect("validated store value");
                let old: Option<i64> = tx
                    .query_row(
                        "SELECT value_bytes FROM code_cell_kv WHERE thread_id=?1 AND key=?2",
                        params![thread_id, key],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(KvError::storage)?;
                let (count, bytes): (i64,i64) = tx.query_row("SELECT COUNT(*), COALESCE(SUM(length(CAST(key AS BLOB))+value_bytes),0) FROM code_cell_kv WHERE thread_id=?1", params![thread_id], |r| Ok((r.get(0)?,r.get(1)?))).map_err(KvError::storage)?;
                if old.is_none() && count >= KV_MAX_ENTRIES_PER_THREAD as i64 {
                    return Err(KvError::new(
                        "kv_limit",
                        "kv_entry_limit",
                        "KV entry limit reached.",
                    ));
                }
                let next_bytes = bytes - old.unwrap_or(0)
                    + value.len() as i64
                    + if old.is_none() { key.len() as i64 } else { 0 };
                if next_bytes > KV_MAX_TOTAL_BYTES_PER_THREAD as i64 {
                    return Err(KvError::new(
                        "kv_limit",
                        "kv_bytes_limit",
                        "KV byte limit reached.",
                    ));
                }
                if count == 0 {
                    let n: i64 = tx
                        .query_row(
                            "SELECT COUNT(DISTINCT thread_id) FROM code_cell_kv",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(KvError::storage)?;
                    if n >= KV_MAX_THREADS {
                        tx.execute("DELETE FROM code_cell_kv WHERE thread_id=(SELECT thread_id FROM code_cell_kv GROUP BY thread_id ORDER BY MAX(updated_at_ms), thread_id LIMIT 1)", []).map_err(KvError::storage)?;
                    }
                }
                tx.execute("INSERT INTO code_cell_kv(thread_id,key,value_json,value_bytes,updated_at_ms,expires_at_ms) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(thread_id,key) DO UPDATE SET value_json=excluded.value_json,value_bytes=excluded.value_bytes,updated_at_ms=excluded.updated_at_ms,expires_at_ms=excluded.expires_at_ms", params![thread_id,key,value,value.len() as i64,now,now.saturating_add(self.ttl_ms)]).map_err(KvError::storage)?;
                json!({"stored":true})
            }
            "goat.load" => {
                let raw: Option<String> = tx
                    .query_row(
                        "SELECT value_json FROM code_cell_kv WHERE thread_id=?1 AND key=?2",
                        params![thread_id, key],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(KvError::storage)?;
                match raw {
                    Some(v) => {
                        json!({"found":true,"value":serde_json::from_str::<Value>(&v).map_err(KvError::storage)?})
                    }
                    None => json!({"found":false}),
                }
            }
            "goat.delete" => {
                json!({"deleted":tx.execute("DELETE FROM code_cell_kv WHERE thread_id=?1 AND key=?2",params![thread_id,key]).map_err(KvError::storage)? != 0})
            }
            _ => unreachable!(),
        };
        let result_json = serde_json::to_string(&result).map_err(KvError::storage)?;
        tx.execute("INSERT INTO code_cell_steps(thread_id,lineage_id,step_index,status,path,fingerprint,step_key,result_json) VALUES(?1,?2,?3,'completed',?4,?5,?6,?7)",params![thread_id,lineage_id,i64::from(step_index),path,fingerprint,step_key,result_json]).map_err(KvError::storage)?;
        tx.commit().map_err(|error| KvError {
            code: "unavailable",
            reason: "unknown_outcome",
            message: format!("KV commit outcome is unknown: {error}"),
            effect_started: true,
        })?;
        Ok(ReplayDecision::ReplayHit {
            result,
            key: step_key,
        })
    }

    fn is_expired_row(
        conn: &Connection,
        thread_id: &str,
        lineage_id: &str,
        expires_at_ms: i64,
        open_approval_until_ms: Option<i64>,
        now_ms: i64,
    ) -> bool {
        let pin_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM code_cell_pins WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if pin_count > 0 {
            return false;
        }
        let grace_ms = duration_to_ms(APPROVAL_GRACE_TTL);
        let effective_expiry = match open_approval_until_ms {
            Some(until) => expires_at_ms.max(until.saturating_add(grace_ms)),
            None => expires_at_ms,
        };
        now_ms >= effective_expiry
    }

    fn gc_locked(&self, conn: &Connection, now_ms: i64, protect: Option<(&str, &str)>) {
        let grace_ms = duration_to_ms(APPROVAL_GRACE_TTL);
        let (protect_tid, protect_lid) = protect.unwrap_or(("", ""));
        // Remove unpinned expired lineages (never evicting the active lineage being ensured).
        let _ = conn.execute(
            "DELETE FROM code_cell_journals
             WHERE NOT (thread_id = ?3 AND lineage_id = ?4)
             AND NOT EXISTS (
                 SELECT 1 FROM code_cell_pins p
                 WHERE p.thread_id = code_cell_journals.thread_id
                   AND p.lineage_id = code_cell_journals.lineage_id
             )
             AND ?1 >= CASE
                 WHEN open_approval_until_ms IS NOT NULL
                      AND (open_approval_until_ms + ?2) > expires_at_ms
                 THEN open_approval_until_ms + ?2
                 ELSE expires_at_ms
             END",
            params![now_ms, grace_ms, protect_tid, protect_lid],
        );

        // Enforce max_lineages by evicting oldest-touched unpinned lineages (never evicting the
        // lineage currently being ensured/written).
        loop {
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM code_cell_journals", [], |r| r.get(0))
                .unwrap_or(0);
            if (count as usize) <= self.max_lineages {
                break;
            }
            let victim: Option<(String, String)> = conn
                .query_row(
                    "SELECT j.thread_id, j.lineage_id
                     FROM code_cell_journals j
                     WHERE NOT (j.thread_id = ?1 AND j.lineage_id = ?2)
                       AND NOT EXISTS (
                           SELECT 1 FROM code_cell_pins p
                           WHERE p.thread_id = j.thread_id AND p.lineage_id = j.lineage_id
                       )
                     ORDER BY j.last_touched_ms ASC
                     LIMIT 1",
                    params![protect_tid, protect_lid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap_or(None);
            let Some((tid, lid)) = victim else {
                break;
            };
            let _ = conn.execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![tid, lid],
            );
        }
    }

    fn ensure_lineage_locked(
        &self,
        conn: &Connection,
        thread_id: &str,
        lineage_id: &str,
        now_ms: i64,
    ) -> String {
        let existing: Option<(String, i64, Option<i64>)> = conn
            .query_row(
                "SELECT journal_id, expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .unwrap_or(None);

        let new_expiry = now_ms.saturating_add(self.ttl_ms);

        if let Some((journal_id, expires_at_ms, open_until)) = existing {
            if Self::is_expired_row(
                conn,
                thread_id,
                lineage_id,
                expires_at_ms,
                open_until,
                now_ms,
            ) {
                let _ = conn.execute(
                    "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                    params![thread_id, lineage_id],
                );
            } else {
                let updated_expiry = expires_at_ms.max(new_expiry);
                let _ = conn.execute(
                    "UPDATE code_cell_journals
                     SET last_touched_ms = ?3, expires_at_ms = ?4
                     WHERE thread_id = ?1 AND lineage_id = ?2",
                    params![thread_id, lineage_id, now_ms, updated_expiry],
                );
                return journal_id;
            }
        }

        self.gc_locked(conn, now_ms, Some((thread_id, lineage_id)));
        let journal_id = crate::util::new_id("cj");
        let _ = conn.execute(
            "INSERT INTO code_cell_journals
             (thread_id, lineage_id, journal_id, last_touched_ms, expires_at_ms, open_approval_until_ms, blocked_json)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL)",
            params![thread_id, lineage_id, journal_id, now_ms, new_expiry],
        );
        self.gc_locked(conn, now_ms, Some((thread_id, lineage_id)));
        journal_id
    }

    /// Returns `true` iff `(thread_id, lineage_id)` exists and has not expired.
    /// Used by `execute_code_run` to fail closed when resuming an unknown or expired `lineageId`.
    pub fn has_lineage(&self, thread_id: &str, lineage_id: &str) -> bool {
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let row: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let Some((expires_at_ms, open_until)) = row else {
            return false;
        };
        if Self::is_expired_row(
            &conn,
            thread_id,
            lineage_id,
            expires_at_ms,
            open_until,
            now_ms,
        ) {
            let _ = conn.execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
            );
            return false;
        }
        true
    }

    /// Durably register a fresh `(thread_id, lineage_id)` before running a new cell.
    pub fn create_lineage(&self, thread_id: &str, lineage_id: &str) {
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
    }

    /// Pin a journal entry while an approval request is open, extending its TTL past the
    /// approval deadline so long-lived approvals never lose replay state.
    pub fn pin_for_request(
        &self,
        thread_id: &str,
        lineage_id: &str,
        request_id: &str,
        open_approval_until: Option<Instant>,
    ) {
        let now_ms = now_epoch_ms();
        let until_ms = open_approval_until.map(|until| {
            let delta = until.saturating_duration_since(Instant::now());
            now_ms.saturating_add(duration_to_ms(delta))
        });
        let conn = self.conn.lock().unwrap();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        let _ = conn.execute(
            "INSERT OR REPLACE INTO code_cell_pins (request_id, thread_id, lineage_id)
             VALUES (?1, ?2, ?3)",
            params![request_id, thread_id, lineage_id],
        );
        if let Some(u) = until_ms {
            let _ = conn.execute(
                "UPDATE code_cell_journals
                 SET open_approval_until_ms = CASE
                     WHEN open_approval_until_ms IS NULL OR ?3 > open_approval_until_ms THEN ?3
                     ELSE open_approval_until_ms
                 END
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id, u],
            );
        }
    }

    /// Release the approval pin for `request_id` while retaining the journal for its grace TTL
    /// so the agent can still resume after approval settles.
    pub fn unpin_for_request(&self, request_id: &str) {
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let target: Option<(String, String)> = conn
            .query_row(
                "SELECT thread_id, lineage_id FROM code_cell_pins WHERE request_id = ?1",
                params![request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let _ = conn.execute(
            "DELETE FROM code_cell_pins WHERE request_id = ?1",
            params![request_id],
        );
        if let Some((thread_id, lineage_id)) = target {
            let new_expiry = now_ms.saturating_add(self.ttl_ms);
            let _ = conn.execute(
                "UPDATE code_cell_journals
                 SET last_touched_ms = ?3,
                     expires_at_ms = CASE WHEN ?4 > expires_at_ms THEN ?4 ELSE expires_at_ms END
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id, now_ms, new_expiry],
            );
        }
    }

    /// Decide whether step `step_index` in `(thread_id, lineage_id)` should be replayed from the
    /// journal, rejected as `UnknownOutcome` or `IdempotencyConflict`, or executed now.
    pub fn replay_or_admit(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        args: &Value,
    ) -> ReplayDecision {
        let now_ms = now_epoch_ms();
        let fingerprint = step_fingerprint(path, args);
        let key = step_key(lineage_id, step_index);
        let conn = self.conn.lock().unwrap();

        let row: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);

        let Some((expires_at_ms, open_until)) = row else {
            return ReplayDecision::Execute { key, fingerprint };
        };
        if Self::is_expired_row(
            &conn,
            thread_id,
            lineage_id,
            expires_at_ms,
            open_until,
            now_ms,
        ) {
            let _ = conn.execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
            );
            return ReplayDecision::Execute { key, fingerprint };
        }
        let _ = conn.execute(
            "UPDATE code_cell_journals SET last_touched_ms = ?3 WHERE thread_id = ?1 AND lineage_id = ?2",
            params![thread_id, lineage_id, now_ms],
        );

        let step: Option<(String, String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT status, path, fingerprint, step_key, result_json
                 FROM code_cell_steps
                 WHERE thread_id = ?1 AND lineage_id = ?2 AND step_index = ?3",
                params![thread_id, lineage_id, i64::from(step_index)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .unwrap_or(None);

        if let Some((status, existing_path, existing_fp, existing_key, result_json)) = step {
            if status == "unknown_outcome" {
                return ReplayDecision::UnknownOutcome {
                    step_index,
                    path: existing_path,
                };
            }
            if existing_path == path && existing_fp == fingerprint {
                let result = result_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null);
                return ReplayDecision::ReplayHit {
                    result,
                    key: existing_key,
                };
            }
            return ReplayDecision::IdempotencyConflict {
                step_index,
                expected_path: existing_path,
                actual_path: path.to_owned(),
            };
        }

        ReplayDecision::Execute { key, fingerprint }
    }

    /// Record a completed step durably so later resumptions of `lineage_id` replay it
    /// deterministically even across host restarts. Fails closed on SQLite write error so callers
    /// never silently lose step durability.
    #[allow(clippy::too_many_arguments)]
    pub fn record_completed(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        fingerprint: String,
        key: String,
        result: Value,
    ) -> Result<(), String> {
        let now_ms = now_epoch_ms();
        let result_json = serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned());
        let conn = self.conn.lock().unwrap();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        conn.execute(
            "INSERT OR REPLACE INTO code_cell_steps
             (thread_id, lineage_id, step_index, status, path, fingerprint, step_key, result_json)
             VALUES (?1, ?2, ?3, 'completed', ?4, ?5, ?6, ?7)",
            params![
                thread_id,
                lineage_id,
                i64::from(step_index),
                path,
                fingerprint,
                key,
                result_json,
            ],
        )
        .map_err(|e| format!("journal record_completed failed: {e}"))?;
        // Clear blocked_json if it matches this step_index.
        let blocked_json: Option<String> = conn
            .query_row(
                "SELECT blocked_json FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None)
            .flatten();
        if let Some(raw) = blocked_json
            && serde_json::from_str::<BlockedStepRecord>(&raw)
                .ok()
                .is_some_and(|b| b.step_index == step_index)
        {
            let _ = conn.execute(
                "UPDATE code_cell_journals SET blocked_json = NULL WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
            );
        }
        Ok(())
    }

    /// Record a step whose side-effect outcome is unknown (e.g. an in-flight write interrupted by
    /// deadline, stop, script end, protocol error, or a write error with `effect_started: true`).
    /// Any future resume on `lineage_id` hitting this step fails closed with `UnknownOutcome`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_unknown_outcome(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        fingerprint: String,
        key: String,
    ) -> Result<(), String> {
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        conn.execute(
            "INSERT OR REPLACE INTO code_cell_steps
             (thread_id, lineage_id, step_index, status, path, fingerprint, step_key, result_json)
             VALUES (?1, ?2, ?3, 'unknown_outcome', ?4, ?5, ?6, NULL)",
            params![
                thread_id,
                lineage_id,
                i64::from(step_index),
                path,
                fingerprint,
                key,
            ],
        )
        .map_err(|e| format!("journal record_unknown_outcome failed: {e}"))?;
        Ok(())
    }

    /// Record the step that blocked on `needs_human` approval.
    #[allow(clippy::too_many_arguments)]
    pub fn record_blocked(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        fingerprint: String,
        key: String,
        handoff_id: String,
        line: Option<u32>,
        args_summary: Option<String>,
    ) {
        let now_ms = now_epoch_ms();
        let record = BlockedStepRecord {
            step_index,
            path: path.to_owned(),
            fingerprint,
            key,
            handoff_id,
            line,
            args_summary,
        };
        let blocked_json = serde_json::to_string(&record).ok();
        let conn = self.conn.lock().unwrap();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        let _ = conn.execute(
            "UPDATE code_cell_journals SET blocked_json = ?3 WHERE thread_id = ?1 AND lineage_id = ?2",
            params![thread_id, lineage_id, blocked_json],
        );
    }

    /// Build a compact, ACP-8-KiB-safe `CellAbortSummary` for `SurfaceResult::NeedsHuman`.
    /// Redacts secrets FIRST, then truncates on UTF-8 character boundaries (`args_summary` <= 512
    /// bytes with explicit `… (truncated)` marker, `recent_keys` capped to the last 3 completed keys).
    #[allow(clippy::too_many_arguments)]
    pub fn abort_summary(
        &self,
        thread_id: &str,
        lineage_id: &str,
        blocked_step: u32,
        blocked_path: &str,
        blocked_line: Option<u32>,
        blocked_args_summary: Option<&str>,
        possibly_landed_call_ids: Vec<u64>,
        redact_fn: impl Fn(&str) -> String,
    ) -> CellAbortSummary {
        let now_ms = now_epoch_ms();
        let (journal_id, all_keys) = {
            let conn = self.conn.lock().unwrap();
            let journal_id = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
            let mut stmt = conn
                .prepare(
                    "SELECT step_key FROM code_cell_steps
                     WHERE thread_id = ?1 AND lineage_id = ?2 AND status = 'completed'
                     ORDER BY step_index ASC",
                )
                .expect("prepare abort_summary keys");
            let keys: Vec<String> = stmt
                .query_map(params![thread_id, lineage_id], |r| r.get(0))
                .expect("query abort_summary keys")
                .filter_map(Result::ok)
                .collect();
            (journal_id, keys)
        };
        let completed_count = all_keys.len() as u32;
        let recent_keys = if all_keys.len() > MAX_RECENT_KEYS {
            all_keys[all_keys.len() - MAX_RECENT_KEYS..].to_vec()
        } else {
            all_keys
        };

        let args_summary = blocked_args_summary.map(|raw| {
            let redacted = redact_fn(raw);
            truncate_args_summary(&redacted, MAX_ARGS_SUMMARY_BYTES)
        });
        let redacted_path = truncate_utf8_bytes(&redact_fn(blocked_path), 256);

        CellAbortSummary {
            journal_id,
            lineage_id: lineage_id.to_owned(),
            completed_count,
            recent_keys,
            blocked_call: CellAbortBlockedCall {
                step_index: blocked_step,
                path: redacted_path,
                line: blocked_line,
                args_summary,
            },
            possibly_landed_call_ids,
            truncated: Vec::new(),
        }
    }

    /// Return metadata for completed (and unknown-outcome) steps in `(thread_id, lineage_id)` for
    /// `CodeCellApprovalMeta`.
    pub fn completed_steps_meta(
        &self,
        thread_id: &str,
        lineage_id: &str,
    ) -> Vec<CodeCellCompletedStep> {
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let row: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let Some((expires_at_ms, open_until)) = row else {
            return Vec::new();
        };
        if Self::is_expired_row(
            &conn,
            thread_id,
            lineage_id,
            expires_at_ms,
            open_until,
            now_ms,
        ) {
            return Vec::new();
        }
        let Ok(mut stmt) = conn.prepare(
            "SELECT step_index, path, status, step_key
             FROM code_cell_steps
             WHERE thread_id = ?1 AND lineage_id = ?2
             ORDER BY step_index ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![thread_id, lineage_id], |r| {
            let step_index: i64 = r.get(0)?;
            let path: String = r.get(1)?;
            let status_raw: String = r.get(2)?;
            let key: String = r.get(3)?;
            Ok(CodeCellCompletedStep {
                step_index: step_index as u32,
                path,
                status: if status_raw == "completed" {
                    "ok".to_owned()
                } else {
                    status_raw
                },
                key: Some(key),
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }
}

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
mod tests {
    use super::*;
    use serde_json::json;

    fn kv_result(
        store: &CellJournalStore,
        thread: &str,
        lineage: &str,
        step: u32,
        path: &str,
        args: Value,
    ) -> Value {
        match store
            .kv_execute_step(thread, lineage, step, path, &args)
            .unwrap()
        {
            ReplayDecision::ReplayHit { result, .. } => result,
            other => panic!("unexpected KV decision: {other:?}"),
        }
    }

    #[test]
    fn kv_replay_null_missing_and_thread_isolation() {
        let store = CellJournalStore::new();
        let key = json!({"key":"k"});
        assert_eq!(
            kv_result(&store, "a", "one", 0, "goat.load", key.clone()),
            json!({"found":false})
        );
        kv_result(
            &store,
            "a",
            "one",
            1,
            "goat.store",
            json!({"key":"k","value":null}),
        );
        assert_eq!(
            kv_result(&store, "a", "one", 2, "goat.load", key.clone()),
            json!({"found":true,"value":null})
        );
        assert_eq!(
            kv_result(&store, "b", "one", 0, "goat.load", key.clone()),
            json!({"found":false})
        );
        assert_eq!(
            kv_result(&store, "a", "one", 3, "goat.delete", key.clone()),
            json!({"deleted":true})
        );
        assert_eq!(
            kv_result(&store, "a", "one", 2, "goat.load", key.clone()),
            json!({"found":true,"value":null})
        );
        assert_eq!(
            kv_result(&store, "a", "one", 3, "goat.delete", key.clone()),
            json!({"deleted":true})
        );
        assert_eq!(
            kv_result(&store, "a", "two", 0, "goat.load", key),
            json!({"found":false})
        );
        assert!(matches!(
            store
                .kv_execute_step("a", "one", 1, "goat.store", &json!({"key":"k","value":1}))
                .unwrap(),
            ReplayDecision::IdempotencyConflict { .. }
        ));
    }

    #[test]
    fn kv_atomic_failure_rolls_back_mutation_and_step() {
        let store = CellJournalStore::new();
        store.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_step BEFORE INSERT ON code_cell_steps BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
        assert!(
            store
                .kv_execute_step("t", "l", 0, "goat.store", &json!({"key":"k","value":1}))
                .is_err()
        );
        let conn = store.conn.lock().unwrap();
        let kv: i64 = conn
            .query_row("SELECT COUNT(*) FROM code_cell_kv", [], |r| r.get(0))
            .unwrap();
        let steps: i64 = conn
            .query_row("SELECT COUNT(*) FROM code_cell_steps", [], |r| r.get(0))
            .unwrap();
        assert_eq!((kv, steps), (0, 0));
    }

    #[test]
    fn kv_fence_preserves_on_rollback_and_purges_pinned_replay() {
        let store = CellJournalStore::new();
        kv_result(
            &store,
            "t",
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":1}),
        );
        store.pin_for_request("t", "l", "request", None);
        store.fence_thread("t").unwrap();
        assert_eq!(
            store
                .kv_execute_step("t", "l", 1, "goat.delete", &json!({"key":"k"}))
                .unwrap_err()
                .reason,
            "thread_deleted"
        );
        store.unfence_thread("t").unwrap();
        assert_eq!(
            kv_result(&store, "t", "other", 0, "goat.load", json!({"key":"k"})),
            json!({"found":true,"value":1})
        );
        store.fence_thread("t").unwrap();
        store.purge_fenced_thread("t").unwrap();
        let conn = store.conn.lock().unwrap();
        for table in [
            "code_cell_kv",
            "code_cell_steps",
            "code_cell_pins",
            "code_cell_journals",
        ] {
            let count: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE thread_id='t'"),
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
    }

    #[test]
    fn kv_limits_and_expiry() {
        let store = CellJournalStore::new();
        assert_eq!(
            store
                .kv_execute_step("t", "l", 0, "goat.store", &json!({"key":"", "value":0}))
                .unwrap_err()
                .reason,
            "invalid_kv_key"
        );
        assert_eq!(
            store
                .kv_execute_step(
                    "t",
                    "l",
                    0,
                    "goat.store",
                    &json!({"key":"k", "value":"x".repeat(KV_MAX_VALUE_BYTES)})
                )
                .unwrap_err()
                .reason,
            "kv_value_too_large"
        );
        for i in 0..KV_MAX_ENTRIES_PER_THREAD {
            kv_result(
                &store,
                "t",
                "l",
                i as u32,
                "goat.store",
                json!({"key":format!("k{i}"),"value":i}),
            );
        }
        assert_eq!(
            store
                .kv_execute_step(
                    "t",
                    "l",
                    64,
                    "goat.store",
                    &json!({"key":"overflow","value":0})
                )
                .unwrap_err()
                .reason,
            "kv_entry_limit"
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE code_cell_kv SET expires_at_ms=0 WHERE thread_id='t'",
                [],
            )
            .unwrap();
        assert_eq!(
            kv_result(&store, "t", "l", 64, "goat.load", json!({"key":"k0"})),
            json!({"found":false})
        );
        let payload = "x".repeat(KV_MAX_VALUE_BYTES - 2);
        for i in 0..7 {
            kv_result(
                &store,
                "bytes",
                "l",
                i,
                "goat.store",
                json!({"key":format!("k{i}"),"value":payload}),
            );
        }
        assert_eq!(
            store
                .kv_execute_step(
                    "bytes",
                    "l",
                    7,
                    "goat.store",
                    &json!({"key":"overflow","value":payload})
                )
                .unwrap_err()
                .reason,
            "kv_bytes_limit"
        );
    }

    #[test]
    fn kv_restart_replays_committed_result_and_retry_purge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.sqlite");
        {
            let store = CellJournalStore::open(&path).unwrap();
            kv_result(
                &store,
                "t",
                "l",
                0,
                "goat.store",
                json!({"key":"k","value":7}),
            );
            store.fence_thread("t").unwrap();
            store.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_purge BEFORE DELETE ON code_cell_kv BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
            assert!(store.purge_fenced_thread("t").is_err());
            store
                .conn
                .lock()
                .unwrap()
                .execute_batch("DROP TRIGGER fail_purge")
                .unwrap();
        }
        let store = CellJournalStore::open(&path).unwrap();
        assert_eq!(store.fenced_threads().unwrap(), vec!["t"]);
        store.unfence_thread("t").unwrap();
        assert_eq!(
            kv_result(
                &store,
                "t",
                "l",
                0,
                "goat.store",
                json!({"key":"k","value":7})
            ),
            json!({"stored":true})
        );
        store.fence_thread("t").unwrap();
        store.purge_fenced_thread("t").unwrap();
        store.unfence_thread("t").unwrap();
        assert_eq!(
            kv_result(&store, "t", "fresh", 0, "goat.load", json!({"key":"k"})),
            json!({"found":false})
        );
    }

    #[test]
    fn kv_store_racing_delete_cannot_survive_purge() {
        use std::sync::{Arc, Barrier};
        let store = Arc::new(CellJournalStore::new());
        let barrier = Arc::new(Barrier::new(2));
        let writer_store = store.clone();
        let writer_barrier = barrier.clone();
        let writer = std::thread::spawn(move || {
            writer_barrier.wait();
            writer_store.kv_execute_step("t", "l", 0, "goat.store", &json!({"key":"k","value":42}))
        });
        barrier.wait();
        store.begin_thread_delete("t").unwrap();
        store.purge_fenced_thread("t").unwrap();
        let outcome = writer.join().unwrap();
        if let Err(error) = outcome {
            assert_eq!(error.reason, "thread_deleted");
        }
        store.unfence_thread("t").unwrap();
        assert_eq!(
            kv_result(&store, "t", "new", 0, "goat.load", json!({"key":"k"})),
            json!({"found":false})
        );
    }

    #[test]
    fn startup_reconcile_preserves_live_and_purges_deleted() {
        let store = CellJournalStore::new();
        for thread in ["live", "deleted"] {
            kv_result(
                &store,
                thread,
                "l",
                0,
                "goat.store",
                json!({"key":"k","value":1}),
            );
            store.begin_thread_delete(thread).unwrap();
        }
        store.reconcile_fences(|thread| thread == "live").unwrap();
        assert_eq!(
            kv_result(&store, "live", "new", 0, "goat.load", json!({"key":"k"})),
            json!({"found":true,"value":1})
        );
        assert_eq!(store.fenced_threads().unwrap(), vec!["deleted"]);
        store.unfence_thread("deleted").unwrap();
        assert_eq!(
            kv_result(&store, "deleted", "new", 0, "goat.load", json!({"key":"k"})),
            json!({"found":false})
        );
    }

    #[test]
    fn failed_purge_keeps_fence_until_retry_before_restore() {
        let store = CellJournalStore::new();
        kv_result(
            &store,
            "t",
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":1}),
        );
        store.begin_thread_delete("t").unwrap();
        store.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON code_cell_kv BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
        assert!(store.purge_fenced_thread("t").is_err());
        assert_eq!(
            store
                .kv_execute_step("t", "l", 1, "goat.load", &json!({"key":"k"}))
                .unwrap_err()
                .reason,
            "thread_deleted"
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_delete")
            .unwrap();
        store.purge_fenced_thread("t").unwrap();
        store.unfence_thread("t").unwrap();
        assert_eq!(
            kv_result(&store, "t", "restored", 0, "goat.load", json!({"key":"k"})),
            json!({"found":false})
        );
    }

    #[test]
    fn kv_oldest_thread_is_evicted_at_global_limit() {
        let store = CellJournalStore::new();
        for i in 0..256 {
            let thread = format!("t{i:03}");
            kv_result(
                &store,
                &thread,
                "l",
                0,
                "goat.store",
                json!({"key":"k","value":i}),
            );
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE code_cell_kv SET updated_at_ms=?2 WHERE thread_id=?1",
                    params![thread, i],
                )
                .unwrap();
        }
        kv_result(
            &store,
            "new",
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":0}),
        );
        assert_eq!(
            kv_result(&store, "t000", "fresh", 0, "goat.load", json!({"key":"k"})),
            json!({"found":false})
        );
        assert_eq!(
            kv_result(&store, "t001", "fresh", 0, "goat.load", json!({"key":"k"})),
            json!({"found":true,"value":1})
        );
    }

    #[test]
    fn canonical_json_sorts_keys_recursively_and_matches_fingerprint() {
        let a = json!({"b": 1, "a": {"z": true, "y": [1, {"d": 2, "c": 3}]}});
        let b = json!({"a": {"y": [1, {"c": 3, "d": 2}], "z": true}, "b": 1});
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(
            step_fingerprint("provider.update", &a),
            step_fingerprint("provider.update", &b)
        );
        assert_ne!(
            step_fingerprint("provider.update", &a),
            step_fingerprint("provider.remove", &a)
        );
    }

    #[test]
    fn replay_hit_and_idempotency_conflict_detection() {
        let store = CellJournalStore::new();
        let args = json!({"b": 2, "a": 1});
        let decision = store.replay_or_admit("t1", "lin1", 0, "thread.list", &args);
        let ReplayDecision::Execute { key, fingerprint } = decision else {
            panic!("expected Execute, got {decision:?}");
        };
        assert_eq!(key, "codecell:lin1:step:0");
        store
            .record_completed(
                "t1",
                "lin1",
                0,
                "thread.list",
                fingerprint,
                key.clone(),
                json!({"threads": ["a"]}),
            )
            .unwrap();

        // Equivalent JSON with reordered keys hits deterministic replay.
        let hit = store.replay_or_admit("t1", "lin1", 0, "thread.list", &json!({"a": 1, "b": 2}));
        assert_eq!(
            hit,
            ReplayDecision::ReplayHit {
                result: json!({"threads": ["a"]}),
                key: "codecell:lin1:step:0".to_owned(),
            }
        );

        // Mutated arguments at the same step MUST return IdempotencyConflict, never stale data.
        let arg_conflict =
            store.replay_or_admit("t1", "lin1", 0, "thread.list", &json!({"a": 1, "b": 999}));
        assert_eq!(
            arg_conflict,
            ReplayDecision::IdempotencyConflict {
                step_index: 0,
                expected_path: "thread.list".to_owned(),
                actual_path: "thread.list".to_owned(),
            }
        );

        // Different path at the same step MUST return IdempotencyConflict.
        let path_conflict = store.replay_or_admit("t1", "lin1", 0, "project.list", &args);
        assert_eq!(
            path_conflict,
            ReplayDecision::IdempotencyConflict {
                step_index: 0,
                expected_path: "thread.list".to_owned(),
                actual_path: "project.list".to_owned(),
            }
        );
    }

    #[test]
    fn durable_sqlite_journal_persists_completed_unknown_and_pins_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("code_cell_journals.sqlite");

        {
            let store = CellJournalStore::open(&db_path).unwrap();
            assert!(!store.has_lineage("t1", "lin_persist"));
            store.create_lineage("t1", "lin_persist");
            assert!(store.has_lineage("t1", "lin_persist"));
            let args0 = json!({"limit": 5});
            store
                .record_completed(
                    "t1",
                    "lin_persist",
                    0,
                    "thread.list",
                    step_fingerprint("thread.list", &args0),
                    step_key("lin_persist", 0),
                    json!({"threads": ["a"]}),
                )
                .unwrap();
            let args1 = json!({"instanceId": "codex", "codeMode": "off"});
            store
                .record_unknown_outcome(
                    "t1",
                    "lin_persist",
                    1,
                    "provider.update",
                    step_fingerprint("provider.update", &args1),
                    step_key("lin_persist", 1),
                )
                .unwrap();
            store.pin_for_request("t1", "lin_persist", "req_persist", None);
        }

        // Reopen from disk: completed step replays, unknown_outcome step fails closed!
        let reopened = CellJournalStore::open(&db_path).unwrap();
        assert!(reopened.has_lineage("t1", "lin_persist"));
        assert!(!reopened.has_lineage("t1", "lin_never_created"));
        assert_eq!(
            reopened.replay_or_admit("t1", "lin_persist", 0, "thread.list", &json!({"limit": 5})),
            ReplayDecision::ReplayHit {
                result: json!({"threads": ["a"]}),
                key: "codecell:lin_persist:step:0".to_owned(),
            }
        );
        assert_eq!(
            reopened.replay_or_admit(
                "t1",
                "lin_persist",
                1,
                "provider.update",
                &json!({"instanceId": "codex", "codeMode": "off"}),
            ),
            ReplayDecision::UnknownOutcome {
                step_index: 1,
                path: "provider.update".to_owned(),
            }
        );
        let steps = reopened.completed_steps_meta("t1", "lin_persist");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].status, "ok");
        assert_eq!(steps[1].status, "unknown_outcome");
    }

    #[test]
    fn abort_summary_redacts_first_then_truncates_utf8_korean_and_emoji_safely() {
        let store = CellJournalStore::new();
        for step in 0..5u32 {
            let args = json!({"i": step});
            let fp = step_fingerprint("thread.read", &args);
            let k = step_key("lin_utf8", step);
            store
                .record_completed(
                    "t1",
                    "lin_utf8",
                    step,
                    "thread.read",
                    fp,
                    k,
                    json!({"ok": true}),
                )
                .unwrap();
        }
        // Build an args string with a secret right near the 512-byte boundary plus Korean & emoji.
        let prefix = "한글테스트🚀".repeat(40);
        let raw_args = format!("{prefix} SECRET_TOKEN_12345 끝🚀한글");
        let summary = store.abort_summary(
            "t1",
            "lin_utf8",
            5,
            "provider.update",
            Some(12),
            Some(&raw_args),
            vec![7],
            |s| s.replace("SECRET_TOKEN_12345", "[REDACTED]"),
        );
        assert_eq!(summary.completed_count, 5);
        assert_eq!(summary.recent_keys.len(), 3);
        assert_eq!(
            summary.recent_keys,
            vec![
                "codecell:lin_utf8:step:2",
                "codecell:lin_utf8:step:3",
                "codecell:lin_utf8:step:4",
            ]
        );
        assert_eq!(summary.possibly_landed_call_ids, vec![7]);
        let args_sum = summary.blocked_call.args_summary.as_deref().unwrap();
        assert!(
            args_sum.len() <= MAX_ARGS_SUMMARY_BYTES,
            "len={}",
            args_sum.len()
        );
        assert!(!args_sum.contains("SECRET_TOKEN_12345"));
        assert!(args_sum.ends_with("… (truncated)"));
        // Also verify redaction when the secret sits at the start before truncation.
        let secret_first = format!("SECRET_TOKEN_12345 {}", "가나다🚀".repeat(120));
        let summary2 = store.abort_summary(
            "t1",
            "lin_utf8",
            5,
            "provider.update",
            Some(12),
            Some(&secret_first),
            Vec::new(),
            |s| s.replace("SECRET_TOKEN_12345", "[REDACTED]"),
        );
        let args_sum2 = summary2.blocked_call.args_summary.as_deref().unwrap();
        assert!(args_sum2.starts_with("[REDACTED] "));
        assert!(args_sum2.len() <= MAX_ARGS_SUMMARY_BYTES);
        assert!(!args_sum2.contains("SECRET_TOKEN_12345"));
        assert!(args_sum2.ends_with("… (truncated)"));
    }

    #[test]
    fn pin_prevents_expiry_and_eviction_while_approval_is_open() {
        let store = CellJournalStore::with_limits(Duration::from_millis(1), 1);
        let args = json!({"x": 1});
        let fp = step_fingerprint("a.b", &args);
        // Pin first so the 1 ms TTL cannot expire between record_completed and pin_for_request
        // under CPU load.
        store.pin_for_request(
            "t1",
            "lin_pinned",
            "req_pin",
            Some(Instant::now() + Duration::from_secs(3600)),
        );
        store
            .record_completed(
                "t1",
                "lin_pinned",
                0,
                "a.b",
                fp,
                step_key("lin_pinned", 0),
                json!(1),
            )
            .unwrap();
        // Inserting another lineage must not evict the pinned lineage.
        store
            .record_completed(
                "t2",
                "lin_other",
                0,
                "c.d",
                step_fingerprint("c.d", &args),
                step_key("lin_other", 0),
                json!(2),
            )
            .unwrap();
        let hit = store.replay_or_admit("t1", "lin_pinned", 0, "a.b", &args);
        assert!(matches!(hit, ReplayDecision::ReplayHit { .. }));
        store.unpin_for_request("req_pin");
    }

    #[test]
    fn line_preserving_redaction_keeps_exact_line_count() {
        let script = "const a = 1;\r\nconst tok = 'SECRET';\nconst b = 2;\nawait goat.call('x');";
        // Simulate a buggy redactor that injects newlines in replacement text.
        let redacted = redact_preserving_lines(script, |line| {
            line.replace("SECRET", "[REDACTED\nMULTILINE\r]")
        });
        assert_eq!(redacted.split('\n').count(), script.split('\n').count());
        assert!(!redacted.contains("SECRET"));
        assert_eq!(redacted.split('\n').nth(3), Some("await goat.call('x');"));
    }

    #[test]
    fn ephemeral_script_store_scopes_by_thread_and_purges_immediately() {
        let store = EphemeralScriptStore::new();
        let id = store.insert("t1", "req_1", "const x = '[REDACTED]';".to_owned());
        assert!(id.starts_with("cblob_"));
        assert_eq!(
            store.get("t1", &id).as_deref(),
            Some("const x = '[REDACTED]';")
        );
        assert_eq!(store.get("t2", &id), None, "cross-thread read must fail");
        assert!(store.purge_request("req_1"));
        assert!(!store.purge_request("req_1"));
        assert_eq!(store.get("t1", &id), None);

        let id2 = store.insert("t1", "req_2", "line1\nline2".to_owned());
        let id3 = store.insert("t2", "req_3", "other".to_owned());
        store.purge_thread("t1");
        assert_eq!(store.get("t1", &id2), None);
        assert_eq!(store.get("t2", &id3).as_deref(), Some("other"));
    }

    #[cfg(unix)]
    #[test]
    fn durable_sqlite_journal_refuses_symlinks_enforces_0600_and_configures_wal_limits() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let open_dir = dir.path().join("open755");
        std::fs::create_dir(&open_dir).unwrap();
        std::fs::set_permissions(&open_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        // (a) Symlinked db_path, -wal, and -shm must fail closed.
        let target = open_dir.join("real.sqlite");
        std::fs::write(&target, b"").unwrap();
        let symlink_db = open_dir.join("link.sqlite");
        std::os::unix::fs::symlink(&target, &symlink_db).unwrap();
        assert!(
            CellJournalStore::open(&symlink_db).is_err(),
            "opening a symlinked journal db_path must fail closed"
        );

        let wal_target = open_dir.join("wal-target");
        std::fs::write(&wal_target, b"").unwrap();
        let db_with_wal_link = open_dir.join("wal_link.sqlite");
        let wal_link = open_dir.join("wal_link.sqlite-wal");
        std::os::unix::fs::symlink(&wal_target, &wal_link).unwrap();
        assert!(
            CellJournalStore::open(&db_with_wal_link).is_err(),
            "opening a journal with symlinked -wal sidecar must fail closed"
        );

        let shm_target = open_dir.join("shm-target");
        std::fs::write(&shm_target, b"").unwrap();
        let db_with_shm_link = open_dir.join("shm_link.sqlite");
        let shm_link = open_dir.join("shm_link.sqlite-shm");
        std::os::unix::fs::symlink(&shm_target, &shm_link).unwrap();
        assert!(
            CellJournalStore::open(&db_with_shm_link).is_err(),
            "opening a journal with symlinked -shm sidecar must fail closed"
        );

        // (b) Under 0755 dir, .sqlite, -wal, and -shm must all have mode & 0o077 == 0 (0o600).
        let db_path = open_dir.join("code_cell_journals.sqlite");
        let store = CellJournalStore::open(&db_path).unwrap();
        store.create_lineage("t1", "lin_perm");

        let db_mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            db_mode & 0o077,
            0,
            "journal .sqlite must not be group/world accessible (got {db_mode:o})"
        );
        for suffix in ["-wal", "-shm"] {
            let mut os = db_path.as_os_str().to_os_string();
            os.push(suffix);
            let sidecar = std::path::PathBuf::from(os);
            assert!(
                sidecar.exists(),
                "expected WAL sidecar {suffix} to exist while journal is open"
            );
            let sidecar_mode = std::fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                sidecar_mode & 0o077,
                0,
                "journal {suffix} sidecar must not be group/world accessible (got {sidecar_mode:o})"
            );
        }

        // (c) auto_vacuum = INCREMENTAL (2) and journal_size_limit = 67108864 (64 MiB).
        let conn = store.conn.lock().unwrap();
        let auto_vacuum: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            auto_vacuum, 2,
            "expected PRAGMA auto_vacuum = INCREMENTAL (2)"
        );
        let journal_size_limit: i64 = conn
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        assert_eq!(
            journal_size_limit, 67_108_864,
            "expected PRAGMA journal_size_limit = 67108864 (64 MiB)"
        );
    }
}
