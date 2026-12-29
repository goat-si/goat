//! Fenced durable Discord outbox ledger (`discord_outbox` + `discord_outbox_fences`).
//!
//! Guarantees idempotency on `(connection_id, idempotency_key)`, strict monotonic `lease_seq`
//! fencing, redacted `last_error` persistence, and NEVER auto-retries `ambiguous` rows.

use std::sync::atomic::AtomicU64;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::config_store::{DiscordStateStore, DiscordStoreError, i64_to_u64, u64_to_i64};
use super::redact_discord_error;
use crate::live_progress::ReplyState;
use crate::outbox_fence::{
    DISCORD_OUTBOX, OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT, OUTBOX_TERMINAL_RETENTION_MS,
    OutboxFenceError, OutboxRowMeta, OutboxStatus, OutboxStoreSpec, OutboxTables, RetryRequest,
    advance_fence_tx, check_and_advance_fence, claim_due_entries, fold_reply_state,
    has_active_outbox, impl_outbox_status_conversions, mark_delivered_tx, mark_retryable_tx,
    mark_terminal_tx, max_observed_fence, maybe_prune_terminal_on_outbox_write,
    prune_terminal_batch, settle_stale_in_flight_tx,
};

static DISCORD_OUTBOX_WRITES_SINCE_PRUNE: AtomicU64 = AtomicU64::new(0);

/// Default max outbox retry attempts before moving to `dead_letter`.
pub const DISCORD_OUTBOX_DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Default outbox exponential backoff base (1 second).
pub const DISCORD_OUTBOX_BASE_BACKOFF_MS: u64 = 1_000;
/// Default outbox exponential backoff cap (60 seconds).
pub const DISCORD_OUTBOX_MAX_BACKOFF_MS: u64 = 60_000;
/// Retention window for terminal outbox rows: 7 days.
pub const DISCORD_OUTBOX_TERMINAL_RETENTION_MS: u64 = OUTBOX_TERMINAL_RETENTION_MS;

const DISCORD_OUTBOX_COLS: &str = "outbox_id, connection_id, idempotency_key, lease_seq, \
    channel_id, discord_thread_id, reply_to_message_id, target_external_user_id, text, status, \
    attempts, max_attempts, next_attempt_at_ms, created_at_ms, updated_at_ms, last_error, \
    discord_message_id";

/// Lifecycle state of a row in `discord_outbox`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscordOutboxStatus {
    Pending,
    InFlight,
    Delivered,
    Ambiguous,
    DeadLetter,
    Failed,
}

impl_outbox_status_conversions!(DiscordOutboxStatus);

impl DiscordOutboxStatus {
    pub fn as_str(self) -> &'static str {
        OutboxStatus::from(self).as_str()
    }
}

struct DiscordOutboxSpec;

impl OutboxStoreSpec for DiscordOutboxSpec {
    type Entry = DiscordOutboxEntry;
    type Error = DiscordStoreError;

    const TABLES: OutboxTables = DISCORD_OUTBOX;

    fn fetch_by_id(conn: &Connection, outbox_id: &str) -> Result<Option<Self::Entry>, Self::Error> {
        fetch_outbox_by_id(conn, outbox_id)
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
        DiscordStoreError::OutboxNotFound(outbox_id)
    }

    fn map_fence_err(err: OutboxFenceError) -> Self::Error {
        match err {
            OutboxFenceError::StaleLeaseFence { provided, highest } => {
                DiscordStoreError::StaleLeaseFence { provided, highest }
            }
            OutboxFenceError::Terminal { outbox_id, status } => DiscordStoreError::OutboxTerminal {
                outbox_id,
                status: status.to_owned(),
            },
            OutboxFenceError::InvalidStatus(msg) => DiscordStoreError::InvalidInput(msg),
            OutboxFenceError::Sqlite(err) => DiscordStoreError::Sqlite(err),
        }
    }
}

/// Durable outbound reply row in `discord_outbox`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordOutboxEntry {
    pub outbox_id: String,
    pub connection_id: String,
    pub idempotency_key: String,
    pub lease_seq: u64,
    pub channel_id: String,
    pub discord_thread_id: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub target_external_user_id: Option<String>,
    pub text: String,
    pub status: DiscordOutboxStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    pub next_attempt_at_ms: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub last_error: Option<String>,
    pub discord_message_id: Option<String>,
}

