//! Durable SQLite hold queue for quota/rate-limited turns keyed by `resets_at_unix_ms`.
//!
//! Persists held turns in a dedicated WAL SQLite database (`limit_auto_resume.sqlite`) with
//! `synchronous = FULL` so holds survive host restarts cleanly, dequeue deterministically in
//! `(next_attempt_at_unix_ms, resets_at_unix_ms, seq, thread_id)` order, support crash-safe
//! lease-fenced claiming (`claim_due` / `ack_resumed` / `nack_retry` / `release_all_leases`),
//! and cancel immediately when a user stops or clears the thread.
//!
//! A hold's `payload_json` is the caller's resume request and is stored byte for byte, like the
//! thread's own history: rewriting it would change the turn that resumes. Provider error text
//! belongs in `reason`, which is redacted before it is written. Never put credentials in the
//! payload.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{RequestId, RunId, ThreadId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::fsutil::{new_uuid, validate_thread_id};

/// Default filename inside a GOAT data directory.
pub const LIMIT_AUTO_RESUME_FILE: &str = "limit_auto_resume.sqlite";
/// Maximum serialized byte size for a hold's `payload_json`.
pub const MAX_HOLD_PAYLOAD_BYTES: usize = 256 * 1024;
/// Maximum UTF-8 byte size for a hold's `reason`.
pub const MAX_HOLD_REASON_BYTES: usize = 4 * 1024;
/// Maximum length for `provider_instance_id`.
pub const MAX_PROVIDER_ID_BYTES: usize = 128;
/// Maximum length for `run_id` or `request_id`.
pub const MAX_IDENTIFIER_BYTES: usize = 256;
/// Upper bound on a single dequeue/claim/peek batch.
pub const MAX_DEQUEUE_BATCH: usize = 512;

const SCHEMA_VERSION: i64 = 1;

const SCHEMA_SQL: &str = r#"
CREATE TABLE limit_auto_resume_holds (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id TEXT NOT NULL UNIQUE,
    run_id TEXT,
    request_id TEXT,
    provider_instance_id TEXT NOT NULL,
    resets_at_unix_ms INTEGER NOT NULL CHECK (resets_at_unix_ms >= 0),
    enqueued_at_unix_ms INTEGER NOT NULL CHECK (enqueued_at_unix_ms >= 0),
    next_attempt_at_unix_ms INTEGER NOT NULL CHECK (next_attempt_at_unix_ms >= 0),
    reason TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
    lease_token TEXT,
    lease_expires_at_unix_ms INTEGER CHECK (lease_expires_at_unix_ms IS NULL OR lease_expires_at_unix_ms >= 0),
    CHECK ((lease_token IS NULL) = (lease_expires_at_unix_ms IS NULL))
);

CREATE INDEX idx_limit_auto_resume_due
    ON limit_auto_resume_holds(next_attempt_at_unix_ms, resets_at_unix_ms, seq, thread_id);
"#;

/// Errors returned by [LimitAutoResumeQueue].
#[derive(Debug, thiserror::Error)]
pub enum LimitAutoResumeError {
    #[error("limit auto-resume SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("limit auto-resume SQLite open failed: {source} ({diagnostic})")]
    SqliteOpen {
        #[source]
        source: rusqlite::Error,
        diagnostic: Box<crate::sqlite_open_diag::SqliteOpenDiagnostic>,
    },
    #[error("unsupported limit auto-resume schema version {0}")]
    SchemaVersion(i64),
    #[error("SQLite did not enable WAL mode for limit auto-resume queue")]
    WalUnavailable,
    #[error("invalid thread id: {0}")]
    InvalidThreadId(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("invalid hold payload JSON: {0}")]
    InvalidPayload(String),
    #[error("hold payload exceeds {limit} bytes")]
    PayloadTooLarge { limit: usize },
    #[error("hold reason exceeds {limit} bytes")]
    ReasonTooLarge { limit: usize },
    #[error("integer timestamp or count overflow")]
    IntegerRange,
}

type Result<T> = std::result::Result<T, LimitAutoResumeError>;

