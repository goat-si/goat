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
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::redact_slack_error;
use crate::live_progress::ReplyState;

/// Default maximum delivery attempts before transitioning to `dead_letter`.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Default initial exponential retry backoff (1 second).
pub const DEFAULT_BASE_BACKOFF_MS: u64 = 1_000;
/// Default exponential retry backoff cap (60 seconds).
pub const DEFAULT_MAX_BACKOFF_MS: u64 = 60_000;
/// Default retention window for terminal outbox rows (`delivered`, `failed`, `dead_letter`,
/// `ambiguous`): 7 days in milliseconds.
pub const SLACK_OUTBOX_TERMINAL_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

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
    #[error("invalid outbox request: {0}")]
    InvalidInput(String),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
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

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls concurrent outbox writers on `SQLITE_BUSY`.
    pub fn maintain(&self, truncate: bool) {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    fn maybe_maintain_locked(&self, conn: &Connection, now_ms: Option<u64>) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= super::SLACK_MAINTENANCE_WRITE_INTERVAL {
            if let Some(cutoff) =
                now_ms.and_then(|n| n.checked_sub(SLACK_OUTBOX_TERMINAL_RETENTION_MS))
            {
                let _ = prune_terminal_locked(conn, cutoff);
            }
            super::maintain_sqlite(conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    /// Deletes terminal outbox rows (`delivered`, `failed`, `dead_letter`, `ambiguous`) whose
    /// `updated_at_ms <= older_than_ms` while preserving active (`pending`, `in_flight`) rows.
    /// Returns the number of rows deleted.
    pub fn prune_terminal(&self, older_than_ms: u64) -> Result<usize, OutboxError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let removed = prune_terminal_locked(&conn, older_than_ms)?;
        if removed > 0 {
            super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
        Ok(removed)
    }

    /// Returns the highest persisted lease fence across all Slack connections (`0` when empty).
    pub fn max_observed_fence(&self) -> Result<u64, OutboxError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let max_fence: i64 = conn.query_row(
            "SELECT COALESCE(MAX(highest_lease_seq), 0) FROM slack_outbox_fences",
            [],
            |row| row.get(0),
        )?;
        Ok(i64_to_u64(max_fence))
    }

    /// Persists a higher lease fence for `connection_id`, rejecting any regression.
    pub fn advance_lease_fence(
        &self,
        connection_id: &str,
        lease_seq: u64,
    ) -> Result<(), OutboxError> {
        if lease_seq == 0 {
            return Err(OutboxError::StaleLeaseFence {
                provided: 0,
                highest: 0,
            });
        }
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, lease_seq)?;
        tx.commit()?;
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

        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, &req.connection_id, req.lease_seq)?;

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
                status_to_str(SlackOutboxStatus::Pending),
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
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, current_lease_seq)?;

        let now_i64 = u64_to_i64(now_ms);
        let mut ids = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT outbox_id FROM slack_outbox
                 WHERE connection_id = ?1
                   AND status = 'pending'
                   AND next_attempt_at_ms <= ?2
                 ORDER BY next_attempt_at_ms ASC, created_at_ms ASC, rowid ASC
                 LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![connection_id, now_i64, limit as i64])?;
            while let Some(row) = rows.next()? {
                ids.push(row.get::<_, String>(0)?);
            }
        }

        let mut claimed = Vec::with_capacity(ids.len());
        for id in ids {
            tx.execute(
                "UPDATE slack_outbox
                 SET status = 'in_flight',
                     lease_seq = ?2,
                     attempts = attempts + 1,
                     updated_at_ms = ?3
                 WHERE outbox_id = ?1",
                params![id, u64_to_i64(current_lease_seq), now_i64],
            )?;
            if let Some(entry) = fetch_by_id(&tx, &id)? {
                claimed.push(entry);
            }
        }
        tx.commit()?;
        if !claimed.is_empty() {
            self.maybe_maintain_locked(&conn, Some(now_ms));
        }
        Ok(claimed)
    }

    /// Marks an entry `delivered` with its Slack message timestamp, checking `lease_seq` fencing.
    pub fn mark_delivered(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        slack_message_ts: &str,
        now_ms: u64,
    ) -> Result<SlackOutboxEntry, OutboxError> {
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        check_row_fence(&tx, &existing, lease_seq)?;

        tx.execute(
            "UPDATE slack_outbox
             SET status = 'delivered',
                 lease_seq = ?2,
                 slack_message_ts = ?3,
                 last_error = NULL,
                 updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                slack_message_ts,
                u64_to_i64(now_ms),
            ],
        )?;
        let updated =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(updated)
    }

    /// Records a retryable delivery failure (e.g. network hiccup or HTTP 429).
    ///
    /// Redacts `raw_error` before persistence. Transitions to `dead_letter` once
    /// `attempts >= max_attempts`; otherwise schedules the next attempt using `retry_after_ms`
    /// when supplied (strictly honoring Slack's `Retry-After`) or capped exponential backoff.
    pub fn mark_retryable_failure(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        retry_after_ms: Option<u64>,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<SlackOutboxEntry, OutboxError> {
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        check_row_fence(&tx, &existing, lease_seq)?;

        let redacted = redact_slack_error(raw_error, extra_secrets);
        let (next_status, next_attempt_at_ms) = if existing.attempts >= existing.max_attempts {
            (SlackOutboxStatus::DeadLetter, now_ms)
        } else {
            let exp_shift = existing.attempts.saturating_sub(1).min(30);
            let exp_backoff = self
                .config
                .base_backoff_ms
                .saturating_mul(1u64 << exp_shift)
                .min(self.config.max_backoff_ms);
            let delay_ms = retry_after_ms.unwrap_or(exp_backoff);
            (SlackOutboxStatus::Pending, now_ms.saturating_add(delay_ms))
        };

        tx.execute(
            "UPDATE slack_outbox
             SET status = ?2,
                 lease_seq = ?3,
                 next_attempt_at_ms = ?4,
                 last_error = ?5,
                 updated_at_ms = ?6
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                status_to_str(next_status),
                u64_to_i64(lease_seq),
                u64_to_i64(next_attempt_at_ms),
                redacted,
                u64_to_i64(now_ms),
            ],
        )?;
        let updated =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        tx.commit()?;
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
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        check_row_fence(&tx, &existing, lease_seq)?;

        let redacted = redact_slack_error(raw_error, extra_secrets);
        tx.execute(
            "UPDATE slack_outbox
             SET status = 'failed',
                 lease_seq = ?2,
                 last_error = ?3,
                 updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                redacted,
                u64_to_i64(now_ms),
            ],
        )?;
        let updated =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        tx.commit()?;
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
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        check_row_fence(&tx, &existing, lease_seq)?;

        let redacted = redact_slack_error(raw_error, extra_secrets);
        tx.execute(
            "UPDATE slack_outbox
             SET status = 'ambiguous',
                 lease_seq = ?2,
                 last_error = ?3,
                 updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                redacted,
                u64_to_i64(now_ms),
            ],
        )?;
        let updated =
            fetch_by_id(&tx, outbox_id)?.ok_or_else(|| OutboxError::NotFound(outbox_id.into()))?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(updated)
    }

    /// Settles `in_flight` rows left behind by an older lease (`lease_seq < current_lease_seq`):
    /// that holder may have posted them before it stopped, so they become `ambiguous` and are
    /// never sent again. Returns how many rows changed.
    pub fn mark_stale_in_flight_ambiguous(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
    ) -> Result<usize, OutboxError> {
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, current_lease_seq)?;
        let changed = tx.execute(
            "UPDATE slack_outbox
             SET status = 'ambiguous',
                 lease_seq = ?2,
                 last_error = 'delivery outcome unknown: the previous holder stopped mid-send',
                 updated_at_ms = ?3
             WHERE connection_id = ?1
               AND status = 'in_flight'
               AND lease_seq < ?2",
            params![
                connection_id,
                u64_to_i64(current_lease_seq),
                u64_to_i64(now_ms)
            ],
        )?;
        tx.commit()?;
        if changed > 0 {
            self.maybe_maintain_locked(&conn, Some(now_ms));
        }
        Ok(changed)
    }

    pub fn get(&self, outbox_id: &str) -> Result<Option<SlackOutboxEntry>, OutboxError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        fetch_by_id(&conn, outbox_id)
    }

    pub fn list_by_connection(
        &self,
        connection_id: &str,
    ) -> Result<Vec<SlackOutboxEntry>, OutboxError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare(
            "SELECT outbox_id, connection_id, idempotency_key, lease_seq,
                    reply_address_json, text, status, attempts, max_attempts,
                    next_attempt_at_ms, created_at_ms, updated_at_ms,
                    last_error, slack_message_ts
             FROM slack_outbox
             WHERE connection_id = ?1
             ORDER BY created_at_ms ASC, rowid ASC",
        )?;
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
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT status FROM slack_outbox
             WHERE connection_id = ?1 AND created_at_ms >= ?2
               AND ((idempotency_key >= ?3 AND idempotency_key < ?4)
                 OR (idempotency_key >= ?5 AND idempotency_key < ?6))",
        )?;
        let mut rows = stmt.query(params![
            connection_id,
            u64_to_i64(since_ms),
            format!("notify:{thread_id}:"),
            format!("notify:{thread_id};"),
            format!("reply:{thread_id}:"),
            format!("reply:{thread_id};"),
        ])?;
        let mut state = ReplyState::None;
        while let Some(row) = rows.next()? {
            match row.get::<_, String>(0)?.as_str() {
                "pending" | "in_flight" => return Ok(ReplyState::Pending),
                "delivered" if state == ReplyState::None => state = ReplyState::Delivered,
                "delivered" => {}
                _ => state = ReplyState::Unconfirmed,
            }
        }
        Ok(state)
    }

    /// Returns true if any `pending` or `in_flight` row exists in the Slack outbox.
    pub fn has_active_outbox(&self) -> bool {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.query_row(
            "SELECT 1 FROM slack_outbox WHERE status IN ('pending', 'in_flight') LIMIT 1",
            [],
            |_| Ok(()),
        )
        .is_ok()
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

fn prune_terminal_locked(conn: &Connection, older_than_ms: u64) -> Result<usize, rusqlite::Error> {
    conn.execute(
        "DELETE FROM slack_outbox
         WHERE status IN ('delivered', 'failed', 'dead_letter', 'ambiguous')
           AND updated_at_ms <= ?1",
        params![u64_to_i64(older_than_ms)],
    )
}

fn check_and_advance_fence(
    conn: &Connection,
    connection_id: &str,
    lease_seq: u64,
) -> Result<(), OutboxError> {
    let highest = conn
        .query_row(
            "SELECT highest_lease_seq FROM slack_outbox_fences WHERE connection_id = ?1",
            params![connection_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .map(|v| v.max(0) as u64)
        .unwrap_or(0);

    if lease_seq == 0 || lease_seq < highest {
        return Err(OutboxError::StaleLeaseFence {
            provided: lease_seq,
            highest,
        });
    }
    if lease_seq > highest {
        conn.execute(
            "INSERT OR REPLACE INTO slack_outbox_fences (connection_id, highest_lease_seq)
             VALUES (?1, ?2)",
            params![connection_id, u64_to_i64(lease_seq)],
        )?;
    }
    Ok(())
}

fn check_row_fence(
    conn: &Connection,
    existing: &SlackOutboxEntry,
    lease_seq: u64,
) -> Result<(), OutboxError> {
    check_and_advance_fence(conn, &existing.connection_id, lease_seq)?;
    if lease_seq < existing.lease_seq {
        return Err(OutboxError::StaleLeaseFence {
            provided: lease_seq,
            highest: existing.lease_seq,
        });
    }
    Ok(())
}

fn fetch_by_id(
    conn: &Connection,
    outbox_id: &str,
) -> Result<Option<SlackOutboxEntry>, OutboxError> {
    let mut stmt = conn.prepare_cached(
        "SELECT outbox_id, connection_id, idempotency_key, lease_seq,
                reply_address_json, text, status, attempts, max_attempts,
                next_attempt_at_ms, created_at_ms, updated_at_ms,
                last_error, slack_message_ts
         FROM slack_outbox
         WHERE outbox_id = ?1",
    )?;
    let mut rows = stmt.query(params![outbox_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_entry(row)?)),
        None => Ok(None),
    }
}

fn fetch_by_idempotency(
    conn: &Connection,
    connection_id: &str,
    idempotency_key: &str,
) -> Result<Option<SlackOutboxEntry>, OutboxError> {
    let mut stmt = conn.prepare_cached(
        "SELECT outbox_id, connection_id, idempotency_key, lease_seq,
                reply_address_json, text, status, attempts, max_attempts,
                next_attempt_at_ms, created_at_ms, updated_at_ms,
                last_error, slack_message_ts
         FROM slack_outbox
         WHERE connection_id = ?1 AND idempotency_key = ?2",
    )?;
    let mut rows = stmt.query(params![connection_id, idempotency_key])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_entry(row)?)),
        None => Ok(None),
    }
}

