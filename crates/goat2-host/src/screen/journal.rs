//! Host-authoritative durable SQLite cell journal (`lineageId` replay, unknown-outcome fencing,
//! and idempotency conflict detection) plus ephemeral redacted script storage for Code Mode
//! (`goat_run`, D-2026-12-01-R §9.5).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_contracts::CodeCellCompletedStep;
use rusqlite::{Connection, OptionalExtension, params};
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
const KV_MAX_THREADS: usize = 256;

/// Error returned by per-thread bounded KV operations (`goat.store`, `goat.load`, `goat.delete`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KvError {
    InvalidKey,
    ValueTooLarge,
    EntryLimit,
    TotalBytesLimit,
    Storage(String),
}

impl KvError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidKey => "invalid_argument",
            Self::ValueTooLarge | Self::EntryLimit | Self::TotalBytesLimit => "kv_limit",
            Self::Storage(_) => "internal",
        }
    }

    pub fn reason(&self) -> &'static str {
        match self {
            Self::InvalidKey => "invalid_kv_key",
            Self::ValueTooLarge => "kv_value_too_large",
            Self::EntryLimit => "kv_entry_limit",
            Self::TotalBytesLimit => "kv_bytes_limit",
            Self::Storage(_) => "kv_storage_error",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::InvalidKey => {
                "KV key must be 1..=128 UTF-8 bytes without control characters.".to_owned()
            }
            Self::ValueTooLarge => "KV value exceeds 16 KiB limit.".to_owned(),
            Self::EntryLimit => "Per-thread KV entry limit (64) reached.".to_owned(),
            Self::TotalBytesLimit => "Per-thread KV storage limit (128 KiB) reached.".to_owned(),
            Self::Storage(msg) => msg.clone(),
        }
    }
}

/// Validate a Code Mode KV key (1..=128 UTF-8 bytes, no ASCII control characters).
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
    thread_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    value_bytes INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    PRIMARY KEY (thread_id, key)
);
CREATE INDEX IF NOT EXISTS idx_code_cell_kv_expires
    ON code_cell_kv(expires_at_ms);
