//! Fenced durable Discord outbox ledger (`discord_outbox` + `discord_outbox_fences`).
//!
//! Guarantees idempotency on `(connection_id, idempotency_key)`, strict monotonic `lease_seq`
//! fencing, redacted `last_error` persistence, and NEVER auto-retries `ambiguous` rows.

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::config_store::{DiscordStateStore, DiscordStoreError, i64_to_u64, u64_to_i64};
use super::redact_discord_error;
use crate::live_progress::ReplyState;

/// Default max outbox retry attempts before moving to `dead_letter`.
pub const DISCORD_OUTBOX_DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Default outbox exponential backoff base (1 second).
pub const DISCORD_OUTBOX_BASE_BACKOFF_MS: u64 = 1_000;
/// Default outbox exponential backoff cap (60 seconds).
pub const DISCORD_OUTBOX_MAX_BACKOFF_MS: u64 = 60_000;
/// Retention window for terminal outbox rows: 7 days.
pub const DISCORD_OUTBOX_TERMINAL_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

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

impl DiscordOutboxStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Delivered => "delivered",
            Self::Ambiguous => "ambiguous",
            Self::DeadLetter => "dead_letter",
            Self::Failed => "failed",
        }
    }

    fn parse(raw: &str) -> Result<Self, DiscordStoreError> {
        match raw {
            "pending" => Ok(Self::Pending),
            "in_flight" => Ok(Self::InFlight),
            "delivered" => Ok(Self::Delivered),
            "ambiguous" => Ok(Self::Ambiguous),
            "dead_letter" => Ok(Self::DeadLetter),
            "failed" => Ok(Self::Failed),
            other => Err(DiscordStoreError::InvalidInput(format!(
                "unknown outbox status {other}"
            ))),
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
    pub fn max_observed_fence(&self) -> Result<u64, DiscordStoreError> {
        let conn = self.lock();
        let max_fence: i64 = conn.query_row(
            "SELECT COALESCE(MAX(highest_lease_seq), 0) FROM discord_outbox_fences",
            [],
            |row| row.get(0),
        )?;
        Ok(i64_to_u64(max_fence))
    }

    pub fn advance_lease_fence(
        &self,
        connection_id: &str,
        lease_seq: u64,
    ) -> Result<(), DiscordStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, lease_seq)?;
        tx.commit()?;
        Ok(())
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
        check_and_advance_fence(&tx, &req.connection_id, req.lease_seq)?;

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
        self.maybe_maintain_locked(&conn);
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
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, lease_seq)?;

        let now_i64 = u64_to_i64(now_ms);
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT outbox_id FROM discord_outbox
                 WHERE connection_id = ?1
                   AND status = 'pending'
                   AND next_attempt_at_ms <= ?2
                 ORDER BY next_attempt_at_ms ASC, created_at_ms ASC, outbox_id ASC
                 LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![connection_id, now_i64, limit as i64])?;
            let mut list = Vec::new();
            while let Some(row) = rows.next()? {
                list.push(row.get(0)?);
            }
            list
        };

        let mut claimed = Vec::with_capacity(ids.len());
        for id in ids {
            tx.execute(
                "UPDATE discord_outbox
                 SET status = 'in_flight',
                     lease_seq = ?2,
                     attempts = attempts + 1,
                     updated_at_ms = ?3
                 WHERE outbox_id = ?1 AND status = 'pending'",
                params![id, u64_to_i64(lease_seq), now_i64],
            )?;
            if let Some(entry) = fetch_outbox_by_id(&tx, &id)? {
                claimed.push(entry);
            }
        }
        tx.commit()?;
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
                 ORDER BY next_attempt_at_ms ASC, created_at_ms ASC, outbox_id ASC
                 LIMIT 1",
                params![connection_id, u64_to_i64(now_ms)],
                |row| row.get(0),
            )
            .optional()?;
        match id {
            Some(id) => fetch_outbox_by_id(&conn, &id),
            None => Ok(None),
        }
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
        check_and_advance_fence(&tx, &due.connection_id, lease_seq)?;
        let claimed = tx.execute(
            "UPDATE discord_outbox
             SET status = 'in_flight', lease_seq = ?2, attempts = attempts + 1, updated_at_ms = ?3
             WHERE outbox_id = ?1 AND status = 'pending'",
            params![due.outbox_id, u64_to_i64(lease_seq), u64_to_i64(now_ms)],
        )?;
        let entry = fetch_outbox_by_id(&tx, &due.outbox_id)?;
        tx.commit()?;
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
        let mut rows = stmt.query(params![
            connection_id,
            format!("reply:{thread_id}:"),
            format!("reply:{thread_id};"),
            u64_to_i64(since_ms),
        ])?;
        let mut state = ReplyState::None;
        while let Some(row) = rows.next()? {
            let status: String = row.get(0)?;
            match DiscordOutboxStatus::parse(&status)? {
                DiscordOutboxStatus::Pending | DiscordOutboxStatus::InFlight => {
                    return Ok(ReplyState::Pending);
                }
                DiscordOutboxStatus::Delivered if state == ReplyState::None => {
                    state = ReplyState::Delivered;
                }
                DiscordOutboxStatus::Delivered => {}
                _ => state = ReplyState::Unconfirmed,
            }
        }
        Ok(state)
    }

    pub fn mark_outbox_delivered(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        discord_message_id: &str,
        now_ms: u64,
    ) -> Result<DiscordOutboxEntry, DiscordStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        ensure_mutable_outbox(&existing)?;

        tx.execute(
            "UPDATE discord_outbox
             SET status = 'delivered',
                 lease_seq = ?2,
                 discord_message_id = ?3,
                 last_error = NULL,
                 updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                discord_message_id,
                u64_to_i64(now_ms)
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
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
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        ensure_mutable_outbox(&existing)?;

        let redacted = redact_discord_error(raw_error, extra_secrets);
        let (next_status, next_attempt) = if existing.attempts >= existing.max_attempts {
            (DiscordOutboxStatus::DeadLetter, now_ms)
        } else {
            let shift = existing.attempts.saturating_sub(1).min(30);
            let exp_backoff = DISCORD_OUTBOX_BASE_BACKOFF_MS
                .saturating_mul(1u64 << shift)
                .min(DISCORD_OUTBOX_MAX_BACKOFF_MS);
            let delay = retry_after_ms.unwrap_or(exp_backoff);
            (DiscordOutboxStatus::Pending, now_ms.saturating_add(delay))
        };

        tx.execute(
            "UPDATE discord_outbox
             SET status = ?2,
                 lease_seq = ?3,
                 next_attempt_at_ms = ?4,
                 last_error = ?5,
                 updated_at_ms = ?6
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                next_status.as_str(),
                u64_to_i64(lease_seq),
                u64_to_i64(next_attempt),
                redacted,
                u64_to_i64(now_ms),
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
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
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        ensure_mutable_outbox(&existing)?;

        let redacted = redact_discord_error(raw_error, extra_secrets);
        tx.execute(
            "UPDATE discord_outbox
             SET status = 'dead_letter',
                 lease_seq = ?2,
                 last_error = ?3,
                 updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                redacted,
                u64_to_i64(now_ms)
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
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
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        ensure_mutable_outbox(&existing)?;

        let redacted = redact_discord_error(raw_error, extra_secrets);
        tx.execute(
            "UPDATE discord_outbox
             SET status = 'ambiguous',
                 lease_seq = ?2,
                 last_error = ?3,
                 updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                redacted,
                u64_to_i64(now_ms)
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| DiscordStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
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
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, current_lease_seq)?;
        let changed = tx.execute(
            "UPDATE discord_outbox
             SET status = 'ambiguous',
                 lease_seq = ?2,
                 last_error = 'delivery outcome unknown: previous holder stopped mid-send',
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
        Ok(changed)
    }

    pub fn get_outbox(
        &self,
        outbox_id: &str,
    ) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
        let conn = self.lock();
        fetch_outbox_by_id(&conn, outbox_id)
    }

    pub fn list_outbox(
        &self,
        connection_id: &str,
    ) -> Result<Vec<DiscordOutboxEntry>, DiscordStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT outbox_id, connection_id, idempotency_key, lease_seq,
                    channel_id, discord_thread_id, reply_to_message_id, target_external_user_id,
                    text, status, attempts, max_attempts, next_attempt_at_ms,
                    created_at_ms, updated_at_ms, last_error, discord_message_id
             FROM discord_outbox
             WHERE connection_id = ?1
             ORDER BY created_at_ms ASC, outbox_id ASC",
        )?;
        let mut rows = stmt.query(params![connection_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_outbox(row)?);
        }
        Ok(out)
    }

    /// Returns true if any `pending` or `in_flight` row exists for `connection_id` (or globally when `None`).
    pub fn has_active_outbox(&self, connection_id: Option<&str>) -> bool {
        let conn = self.lock();
        match connection_id {
            Some(cid) => conn
                .query_row(
                    "SELECT 1 FROM discord_outbox WHERE connection_id = ?1 AND status IN ('pending', 'in_flight') LIMIT 1",
                    params![cid],
                    |_| Ok(()),
                )
                .is_ok(),
            None => conn
                .query_row(
                    "SELECT 1 FROM discord_outbox WHERE status IN ('pending', 'in_flight') LIMIT 1",
                    [],
                    |_| Ok(()),
                )
                .is_ok(),
        }
    }
}