/// Request to idempotently enqueue an outbound Discord reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordOutboxEnqueueRequest {
    pub connection_id: String,
    pub idempotency_key: String,
    pub lease_seq: u64,
    pub channel_id: String,
    pub discord_thread_id: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub target_external_user_id: Option<String>,
    pub text: String,
    pub max_attempts: Option<u32>,
}

/// Result of an idempotent outbox enqueue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordOutboxEnqueueOutcome {
    pub entry: DiscordOutboxEntry,
    pub created: bool,
}

impl DiscordStateStore {
    fn after_outbox_write(&self, conn: &Connection, now_ms: u64) {
        maybe_prune_terminal_on_outbox_write(
            conn,
            DISCORD_OUTBOX,
            &DISCORD_OUTBOX_WRITES_SINCE_PRUNE,
            now_ms,
        );
        self.maybe_maintain_locked(conn);
    }

    pub fn max_observed_fence(&self) -> Result<u64, DiscordStoreError> {
        Ok(max_observed_fence(&self.lock(), DISCORD_OUTBOX)?)
    }

    pub fn advance_lease_fence(
        &self,
        connection_id: &str,
        lease_seq: u64,
    ) -> Result<(), DiscordStoreError> {
        advance_fence_tx::<DiscordOutboxSpec>(&mut self.lock(), connection_id, lease_seq)
    }

    /// Deletes up to one bounded batch of finished outbox rows whose `updated_at_ms <= older_than_ms`,
    /// preserving active (`pending`, `in_flight`) rows and the 7-day idempotency window.
    pub fn prune_terminal_outbox(&self, older_than_ms: u64) -> Result<usize, DiscordStoreError> {
        let conn = self.lock();
        let removed = prune_terminal_batch(
            &conn,
            DISCORD_OUTBOX,
            older_than_ms,
            OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT,
        )?;
        if removed > 0 {
            self.maybe_maintain_locked(&conn);
        }
        Ok(removed)
    }

    pub fn enqueue_outbox(
        &self,
        req: DiscordOutboxEnqueueRequest,
        now_ms: u64,
    ) -> Result<DiscordOutboxEnqueueOutcome, DiscordStoreError> {
        if req.connection_id.trim().is_empty()
            || req.idempotency_key.trim().is_empty()
            || req.channel_id.trim().is_empty()
        {
            return Err(DiscordStoreError::InvalidInput(
                "connection_id, idempotency_key, and channel_id must be non-empty".into(),
            ));
        }

        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, DISCORD_OUTBOX, &req.connection_id, req.lease_seq)
            .map_err(DiscordOutboxSpec::map_fence_err)?;
        if let Some(existing) =
            fetch_outbox_by_idempotency(&tx, &req.connection_id, &req.idempotency_key)?
        {
            tx.commit()?;
            return Ok(DiscordOutboxEnqueueOutcome {
                entry: existing,
                created: false,
            });
        }