impl LimitAutoResumeError {
    fn sqlite_open(path: &Path, source: rusqlite::Error) -> Self {
        if crate::sqlite_open_diag::is_open_storage_error(&source) {
            Self::SqliteOpen {
                diagnostic: Box::new(crate::sqlite_open_diag::probe_sqlite_open_failure(
                    path, &source,
                )),
                source,
            }
        } else {
            Self::Sqlite(source)
        }
    }

    pub fn sqlite_open_diagnostic(&self) -> Option<&crate::sqlite_open_diag::SqliteOpenDiagnostic> {
        match self {
            Self::SqliteOpen { diagnostic, .. } => Some(diagnostic),
            _ => None,
        }
    }
}

/// Input record to enqueue or replace a thread's durable usage-limit hold.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewLimitAutoResumeHold {
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub request_id: Option<RequestId>,
    pub provider_instance_id: String,
    pub resets_at_unix_ms: i64,
    pub enqueued_at_unix_ms: i64,
    pub reason: String,
    pub payload_json: String,
}

impl fmt::Debug for NewLimitAutoResumeHold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewLimitAutoResumeHold")
            .field("thread_id", &self.thread_id)
            .field("run_id", &self.run_id)
            .field("request_id", &self.request_id)
            .field("provider_instance_id", &self.provider_instance_id)
            .field("resets_at_unix_ms", &self.resets_at_unix_ms)
            .field("enqueued_at_unix_ms", &self.enqueued_at_unix_ms)
            .field("payload_json", &"<redacted>")
            .finish()
    }
}

/// Persisted hold row returned by [LimitAutoResumeQueue].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitAutoResumeHold {
    pub seq: i64,
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub request_id: Option<RequestId>,
    pub provider_instance_id: String,
    pub resets_at_unix_ms: i64,
    pub enqueued_at_unix_ms: i64,
    pub next_attempt_at_unix_ms: i64,
    pub reason: String,
    pub payload_json: String,
    pub attempt_count: u32,
    pub lease_token: Option<String>,
    pub lease_expires_at_unix_ms: Option<i64>,
}

impl fmt::Debug for LimitAutoResumeHold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LimitAutoResumeHold")
            .field("seq", &self.seq)
            .field("thread_id", &self.thread_id)
            .field("run_id", &self.run_id)
            .field("request_id", &self.request_id)
            .field("provider_instance_id", &self.provider_instance_id)
            .field("resets_at_unix_ms", &self.resets_at_unix_ms)
            .field("next_attempt_at_unix_ms", &self.next_attempt_at_unix_ms)
            .field("attempt_count", &self.attempt_count)
            .field("leased", &self.lease_token.is_some())
            .field("lease_expires_at_unix_ms", &self.lease_expires_at_unix_ms)
            .field("payload_json", &"<redacted>")
            .finish()
    }
}

/// Durable SQLite-backed hold queue for usage/rate-limited turns.
pub struct LimitAutoResumeQueue {
    conn: Connection,
}

impl fmt::Debug for LimitAutoResumeQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LimitAutoResumeQueue")
            .finish_non_exhaustive()
    }
}

impl LimitAutoResumeQueue {
    /// Opens (or initializes) the queue database at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let map_open = |err: rusqlite::Error| LimitAutoResumeError::sqlite_open(path, err);
        let mut conn = Connection::open(path).map_err(map_open)?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(map_open)?;
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(map_open)?;
        schema_version(&conn)?;

        crate::sqlite_space::prefer_incremental(&conn).map_err(map_open)?;
        let mode: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(map_open)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(LimitAutoResumeError::WalUnavailable);
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(
            None,
            "journal_size_limit",
            crate::sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
        )?;

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if schema_version(&tx)? == 0 {
            tx.execute_batch(SCHEMA_SQL)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        tx.commit()?;
        Ok(Self { conn })
    }

    /// Opens `<data_dir>/limit_auto_resume.sqlite`.
    pub fn open_in_data_dir(data_dir: impl AsRef<Path>) -> Result<Self> {
        Self::open(data_dir.as_ref().join(LIMIT_AUTO_RESUME_FILE))
    }