fn row_to_entry(row: &Row<'_>) -> Result<SlackOutboxEntry, OutboxError> {
    let reply_json: String = row.get(4)?;
    let reply_address: ReplyAddress = serde_json::from_str(&reply_json)?;
    let status_str: String = row.get(6)?;
    let status = str_to_status(&status_str)?;
    Ok(SlackOutboxEntry {
        outbox_id: row.get(0)?,
        connection_id: row.get(1)?,
        idempotency_key: row.get(2)?,
        lease_seq: i64_to_u64(row.get(3)?),
        reply_address,
        text: row.get(5)?,
        status,
        attempts: row.get(7)?,
        max_attempts: row.get(8)?,
        next_attempt_at_ms: i64_to_u64(row.get(9)?),
        created_at_ms: i64_to_u64(row.get(10)?),
        updated_at_ms: i64_to_u64(row.get(11)?),
        last_error: row.get(12)?,
        slack_message_ts: row.get(13)?,
    })
}

fn status_to_str(status: SlackOutboxStatus) -> &'static str {
    match status {
        SlackOutboxStatus::Pending => "pending",
        SlackOutboxStatus::InFlight => "in_flight",
        SlackOutboxStatus::Delivered => "delivered",
        SlackOutboxStatus::Failed => "failed",
        SlackOutboxStatus::DeadLetter => "dead_letter",
        SlackOutboxStatus::Ambiguous => "ambiguous",
    }
}

fn str_to_status(s: &str) -> Result<SlackOutboxStatus, OutboxError> {
    match s {
        "pending" => Ok(SlackOutboxStatus::Pending),
        "in_flight" => Ok(SlackOutboxStatus::InFlight),
        "delivered" => Ok(SlackOutboxStatus::Delivered),
        "failed" => Ok(SlackOutboxStatus::Failed),
        "dead_letter" => Ok(SlackOutboxStatus::DeadLetter),
        "ambiguous" => Ok(SlackOutboxStatus::Ambiguous),
        other => Err(OutboxError::InvalidInput(format!(
            "unknown outbox status {other}"
        ))),
    }
}

fn u64_to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn i64_to_u64(value: i64) -> u64 {
    value.max(0) as u64
}
