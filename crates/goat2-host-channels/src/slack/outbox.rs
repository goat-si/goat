//! Durable SQLite-backed outbound Slack reply outbox ledger ("Ledge").
//!
//! Guarantees:
//! - Idempotent enqueue per `(connection_id, idempotency_key)`
//! - Monotonic `lease_seq` fencing persisted in SQLite so stale holders cannot claim or mutate rows
//! - Exponential backoff + explicit HTTP 429 `Retry-After` override
//! - Automatic transition to `dead_letter` once `attempts >= max_attempts`
//! - `ambiguous` for a send whose outcome is unknown (timeout, dropped connection, or a holder that
//!   stopped while the row was `in_flight`): never claimed again, so a reply is never posted twice
//! - Mandatory secret redaction on every persisted `last_error`

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{ReplyAddress, SlackOutboxEntry, SlackOutboxStatus};
use rusqlite::{Connection, Row, TransactionBehavior, params};

use super::redact_slack_error;
use crate::live_progress::ReplyState;
use crate::outbox_fence::{
    OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT, OUTBOX_TERMINAL_RETENTION_MS, OutboxFenceError,
    OutboxRowMeta, OutboxStatus, OutboxStoreSpec, OutboxTables, RetryRequest, SLACK_OUTBOX,
    advance_fence_tx, check_and_advance_fence, claim_due_entries, fold_reply_state,
    has_active_outbox, i64_to_u64, impl_outbox_status_conversions, mark_delivered_tx,
    mark_retryable_tx, mark_terminal_tx, max_observed_fence, prune_terminal_batch,
    settle_stale_in_flight_tx, u64_to_i64,
};

/// Default maximum delivery attempts before transitioning to `dead_letter`.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Default initial exponential retry backoff (1 second).
pub const DEFAULT_BASE_BACKOFF_MS: u64 = 1_000;
/// Default exponential retry backoff cap (60 seconds).
pub const DEFAULT_MAX_BACKOFF_MS: u64 = 60_000;
/// Default retention window for terminal outbox rows (`delivered`, `failed`, `dead_letter`,
/// `ambiguous`): 7 days in milliseconds.
pub const SLACK_OUTBOX_TERMINAL_RETENTION_MS: u64 = OUTBOX_TERMINAL_RETENTION_MS;

const SLACK_OUTBOX_COLS: &str = "outbox_id, connection_id, idempotency_key, lease_seq, \
    reply_address_json, text, status, attempts, max_attempts, next_attempt_at_ms, \
    created_at_ms, updated_at_ms, last_error, slack_message_ts";

/// Retry and backoff policy for [`SlackOutboxLedger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlackOutboxConfig {
    pub max_attempts: u32,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
}

impl Default for SlackOutboxConfig {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            base_backoff_ms: DEFAULT_BASE_BACKOFF_MS,
            max_backoff_ms: DEFAULT_MAX_BACKOFF_MS,
        }
    }
}

/// Request to durably enqueue an outbound Slack reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEnqueueRequest {
    pub connection_id: String,
    pub idempotency_key: String,
    pub lease_seq: u64,
    pub reply_address: ReplyAddress,
    pub text: String,
    pub max_attempts: Option<u32>,
}

/// Result of an idempotent outbox enqueue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEnqueueOutcome {
    pub entry: SlackOutboxEntry,
    /// `true` if a new row was created, `false` if an existing row for `(connection_id, idempotency_key)` was returned.
    pub created: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum OutboxError {
    #[error("stale lease fence {provided} (highest observed: {highest})")]
    StaleLeaseFence { provided: u64, highest: u64 },
    #[error("outbox entry not found: {0}")]
    NotFound(String),
    #[error("outbox entry {outbox_id} is in terminal status {status}")]
    OutboxTerminal { outbox_id: String, status: String },
    #[error("invalid outbox request: {0}")]
    InvalidInput(String),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<OutboxFenceError> for OutboxError {
    fn from(err: OutboxFenceError) -> Self {
        match err {
            OutboxFenceError::StaleLeaseFence { provided, highest } => {
                Self::StaleLeaseFence { provided, highest }
            }
            OutboxFenceError::Terminal { outbox_id, status } => Self::OutboxTerminal {
                outbox_id,
                status: status.to_owned(),
            },
            OutboxFenceError::InvalidStatus(msg) => Self::InvalidInput(msg),
            OutboxFenceError::Sqlite(err) => Self::Sqlite(err),
        }
    }
}

impl_outbox_status_conversions!(SlackOutboxStatus);

struct SlackOutboxSpec;

impl OutboxStoreSpec for SlackOutboxSpec {
    type Entry = SlackOutboxEntry;
    type Error = OutboxError;

    const TABLES: OutboxTables = SLACK_OUTBOX;

    fn fetch_by_id(conn: &Connection, outbox_id: &str) -> Result<Option<Self::Entry>, Self::Error> {
        fetch_by_id(conn, outbox_id)
    }

    fn row_meta(entry: &Self::Entry) -> OutboxRowMeta<'_> {
        OutboxRowMeta {
            connection_id: &entry.connection_id,
            outbox_id: &entry.outbox_id,
            lease_seq: entry.lease_seq,
            status: entry.status.into(),
            attempts: entry.attempts,
            max_attempts: entry.max_attempts,
        }
    }

    fn not_found(outbox_id: String) -> Self::Error {
        OutboxError::NotFound(outbox_id)
    }

    fn map_fence_err(err: OutboxFenceError) -> Self::Error {
        OutboxError::from(err)
    }
}