    /// Durably enqueues (or atomically replaces) the held turn for `hold.thread_id`.
    ///
    /// Replaces any existing hold for the same thread (bumping `seq` for fair tie-breaking,
    /// clearing any stale lease, and resetting `attempt_count` to 0). `reason` is redacted before
    /// it is written; `payload_json` must be valid JSON and is kept byte for byte.
    pub fn enqueue(&mut self, hold: NewLimitAutoResumeHold) -> Result<LimitAutoResumeHold> {
        let validated = validate_and_redact_hold(hold)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM limit_auto_resume_holds WHERE thread_id = ?1",
            params![validated.thread_id.as_str()],
        )?;
        tx.execute(
            "INSERT INTO limit_auto_resume_holds (
                thread_id, run_id, request_id, provider_instance_id,
                resets_at_unix_ms, enqueued_at_unix_ms, next_attempt_at_unix_ms,
                reason, payload_json, attempt_count, lease_token, lease_expires_at_unix_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, NULL)",
            params![
                validated.thread_id.as_str(),
                validated.run_id.as_ref().map(RunId::as_str),
                validated.request_id.as_ref().map(RequestId::as_str),
                validated.provider_instance_id,
                validated.resets_at_unix_ms,
                validated.enqueued_at_unix_ms,
                validated.resets_at_unix_ms,
                validated.reason,
                validated.payload_json,
            ],
        )?;
        let row = load_one(&tx, validated.thread_id.as_str())?.ok_or(
            LimitAutoResumeError::InvalidArgument("inserted row missing"),
        )?;
        tx.commit()?;
        Ok(row)
    }

    /// Returns the persisted hold for `thread_id`, if any.
    pub fn get(&self, thread_id: &ThreadId) -> Result<Option<LimitAutoResumeHold>> {
        load_one(&self.conn, thread_id.as_str())
    }

    /// Returns the total number of held turns currently stored.
    pub fn len(&self) -> Result<usize> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM limit_auto_resume_holds", [], |row| {
                    row.get(0)
                })?;
        usize::try_from(count).map_err(|_| LimitAutoResumeError::IntegerRange)
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    /// Lists all persisted holds in deterministic due order.
    pub fn list_all(&self) -> Result<Vec<LimitAutoResumeHold>> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, thread_id, run_id, request_id, provider_instance_id,
                    resets_at_unix_ms, enqueued_at_unix_ms, next_attempt_at_unix_ms,
                    reason, payload_json, attempt_count, lease_token, lease_expires_at_unix_ms
             FROM limit_auto_resume_holds
             ORDER BY next_attempt_at_unix_ms ASC, resets_at_unix_ms ASC, seq ASC, thread_id ASC",
        )?;
        let rows = stmt.query_map([], decode_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Earliest unix-ms timestamp when any stored hold will next become due or lease-reclaimable.
    ///
    /// Actively leased rows contribute `MAX(next_attempt_at_unix_ms, lease_expires_at_unix_ms)`,
    /// preventing both busy-spinning while a lease is active and indefinite stalls if a worker
    /// dies before acking.
    pub fn next_due_unix_ms(&self) -> Result<Option<i64>> {
        let due: Option<i64> = self.conn.query_row(
            "SELECT MIN(
                CASE
                    WHEN lease_token IS NOT NULL
                         AND lease_expires_at_unix_ms IS NOT NULL
                         AND lease_expires_at_unix_ms > next_attempt_at_unix_ms
                        THEN lease_expires_at_unix_ms
                    ELSE next_attempt_at_unix_ms
                END
            )
            FROM limit_auto_resume_holds",
            [],
            |row| row.get(0),
        )?;
        Ok(due)
    }

    /// Peeks up to `limit` holds that are due and unleased (or lease-expired) at `now_unix_ms`.
    pub fn peek_due(&self, now_unix_ms: i64, limit: usize) -> Result<Vec<LimitAutoResumeHold>> {
        validate_timestamp(now_unix_ms)?;
        let Some(limit_i64) = bounded_limit(limit)? else {
            return Ok(Vec::new());
        };
        select_claimable(&self.conn, now_unix_ms, limit_i64)
    }

    /// Atomically dequeues (removes and returns) up to `limit` due, unleased (or lease-expired)
    /// holds in deterministic `(next_attempt_at_unix_ms, resets_at_unix_ms, seq, thread_id)` order.
    pub fn dequeue_due(
        &mut self,
        now_unix_ms: i64,
        limit: usize,
    ) -> Result<Vec<LimitAutoResumeHold>> {
        validate_timestamp(now_unix_ms)?;
        let Some(limit_i64) = bounded_limit(limit)? else {
            return Ok(Vec::new());
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let due = select_claimable(&tx, now_unix_ms, limit_i64)?;
        if !due.is_empty() {
            let mut delete = tx.prepare("DELETE FROM limit_auto_resume_holds WHERE seq = ?1")?;
            for hold in &due {
                delete.execute(params![hold.seq])?;
            }
        }
        tx.commit()?;
        Ok(due)
    }

    /// Crash-safe two-phase dequeue: atomically leases up to `limit` due holds until
    /// `now_unix_ms + lease_ttl_ms`, incrementing `attempt_count` and returning each hold with
    /// its fencing `lease_token`.
    pub fn claim_due(
        &mut self,
        now_unix_ms: i64,
        limit: usize,
        lease_ttl_ms: i64,
    ) -> Result<Vec<LimitAutoResumeHold>> {
        validate_timestamp(now_unix_ms)?;
        if lease_ttl_ms <= 0 {
            return Err(LimitAutoResumeError::InvalidArgument(
                "lease_ttl_ms must be positive",
            ));
        }
        let lease_expires = now_unix_ms
            .checked_add(lease_ttl_ms)
            .ok_or(LimitAutoResumeError::IntegerRange)?;
        let Some(limit_i64) = bounded_limit(limit)? else {
            return Ok(Vec::new());
        };

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidates = select_claimable(&tx, now_unix_ms, limit_i64)?;
        let mut claimed = Vec::with_capacity(candidates.len());
        if !candidates.is_empty() {
            let mut update = tx.prepare(
                "UPDATE limit_auto_resume_holds
                 SET attempt_count = attempt_count + 1,
                     lease_token = ?2,
                     lease_expires_at_unix_ms = ?3
                 WHERE seq = ?1",
            )?;
            for mut hold in candidates {
                let next_attempts = hold
                    .attempt_count
                    .checked_add(1)
                    .ok_or(LimitAutoResumeError::IntegerRange)?;
                let token = new_uuid();
                update.execute(params![hold.seq, token, lease_expires])?;
                hold.attempt_count = next_attempts;
                hold.lease_token = Some(token);
                hold.lease_expires_at_unix_ms = Some(lease_expires);
                claimed.push(hold);
            }
        }
        tx.commit()?;
        Ok(claimed)
    }

    /// Removes a leased hold once the resumed turn is durably admitted. Returns `false` if the
    /// hold was already cancelled or superseded by a newer lease.
    pub fn ack_resumed(&mut self, thread_id: &ThreadId, lease_token: &str) -> Result<bool> {
        if lease_token.is_empty() {
            return Err(LimitAutoResumeError::InvalidArgument(
                "lease_token must be non-empty",
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute(
            "DELETE FROM limit_auto_resume_holds
             WHERE thread_id = ?1 AND lease_token = ?2",
            params![thread_id.as_str(), lease_token],
        )?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Releases a lease after a transient resume failure and schedules the next retry no earlier
    /// than `MAX(resets_at_unix_ms, retry_at_unix_ms)`. Returns `false` if fenced or cancelled.
    pub fn nack_retry(
        &mut self,
        thread_id: &ThreadId,
        lease_token: &str,
        retry_at_unix_ms: i64,
    ) -> Result<bool> {
        if lease_token.is_empty() {
            return Err(LimitAutoResumeError::InvalidArgument(
                "lease_token must be non-empty",
            ));
        }
        validate_timestamp(retry_at_unix_ms)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE limit_auto_resume_holds
             SET lease_token = NULL,
                 lease_expires_at_unix_ms = NULL,
                 next_attempt_at_unix_ms = MAX(resets_at_unix_ms, ?3)
             WHERE thread_id = ?1 AND lease_token = ?2",
            params![thread_id.as_str(), lease_token, retry_at_unix_ms],
        )?;
        tx.commit()?;
        Ok(updated > 0)
    }

    /// Clears all active leases after a host restart so in-flight holds become immediately
    /// eligible again. Returns the number of released leases.
    pub fn release_all_leases(&mut self) -> Result<usize> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let released = tx.execute(
            "UPDATE limit_auto_resume_holds
             SET lease_token = NULL, lease_expires_at_unix_ms = NULL
             WHERE lease_token IS NOT NULL",
            [],
        )?;
        tx.commit()?;
        Ok(released)
    }

    /// Cancels any held turn for `thread_id` (including actively leased holds) when the user
    /// stops or clears the thread. Returns `true` if a hold was removed.
    pub fn cancel_thread(&mut self, thread_id: &ThreadId) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute(
            "DELETE FROM limit_auto_resume_holds WHERE thread_id = ?1",
            params![thread_id.as_str()],
        )?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Cancels the held turn for `thread_id` only if it matches `run_id`.
    pub fn cancel_run(&mut self, thread_id: &ThreadId, run_id: &RunId) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute(
            "DELETE FROM limit_auto_resume_holds WHERE thread_id = ?1 AND run_id = ?2",
            params![thread_id.as_str(), run_id.as_str()],
        )?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Removes all holds from the queue. Returns the number of removed holds.
    pub fn clear_all(&mut self) -> Result<usize> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute("DELETE FROM limit_auto_resume_holds", [])?;
        tx.commit()?;
        Ok(deleted)
    }
}

fn schema_version(conn: &Connection) -> Result<i64> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != 0 && version != SCHEMA_VERSION {
        return Err(LimitAutoResumeError::SchemaVersion(version));
    }
    Ok(version)
}