        let outbox_id = format!("discord-outbox-{}", uuid::Uuid::new_v4());
        let max_attempts = req
            .max_attempts
            .unwrap_or(DISCORD_OUTBOX_DEFAULT_MAX_ATTEMPTS)
            .max(1);
        let now_i64 = u64_to_i64(now_ms);
        tx.execute(
            "INSERT INTO discord_outbox (
                outbox_id, connection_id, idempotency_key, lease_seq,
                channel_id, discord_thread_id, reply_to_message_id, target_external_user_id,
                text, status, attempts, max_attempts, next_attempt_at_ms,
                created_at_ms, updated_at_ms, last_error, discord_message_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', 0, ?10, ?11, ?12, ?13, NULL, NULL)",
            params![
                outbox_id,
                req.connection_id,
                req.idempotency_key,
                u64_to_i64(req.lease_seq),
                req.channel_id,
                req.discord_thread_id,
                req.reply_to_message_id,
                req.target_external_user_id,
                req.text,
                max_attempts,
                now_i64,
                now_i64,
                now_i64,
            ],
        )?;
        let entry = fetch_outbox_by_id(&tx, &outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.clone()))?;
        tx.commit()?;
        self.after_outbox_write(&conn, now_ms);
        Ok(DiscordOutboxEnqueueOutcome {
            entry,
            created: true,
        })
    }

    /// Claims up to `limit` due `pending` rows under `lease_seq`. NEVER claims `ambiguous` rows.
    pub fn claim_due_outbox(
        &self,
        connection_id: &str,
        lease_seq: u64,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<DiscordOutboxEntry>, DiscordStoreError> {
        let mut conn = self.lock();
        let claimed = claim_due_entries::<DiscordOutboxSpec>(
            &mut conn,
            connection_id,
            lease_seq,
            now_ms,
            limit,
        )?;
        if !claimed.is_empty() {
            self.after_outbox_write(&conn, now_ms);
        }
        Ok(claimed)
    }

    /// The row [Self::claim_due_outbox] would claim next, left as it is.
    pub(crate) fn next_due_outbox(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
        let conn = self.lock();
        let id: Option<String> = conn
            .query_row(
                "SELECT outbox_id FROM discord_outbox
                 WHERE connection_id = ?1 AND status = 'pending' AND next_attempt_at_ms <= ?2
                 ORDER BY next_attempt_at_ms ASC, created_at_ms ASC, outbox_id ASC LIMIT 1",
                params![connection_id, u64_to_i64(now_ms)],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| fetch_outbox_by_id(&conn, &id))
            .transpose()
            .map(Option::flatten)
    }

    /// Claims one row that is still pending.
    pub(crate) fn claim_outbox(
        &self,
        due: &DiscordOutboxEntry,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, DISCORD_OUTBOX, &due.connection_id, lease_seq)
            .map_err(DiscordOutboxSpec::map_fence_err)?;
        let claimed = tx.execute(
            "UPDATE discord_outbox
             SET status = 'in_flight', lease_seq = ?2, attempts = attempts + 1, updated_at_ms = ?3
             WHERE outbox_id = ?1 AND status = 'pending'",
            params![due.outbox_id, u64_to_i64(lease_seq), u64_to_i64(now_ms)],
        )?;
        let entry = fetch_outbox_by_id(&tx, &due.outbox_id)?;
        tx.commit()?;
        if claimed == 1 {
            self.after_outbox_write(&conn, now_ms);
        }
        Ok(entry.filter(|_| claimed == 1))
    }

    /// Where the answers of `thread_id` queued since `since_ms` are. Their keys are `reply:<thread>:<seq>#<part>`
    /// (unified_outbox.rs).
    pub(crate) fn reply_state(
        &self,
        connection_id: &str,
        thread_id: &str,
        since_ms: u64,
    ) -> Result<ReplyState, DiscordStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT status FROM discord_outbox
             WHERE connection_id = ?1 AND idempotency_key >= ?2 AND idempotency_key < ?3
                AND created_at_ms >= ?4",
        )?;
        let rows = stmt.query(params![
            connection_id,
            format!("reply:{thread_id}:"),
            format!("reply:{thread_id};"),
            u64_to_i64(since_ms),
        ])?;
        fold_reply_state(rows).map_err(DiscordOutboxSpec::map_fence_err)
    }

    pub fn mark_outbox_delivered(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        discord_message_id: &str,
        now_ms: u64,
    ) -> Result<DiscordOutboxEntry, DiscordStoreError> {
        let mut conn = self.lock();
        let updated = mark_delivered_tx::<DiscordOutboxSpec, _>(
            &mut conn,
            outbox_id,
            lease_seq,
            discord_message_id,
            now_ms,
        )?;
        self.after_outbox_write(&conn, now_ms);
        Ok(updated)
    }

    pub fn mark_outbox_retryable(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        retry_after_ms: Option<u64>,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<DiscordOutboxEntry, DiscordStoreError> {
        let redacted = redact_discord_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_retryable_tx::<DiscordOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            RetryRequest {
                base_backoff_ms: DISCORD_OUTBOX_BASE_BACKOFF_MS,
                max_backoff_ms: DISCORD_OUTBOX_MAX_BACKOFF_MS,
                retry_after_ms,
                redacted_error: &redacted,
            },
            now_ms,
        )?;
        self.after_outbox_write(&conn, now_ms);
        Ok(updated)
    }

    pub fn mark_outbox_permanent_failed(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<DiscordOutboxEntry, DiscordStoreError> {
        let redacted = redact_discord_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_terminal_tx::<DiscordOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            OutboxStatus::DeadLetter,
            &redacted,
            now_ms,
        )?;
        self.after_outbox_write(&conn, now_ms);
        Ok(updated)
    }

    /// Marks an entry `ambiguous` so it is NEVER auto-retried.
    pub fn mark_outbox_ambiguous(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<DiscordOutboxEntry, DiscordStoreError> {
        let redacted = redact_discord_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_terminal_tx::<DiscordOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            OutboxStatus::Ambiguous,
            &redacted,
            now_ms,
        )?;
        self.after_outbox_write(&conn, now_ms);
        Ok(updated)
    }

    /// Settles `in_flight` rows from older leases into `ambiguous` (never auto-retried).
    pub fn mark_stale_in_flight_ambiguous(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
    ) -> Result<usize, DiscordStoreError> {
        let mut conn = self.lock();
        let changed = settle_stale_in_flight_tx::<DiscordOutboxSpec>(
            &mut conn,
            connection_id,
            current_lease_seq,
            now_ms,
        )?;
        if changed > 0 {
            self.after_outbox_write(&conn, now_ms);
        }
        Ok(changed)
    }

    pub fn get_outbox(
        &self,
        outbox_id: &str,
    ) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
        fetch_outbox_by_id(&self.lock(), outbox_id)
    }

    pub fn list_outbox(
        &self,
        connection_id: &str,
    ) -> Result<Vec<DiscordOutboxEntry>, DiscordStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {DISCORD_OUTBOX_COLS} FROM discord_outbox
             WHERE connection_id = ?1 ORDER BY created_at_ms ASC, outbox_id ASC"
        ))?;
        let mut rows = stmt.query(params![connection_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_outbox(row)?);
        }
        Ok(out)
    }

    /// Returns true if any `pending` or `in_flight` row exists for `connection_id` (or globally when `None`).
    pub fn has_active_outbox(&self, connection_id: Option<&str>) -> bool {
        has_active_outbox(&self.lock(), DISCORD_OUTBOX, connection_id)
    }
}