/// Durable SQLite outbox ledger for Slack outbound messages.
pub struct SlackOutboxLedger {
    conn: Mutex<Connection>,
    config: SlackOutboxConfig,
    writes_since_maintenance: AtomicU64,
}

impl SlackOutboxLedger {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OutboxError> {
        Self::open_with_config(path, SlackOutboxConfig::default())
    }

    pub fn open_with_config(
        path: impl AsRef<Path>,
        config: SlackOutboxConfig,
    ) -> Result<Self, OutboxError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        super::configure_sqlite_connection(&conn, true)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            config: sanitize_config(config),
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    pub fn open_in_memory() -> Result<Self, OutboxError> {
        Self::open_in_memory_with_config(SlackOutboxConfig::default())
    }

    pub fn open_in_memory_with_config(config: SlackOutboxConfig) -> Result<Self, OutboxError> {
        let conn = Connection::open_in_memory()?;
        super::configure_sqlite_connection(&conn, false)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            config: sanitize_config(config),
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    pub fn config(&self) -> SlackOutboxConfig {
        self.config
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls concurrent outbox writers on `SQLITE_BUSY`.
    pub fn maintain(&self, truncate: bool) {
        let conn = self.lock();
        super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    fn maybe_maintain_locked(&self, conn: &Connection, now_ms: Option<u64>) {
        if self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed)
            + 1
            >= super::SLACK_MAINTENANCE_WRITE_INTERVAL
        {
            if let Some(cutoff) =
                now_ms.and_then(|n| n.checked_sub(SLACK_OUTBOX_TERMINAL_RETENTION_MS))
            {
                let _ = prune_terminal_batch(
                    conn,
                    SLACK_OUTBOX,
                    cutoff,
                    OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT,
                );
            }
            super::maintain_sqlite(conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    /// Deletes up to one bounded batch of terminal outbox rows (`delivered`, `failed`,
    /// `dead_letter`, `ambiguous`) whose `updated_at_ms <= older_than_ms` while preserving active
    /// (`pending`, `in_flight`) rows. Returns the number of rows deleted.
    pub fn prune_terminal(&self, older_than_ms: u64) -> Result<usize, OutboxError> {
        let conn = self.lock();
        let removed = prune_terminal_batch(
            &conn,
            SLACK_OUTBOX,
            older_than_ms,
            OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT,
        )?;
        if removed > 0 {
            super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
        Ok(removed)
    }

    /// Returns the highest persisted lease fence across all Slack connections (`0` when empty).
    pub fn max_observed_fence(&self) -> Result<u64, OutboxError> {
        Ok(max_observed_fence(&self.lock(), SLACK_OUTBOX)?)
    }

    /// Persists a higher lease fence for `connection_id`, rejecting any regression.
    pub fn advance_lease_fence(
        &self,
        connection_id: &str,
        lease_seq: u64,
    ) -> Result<(), OutboxError> {
        let mut conn = self.lock();
        advance_fence_tx::<SlackOutboxSpec>(&mut conn, connection_id, lease_seq)?;
        self.maybe_maintain_locked(&conn, None);
        Ok(())
    }

    /// Idempotently enqueues an outbound Slack reply under `(connection_id, idempotency_key)`.
    pub fn enqueue(
        &self,
        req: OutboxEnqueueRequest,
        now_ms: u64,
    ) -> Result<OutboxEnqueueOutcome, OutboxError> {
        if req.connection_id.trim().is_empty() {
            return Err(OutboxError::InvalidInput("empty connection_id".into()));
        }
        if req.idempotency_key.trim().is_empty() {
            return Err(OutboxError::InvalidInput("empty idempotency_key".into()));
        }
        if req.reply_address.channel_id.trim().is_empty() {
            return Err(OutboxError::InvalidInput("empty reply channel_id".into()));
        }

        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, SLACK_OUTBOX, &req.connection_id, req.lease_seq)?;
        if let Some(existing) = fetch_by_idempotency(&tx, &req.connection_id, &req.idempotency_key)?
        {
            tx.commit()?;
            return Ok(OutboxEnqueueOutcome {
                entry: existing,
                created: false,
            });
        }

        let outbox_id = format!("outbox-{}", uuid::Uuid::new_v4());
        let max_attempts = req.max_attempts.unwrap_or(self.config.max_attempts).max(1);
        let reply_json = serde_json::to_string(&req.reply_address)?;
        let now_i64 = u64_to_i64(now_ms);
        tx.execute(
            "INSERT INTO slack_outbox (
                outbox_id, connection_id, idempotency_key, lease_seq,
                reply_address_json, text, status, attempts, max_attempts,
                next_attempt_at_ms, created_at_ms, updated_at_ms,
                last_error, slack_message_ts
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, ?11, NULL, NULL)",
            params![
                outbox_id,
                req.connection_id,
                req.idempotency_key,
                u64_to_i64(req.lease_seq),
                reply_json,
                req.text,
                OutboxStatus::Pending.as_str(),
                max_attempts,
                now_i64,
                now_i64,
                now_i64,
            ],
        )?;
        let entry = SlackOutboxEntry {
            outbox_id,
            connection_id: req.connection_id,
            idempotency_key: req.idempotency_key,
            lease_seq: req.lease_seq,
            reply_address: req.reply_address,
            text: req.text,
            status: SlackOutboxStatus::Pending,
            attempts: 0,
            max_attempts,
            next_attempt_at_ms: now_ms,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            last_error: None,
            slack_message_ts: None,
        };
        tx.commit()?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(OutboxEnqueueOutcome {
            entry,
            created: true,
        })
    }

    /// Claims up to `limit` due `pending` entries for `connection_id`, marking them `in_flight`
    /// under `current_lease_seq`. Rejects stale `current_lease_seq`.
    pub fn claim_due(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<SlackOutboxEntry>, OutboxError> {
        let mut conn = self.lock();
        let claimed = claim_due_entries::<SlackOutboxSpec>(
            &mut conn,
            connection_id,
            current_lease_seq,
            now_ms,
            limit,
        )?;
        if !claimed.is_empty() {
            self.maybe_maintain_locked(&conn, Some(now_ms));
        }
        Ok(claimed)
    }

    /// Marks an entry `delivered` with its Slack message timestamp, checking `lease_seq` fencing
    /// and refusing to mutate finished rows.
    pub fn mark_delivered(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        slack_message_ts: &str,
        now_ms: u64,
    ) -> Result<SlackOutboxEntry, OutboxError> {
        let mut conn = self.lock();
        let updated = mark_delivered_tx::<SlackOutboxSpec, _>(
            &mut conn,
            outbox_id,
            lease_seq,
            slack_message_ts,
            now_ms,
        )?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(updated)
    }

    /// Records a retryable delivery failure (e.g. network hiccup or HTTP 429).
    /// Redacts `raw_error` before persistence; transitions to `dead_letter` once
    /// `attempts >= max_attempts`.
    pub fn mark_retryable_failure(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        retry_after_ms: Option<u64>,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<SlackOutboxEntry, OutboxError> {
        let redacted = redact_slack_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_retryable_tx::<SlackOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            RetryRequest {
                base_backoff_ms: self.config.base_backoff_ms,
                max_backoff_ms: self.config.max_backoff_ms,
                retry_after_ms,
                redacted_error: &redacted,
            },
            now_ms,
        )?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(updated)
    }

    /// Marks an entry permanently `failed` with redacted error text.
    pub fn mark_permanent_failure(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<SlackOutboxEntry, OutboxError> {
        let redacted = redact_slack_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_terminal_tx::<SlackOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            OutboxStatus::Failed,
            &redacted,
            now_ms,
        )?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(updated)
    }

    /// Marks an entry `ambiguous`: the send may have reached Slack, so it is never claimed again.
    pub fn mark_ambiguous(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<SlackOutboxEntry, OutboxError> {
        let redacted = redact_slack_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_terminal_tx::<SlackOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            OutboxStatus::Ambiguous,
            &redacted,
            now_ms,
        )?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(updated)
    }

    /// Settles `in_flight` rows left behind by an older lease (`lease_seq < current_lease_seq`)
    /// into `ambiguous` so they are never sent again. Returns how many rows changed.
    pub fn mark_stale_in_flight_ambiguous(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
    ) -> Result<usize, OutboxError> {
        let mut conn = self.lock();
        let changed = settle_stale_in_flight_tx::<SlackOutboxSpec>(
            &mut conn,
            connection_id,
            current_lease_seq,
            now_ms,
        )?;
        if changed > 0 {
            self.maybe_maintain_locked(&conn, Some(now_ms));
        }
        Ok(changed)
    }

    pub fn get(&self, outbox_id: &str) -> Result<Option<SlackOutboxEntry>, OutboxError> {
        fetch_by_id(&self.lock(), outbox_id)
    }

    pub fn list_by_connection(
        &self,
        connection_id: &str,
    ) -> Result<Vec<SlackOutboxEntry>, OutboxError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SLACK_OUTBOX_COLS} FROM slack_outbox
             WHERE connection_id = ?1 ORDER BY created_at_ms ASC, rowid ASC"
        ))?;
        let mut rows = stmt.query(params![connection_id])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            entries.push(row_to_entry(row)?);
        }
        Ok(entries)
    }