fn validate_timestamp(ts: i64) -> Result<()> {
    if ts < 0 {
        return Err(LimitAutoResumeError::InvalidArgument(
            "timestamp must be non-negative unix milliseconds",
        ));
    }
    Ok(())
}

fn bounded_limit(limit: usize) -> Result<Option<i64>> {
    if limit == 0 {
        return Ok(None);
    }
    let capped = limit.min(MAX_DEQUEUE_BATCH);
    i64::try_from(capped)
        .map(Some)
        .map_err(|_| LimitAutoResumeError::IntegerRange)
}

fn validate_and_redact_hold(hold: NewLimitAutoResumeHold) -> Result<NewLimitAutoResumeHold> {
    validate_thread_id(hold.thread_id.as_str())
        .map_err(|e| LimitAutoResumeError::InvalidThreadId(e.to_string()))?;
    validate_timestamp(hold.resets_at_unix_ms)?;
    validate_timestamp(hold.enqueued_at_unix_ms)?;

    let provider = hold.provider_instance_id.trim();
    if provider.is_empty() || provider.len() > MAX_PROVIDER_ID_BYTES || provider.contains('\0') {
        return Err(LimitAutoResumeError::InvalidArgument(
            "provider_instance_id must be 1..=128 bytes without NUL",
        ));
    }
    if let Some(run_id) = &hold.run_id
        && (run_id.as_str().trim().is_empty()
            || run_id.as_str().len() > MAX_IDENTIFIER_BYTES
            || run_id.as_str().contains('\0'))
    {
        return Err(LimitAutoResumeError::InvalidArgument(
            "run_id must be non-empty and <= 256 bytes without NUL",
        ));
    }
    if let Some(request_id) = &hold.request_id
        && (request_id.as_str().trim().is_empty()
            || request_id.as_str().len() > MAX_IDENTIFIER_BYTES
            || request_id.as_str().contains('\0'))
    {
        return Err(LimitAutoResumeError::InvalidArgument(
            "request_id must be non-empty and <= 256 bytes without NUL",
        ));
    }

    // Check raw byte caps BEFORE parsing or running regex redaction (DoS guard).
    if hold.reason.len() > MAX_HOLD_REASON_BYTES {
        return Err(LimitAutoResumeError::ReasonTooLarge {
            limit: MAX_HOLD_REASON_BYTES,
        });
    }
    if hold.payload_json.len() > MAX_HOLD_PAYLOAD_BYTES {
        return Err(LimitAutoResumeError::PayloadTooLarge {
            limit: MAX_HOLD_PAYLOAD_BYTES,
        });
    }

    // Validate only: the payload is the turn to resume and must come back unchanged.
    serde_json::from_str::<serde::de::IgnoredAny>(&hold.payload_json).map_err(|e| {
        LimitAutoResumeError::InvalidPayload(format!("line {} col {}", e.line(), e.column()))
    })?;

    let mut redacted_reason = goat2_secret_redaction::redact_diagnostic(&hold.reason);
    if redacted_reason.len() > MAX_HOLD_REASON_BYTES {
        let mut end = MAX_HOLD_REASON_BYTES;
        while end > 0 && !redacted_reason.is_char_boundary(end) {
            end -= 1;
        }
        redacted_reason.truncate(end);
    }

    Ok(NewLimitAutoResumeHold {
        thread_id: hold.thread_id,
        run_id: hold.run_id,
        request_id: hold.request_id,
        provider_instance_id: provider.to_owned(),
        resets_at_unix_ms: hold.resets_at_unix_ms,
        enqueued_at_unix_ms: hold.enqueued_at_unix_ms,
        reason: redacted_reason,
        payload_json: hold.payload_json,
    })
}