fn fetch_outbox_by_id(
    conn: &Connection,
    outbox_id: &str,
) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
    conn.query_row(
        &format!("SELECT {DISCORD_OUTBOX_COLS} FROM discord_outbox WHERE outbox_id = ?1"),
        params![outbox_id],
        |row| Ok(row_to_outbox(row)),
    )
    .optional()?
    .transpose()
}

fn fetch_outbox_by_idempotency(
    conn: &Connection,
    connection_id: &str,
    idempotency_key: &str,
) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
    conn.query_row(
        &format!(
            "SELECT {DISCORD_OUTBOX_COLS} FROM discord_outbox
             WHERE connection_id = ?1 AND idempotency_key = ?2"
        ),
        params![connection_id, idempotency_key],
        |row| Ok(row_to_outbox(row)),
    )
    .optional()?
    .transpose()
}

fn row_to_outbox(row: &Row<'_>) -> Result<DiscordOutboxEntry, DiscordStoreError> {
    let status_raw: String = row.get(9)?;
    Ok(DiscordOutboxEntry {
        outbox_id: row.get(0)?,
        connection_id: row.get(1)?,
        idempotency_key: row.get(2)?,
        lease_seq: i64_to_u64(row.get(3)?),
        channel_id: row.get(4)?,
        discord_thread_id: row.get(5)?,
        reply_to_message_id: row.get(6)?,
        target_external_user_id: row.get(7)?,
        text: row.get(8)?,
        status: OutboxStatus::parse(&status_raw)
            .map(DiscordOutboxStatus::from)
            .map_err(DiscordStoreError::InvalidInput)?,
        attempts: row.get(10)?,
        max_attempts: row.get(11)?,
        next_attempt_at_ms: i64_to_u64(row.get(12)?),
        created_at_ms: i64_to_u64(row.get(13)?),
        updated_at_ms: i64_to_u64(row.get(14)?),
        last_error: row.get(15)?,
        discord_message_id: row.get(16)?,
    })
}