    /// Where the answers of `thread_id` queued since `since_ms` are. Their keys are `notify:<thread>:<seq>` for a
    /// personal bot and `reply:<thread>:<seq>` for one-click, with `#<part>` after the first part.
    pub(crate) fn reply_state(
        &self,
        connection_id: &str,
        thread_id: &str,
        since_ms: u64,
    ) -> Result<ReplyState, OutboxError> {
        let conn = self.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT status FROM slack_outbox
             WHERE connection_id = ?1 AND created_at_ms >= ?2
               AND ((idempotency_key >= ?3 AND idempotency_key < ?4)
                 OR (idempotency_key >= ?5 AND idempotency_key < ?6))",
        )?;
        let rows = stmt.query(params![
            connection_id,
            u64_to_i64(since_ms),
            format!("notify:{thread_id}:"),
            format!("notify:{thread_id};"),
            format!("reply:{thread_id}:"),
            format!("reply:{thread_id};"),
        ])?;
        Ok(fold_reply_state(rows)?)
    }

    /// Returns true if any `pending` or `in_flight` row exists in the Slack outbox.
    pub fn has_active_outbox(&self) -> bool {
        has_active_outbox(&self.lock(), SLACK_OUTBOX, None)
    }
}

fn sanitize_config(cfg: SlackOutboxConfig) -> SlackOutboxConfig {
    let base = cfg.base_backoff_ms.max(1);
    SlackOutboxConfig {
        max_attempts: cfg.max_attempts.max(1),
        base_backoff_ms: base,
        max_backoff_ms: cfg.max_backoff_ms.max(base),
    }
}

fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_outbox (
            outbox_id TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            lease_seq INTEGER NOT NULL,
            reply_address_json TEXT NOT NULL,
            text TEXT NOT NULL,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL,
            max_attempts INTEGER NOT NULL,
            next_attempt_at_ms INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            last_error TEXT,
            slack_message_ts TEXT,
            UNIQUE (connection_id, idempotency_key)
        );
        CREATE INDEX IF NOT EXISTS idx_slack_outbox_due
            ON slack_outbox (connection_id, status, next_attempt_at_ms);
        CREATE INDEX IF NOT EXISTS idx_slack_outbox_terminal_updated
            ON slack_outbox (status, updated_at_ms);
        CREATE TABLE IF NOT EXISTS slack_outbox_fences (
            connection_id TEXT PRIMARY KEY,
            highest_lease_seq INTEGER NOT NULL
        );",
    )
}

fn fetch_by_id(
    conn: &Connection,
    outbox_id: &str,
) -> Result<Option<SlackOutboxEntry>, OutboxError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {SLACK_OUTBOX_COLS} FROM slack_outbox WHERE outbox_id = ?1"
    ))?;
    let mut rows = stmt.query(params![outbox_id])?;
    rows.next()?.map(row_to_entry).transpose()
}

fn fetch_by_idempotency(
    conn: &Connection,
    connection_id: &str,
    idempotency_key: &str,
) -> Result<Option<SlackOutboxEntry>, OutboxError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {SLACK_OUTBOX_COLS} FROM slack_outbox
         WHERE connection_id = ?1 AND idempotency_key = ?2"
    ))?;
    let mut rows = stmt.query(params![connection_id, idempotency_key])?;
    rows.next()?.map(row_to_entry).transpose()
}

fn row_to_entry(row: &Row<'_>) -> Result<SlackOutboxEntry, OutboxError> {
    let reply_json: String = row.get(4)?;
    let status_str: String = row.get(6)?;
    Ok(SlackOutboxEntry {
        outbox_id: row.get(0)?,
        connection_id: row.get(1)?,
        idempotency_key: row.get(2)?,
        lease_seq: i64_to_u64(row.get(3)?),
        reply_address: serde_json::from_str(&reply_json)?,
        text: row.get(5)?,
        status: OutboxStatus::parse(&status_str)
            .map(SlackOutboxStatus::from)
            .map_err(OutboxError::InvalidInput)?,
        attempts: row.get(7)?,
        max_attempts: row.get(8)?,
        next_attempt_at_ms: i64_to_u64(row.get(9)?),
        created_at_ms: i64_to_u64(row.get(10)?),
        updated_at_ms: i64_to_u64(row.get(11)?),
        last_error: row.get(12)?,
        slack_message_ts: row.get(13)?,
    })
}