CREATE INDEX IF NOT EXISTS idx_code_cell_kv_thread_updated
    ON code_cell_kv(thread_id, updated_at_ms);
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
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        Self::init_conn(&conn, true)?;
        Ok(Self {
            conn: Mutex::new(conn),
            ttl_ms: duration_to_ms(ttl).max(1),
            max_lineages: max_lineages.max(1),
        })
    }

    fn init_conn(conn: &Connection, durable: bool) -> Result<(), rusqlite::Error> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        if durable {
            conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        }
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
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

    /// Store a bounded JSON value under `(thread_id, key)` with TTL and per-thread/global quotas.
    pub fn kv_store(&self, thread_id: &str, key: &str, value: &Value) -> Result<(), KvError> {
        if !is_valid_kv_key(key) {
            return Err(KvError::InvalidKey);
        }
        let value_json = serde_json::to_string(value)
            .map_err(|e| KvError::Storage(format!("kv serialize failed: {e}")))?;
        let value_bytes = value_json.len();
        if value_bytes > KV_MAX_VALUE_BYTES {
            return Err(KvError::ValueTooLarge);
        }
        let now_ms = now_epoch_ms();
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM code_cell_kv WHERE expires_at_ms <= ?1",
            params![now_ms],
        )
        .map_err(|e| KvError::Storage(format!("kv prune failed: {e}")))?;

        let existing_value_bytes: Option<usize> = conn
            .query_row(
                "SELECT value_bytes FROM code_cell_kv WHERE thread_id = ?1 AND key = ?2",
                params![thread_id, key],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| KvError::Storage(format!("kv lookup failed: {e}")))?
            .map(|n| n.max(0) as usize);

        let (count, total_bytes): (usize, usize) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CAST(LENGTH(CAST(key AS BLOB)) AS INTEGER) + value_bytes), 0)
                 FROM code_cell_kv
                 WHERE thread_id = ?1",
                params![thread_id],
                |r| {
                    let c: i64 = r.get(0)?;
                    let b: i64 = r.get(1)?;
                    Ok((c.max(0) as usize, b.max(0) as usize))
                },
            )
            .map_err(|e| KvError::Storage(format!("kv usage query failed: {e}")))?;

        let new_entry_bytes = key.len().saturating_add(value_bytes);
        let (next_count, next_total_bytes) = match existing_value_bytes {
            Some(old_value_bytes) => {
                let old_entry_bytes = key.len().saturating_add(old_value_bytes);
                (
                    count,
                    total_bytes
                        .saturating_sub(old_entry_bytes)
                        .saturating_add(new_entry_bytes),
                )
            }
            None => (
                count.saturating_add(1),
                total_bytes.saturating_add(new_entry_bytes),
            ),
        };
        if existing_value_bytes.is_none() && next_count > KV_MAX_ENTRIES_PER_THREAD {
            return Err(KvError::EntryLimit);
        }
        if next_total_bytes > KV_MAX_TOTAL_BYTES_PER_THREAD {
            return Err(KvError::TotalBytesLimit);
        }

        if count == 0 {
            loop {
                let distinct_threads: usize = conn
                    .query_row(
                        "SELECT COUNT(DISTINCT thread_id) FROM code_cell_kv",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(|e| KvError::Storage(format!("kv thread count failed: {e}")))?
                    .max(0) as usize;
                if distinct_threads < KV_MAX_THREADS {
                    break;
                }
                let victim_thread: Option<String> = conn
                    .query_row(
                        "SELECT thread_id
                         FROM code_cell_kv
                         GROUP BY thread_id
                         ORDER BY MAX(updated_at_ms) ASC
                         LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| KvError::Storage(format!("kv eviction lookup failed: {e}")))?;
                let Some(victim) = victim_thread else {
                    break;
                };
                conn.execute(
                    "DELETE FROM code_cell_kv WHERE thread_id = ?1",
                    params![victim],
                )
                .map_err(|e| KvError::Storage(format!("kv eviction delete failed: {e}")))?;
            }
        }

        conn.execute(
            "INSERT INTO code_cell_kv
             (thread_id, key, value_json, value_bytes, updated_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(thread_id, key) DO UPDATE SET
                 value_json = excluded.value_json,
                 value_bytes = excluded.value_bytes,
                 updated_at_ms = excluded.updated_at_ms,
                 expires_at_ms = excluded.expires_at_ms",
            params![
                thread_id,
                key,
                value_json,
                value_bytes as i64,
                now_ms,
                expires_at_ms
            ],
        )
        .map_err(|e| KvError::Storage(format!("kv store failed: {e}")))?;
        Ok(())
    }

    /// Load a non-expired JSON value for `(thread_id, key)`.
    pub fn kv_load(&self, thread_id: &str, key: &str) -> Result<Option<Value>, KvError> {
        if !is_valid_kv_key(key) {
            return Err(KvError::InvalidKey);
        }
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "DELETE FROM code_cell_kv WHERE thread_id = ?1 AND key = ?2 AND expires_at_ms <= ?3",
            params![thread_id, key, now_ms],
        );
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM code_cell_kv
                 WHERE thread_id = ?1 AND key = ?2 AND expires_at_ms > ?3",
                params![thread_id, key, now_ms],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KvError::Storage(format!("kv load failed: {e}")))?;
        match raw {
            Some(json_str) => serde_json::from_str::<Value>(&json_str)
                .map(Some)
                .map_err(|e| KvError::Storage(format!("kv parse failed: {e}"))),
            None => Ok(None),
        }
    }

    /// Delete `(thread_id, key)` if present and unexpired, returning whether an entry was removed.
    pub fn kv_delete(&self, thread_id: &str, key: &str) -> Result<bool, KvError> {
        if !is_valid_kv_key(key) {
            return Err(KvError::InvalidKey);
        }
        let now_ms = now_epoch_ms();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "DELETE FROM code_cell_kv WHERE thread_id = ?1 AND key = ?2 AND expires_at_ms <= ?3",
            params![thread_id, key, now_ms],
        );
        let changed = conn
            .execute(
                "DELETE FROM code_cell_kv WHERE thread_id = ?1 AND key = ?2",
                params![thread_id, key],
            )
            .map_err(|e| KvError::Storage(format!("kv delete failed: {e}")))?;
        Ok(changed > 0)
    }

    /// Remove all KV entries belonging to `thread_id`.
    pub fn purge_thread_kv(&self, thread_id: &str) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "DELETE FROM code_cell_kv WHERE thread_id = ?1",
            params![thread_id],
        );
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

    #[test]
    fn kv_store_load_delete_null_and_thread_isolation() {
        let store = CellJournalStore::new();
        assert_eq!(store.kv_load("t1", "missing"), Ok(None));
        assert_eq!(store.kv_delete("t1", "missing"), Ok(false));

        let payload = json!({"step": 2, "items": ["a", "b"]});
        store.kv_store("t1", "state", &payload).unwrap();
        store.kv_store("t1", "explicit_null", &Value::Null).unwrap();

        assert_eq!(store.kv_load("t1", "state"), Ok(Some(payload.clone())));
        assert_eq!(store.kv_load("t1", "explicit_null"), Ok(Some(Value::Null)));
        assert_eq!(store.kv_load("t2", "state"), Ok(None));
        assert_eq!(store.kv_load("t2", "explicit_null"), Ok(None));

        assert_eq!(store.kv_delete("t1", "state"), Ok(true));
        assert_eq!(store.kv_delete("t1", "state"), Ok(false));
        assert_eq!(store.kv_load("t1", "state"), Ok(None));

        store.kv_store("t2", "other", &json!(1)).unwrap();
        store.purge_thread_kv("t1");
        assert_eq!(store.kv_load("t1", "explicit_null"), Ok(None));
        assert_eq!(store.kv_load("t2", "other"), Ok(Some(json!(1))));
    }

    #[test]
    fn kv_enforces_invalid_key_value_entry_and_total_byte_limits() {
        let store = CellJournalStore::new();

        // Invalid keys: empty, control chars, DEL, >128 bytes.
        assert_eq!(
            store.kv_store("t1", "", &json!(1)),
            Err(KvError::InvalidKey)
        );
        assert_eq!(
            store.kv_store("t1", "bad\nkey", &json!(1)),
            Err(KvError::InvalidKey)
        );
        assert_eq!(
            store.kv_store("t1", "bad\x7fkey", &json!(1)),
            Err(KvError::InvalidKey)
        );
        let too_long_key = "k".repeat(KV_MAX_KEY_BYTES + 1);
        assert_eq!(
            store.kv_store("t1", &too_long_key, &json!(1)),
            Err(KvError::InvalidKey)
        );
        assert_eq!(store.kv_load("t1", ""), Err(KvError::InvalidKey));
        assert_eq!(store.kv_delete("t1", ""), Err(KvError::InvalidKey));
        let max_key = "k".repeat(KV_MAX_KEY_BYTES);
        store.kv_store("t1", &max_key, &json!("ok")).unwrap();
        store.kv_delete("t1", &max_key).unwrap();

        // Value size limit (> 16 KiB).
        let huge_val = Value::String("x".repeat(KV_MAX_VALUE_BYTES));
        assert_eq!(
            store.kv_store("t1", "huge", &huge_val),
            Err(KvError::ValueTooLarge)
        );

        // Entry limit (64) + overwrite does not increment count.
        for i in 0..KV_MAX_ENTRIES_PER_THREAD {
            store.kv_store("t1", &format!("k_{i}"), &json!(i)).unwrap();
        }
        assert_eq!(
            store.kv_store("t1", "k_overflow", &json!(999)),
            Err(KvError::EntryLimit)
        );
        // Overwriting an existing key succeeds and updates its value cleanly.
        store.kv_store("t1", "k_0", &json!("updated")).unwrap();
        assert_eq!(store.kv_load("t1", "k_0"), Ok(Some(json!("updated"))));

        // Total bytes limit (128 KiB) on a separate thread + overwrite reclaiming bytes.
        let chunk = Value::String("a".repeat(16 * 1024 - 16)); // serialized 16370 bytes
        for i in 0..8 {
            store
                .kv_store("t_bytes", &format!("b_{i}"), &chunk)
                .unwrap();
        }
        // 8 * 16373 = 130984 bytes; adding 16380 bytes pushes over 131072 bytes.
        assert_eq!(
            store.kv_store("t_bytes", "b_overflow", &chunk),
            Err(KvError::TotalBytesLimit)
        );
        // Overwriting b_0 with a tiny value shrinks total bytes so b_overflow now fits!
        store.kv_store("t_bytes", "b_0", &json!(1)).unwrap();
        store.kv_store("t_bytes", "b_overflow", &chunk).unwrap();
    }

    #[test]
    fn kv_ttl_expiration_hides_and_cleans_expired_entries() {
        let store = CellJournalStore::with_limits(Duration::from_millis(5), 16);
        store.kv_store("t1", "ephemeral", &json!({"a": 1})).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(store.kv_load("t1", "ephemeral"), Ok(None));
        assert_eq!(store.kv_delete("t1", "ephemeral"), Ok(false));
    }
}