fn ensure_mutable_outbox(entry: &DiscordOutboxEntry) -> Result<(), DiscordStoreError> {
    if matches!(
        entry.status,
        DiscordOutboxStatus::Delivered
            | DiscordOutboxStatus::Ambiguous
            | DiscordOutboxStatus::DeadLetter
            | DiscordOutboxStatus::Failed
    ) {
        return Err(DiscordStoreError::OutboxTerminal {
            outbox_id: entry.outbox_id.clone(),
            status: entry.status.as_str().to_owned(),
        });
    }
    Ok(())
}

fn check_and_advance_fence(
    conn: &Connection,
    connection_id: &str,
    lease_seq: u64,
) -> Result<(), DiscordStoreError> {
    let highest = conn
        .query_row(
            "SELECT highest_lease_seq FROM discord_outbox_fences WHERE connection_id = ?1",
            params![connection_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .map(i64_to_u64)
        .unwrap_or(0);
    if lease_seq == 0 || lease_seq < highest {
        return Err(DiscordStoreError::StaleLeaseFence {
            provided: lease_seq,
            highest,
        });
    }
    if lease_seq > highest {
        conn.execute(
            "INSERT OR REPLACE INTO discord_outbox_fences (connection_id, highest_lease_seq)
             VALUES (?1, ?2)",
            params![connection_id, u64_to_i64(lease_seq)],
        )?;
    }
    Ok(())
}

fn check_row_fence(
    conn: &Connection,
    existing: &DiscordOutboxEntry,
    lease_seq: u64,
) -> Result<(), DiscordStoreError> {
    check_and_advance_fence(conn, &existing.connection_id, lease_seq)?;
    if lease_seq < existing.lease_seq {
        return Err(DiscordStoreError::StaleLeaseFence {
            provided: lease_seq,
            highest: existing.lease_seq,
        });
    }
    Ok(())
}

fn fetch_outbox_by_id(
    conn: &Connection,
    outbox_id: &str,
) -> Result<Option<DiscordOutboxEntry>, DiscordStoreError> {
    conn.query_row(
        "SELECT outbox_id, connection_id, idempotency_key, lease_seq,
                channel_id, discord_thread_id, reply_to_message_id, target_external_user_id,
                text, status, attempts, max_attempts, next_attempt_at_ms,
                created_at_ms, updated_at_ms, last_error, discord_message_id
         FROM discord_outbox
         WHERE outbox_id = ?1",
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
        "SELECT outbox_id, connection_id, idempotency_key, lease_seq,
                channel_id, discord_thread_id, reply_to_message_id, target_external_user_id,
                text, status, attempts, max_attempts, next_attempt_at_ms,
                created_at_ms, updated_at_ms, last_error, discord_message_id
         FROM discord_outbox
         WHERE connection_id = ?1 AND idempotency_key = ?2",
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
        status: DiscordOutboxStatus::parse(&status_raw)?,
        attempts: row.get(10)?,
        max_attempts: row.get(11)?,
        next_attempt_at_ms: i64_to_u64(row.get(12)?),
        created_at_ms: i64_to_u64(row.get(13)?),
        updated_at_ms: i64_to_u64(row.get(14)?),
        last_error: row.get(15)?,
        discord_message_id: row.get(16)?,
    })
}