fn select_claimable(
    conn: &Connection,
    now_unix_ms: i64,
    limit: i64,
) -> Result<Vec<LimitAutoResumeHold>> {
    let mut stmt = conn.prepare(
        "SELECT seq, thread_id, run_id, request_id, provider_instance_id,
                resets_at_unix_ms, enqueued_at_unix_ms, next_attempt_at_unix_ms,
                reason, payload_json, attempt_count, lease_token, lease_expires_at_unix_ms
         FROM limit_auto_resume_holds
         WHERE next_attempt_at_unix_ms <= ?1
           AND (lease_token IS NULL OR lease_expires_at_unix_ms <= ?1)
         ORDER BY next_attempt_at_unix_ms ASC, resets_at_unix_ms ASC, seq ASC, thread_id ASC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![now_unix_ms, limit], decode_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn load_one(conn: &Connection, thread_id: &str) -> Result<Option<LimitAutoResumeHold>> {
    conn.query_row(
        "SELECT seq, thread_id, run_id, request_id, provider_instance_id,
                resets_at_unix_ms, enqueued_at_unix_ms, next_attempt_at_unix_ms,
                reason, payload_json, attempt_count, lease_token, lease_expires_at_unix_ms
         FROM limit_auto_resume_holds
         WHERE thread_id = ?1",
        params![thread_id],
        decode_row,
    )
    .optional()
    .map_err(Into::into)
}

fn decode_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LimitAutoResumeHold> {
    let thread_id: String = row.get(1)?;
    let run_id: Option<String> = row.get(2)?;
    let request_id: Option<String> = row.get(3)?;
    let attempts_raw: i64 = row.get(10)?;
    let attempt_count = u32::try_from(attempts_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Integer, Box::new(e))
    })?;
    Ok(LimitAutoResumeHold {
        seq: row.get(0)?,
        thread_id: ThreadId::from(thread_id),
        run_id: run_id.map(RunId::from),
        request_id: request_id.map(RequestId::new),
        provider_instance_id: row.get(4)?,
        resets_at_unix_ms: row.get(5)?,
        enqueued_at_unix_ms: row.get(6)?,
        next_attempt_at_unix_ms: row.get(7)?,
        reason: row.get(8)?,
        payload_json: row.get(9)?,
        attempt_count,
        lease_token: row.get(11)?,
        lease_expires_at_unix_ms: row.get(12)?,
    })
}
