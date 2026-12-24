//! [`TelegramConfigStore`] lease-fenced outbox methods (`telegram_outbox` +
//! `telegram_outbox_fences`). `ambiguous` entries are terminal and NEVER auto-retried.

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::config_store::{
    TelegramConfigStore, TelegramConfigStoreError, TelegramOutboxEnqueueOutcome,
    TelegramOutboxEnqueueRequest, TelegramOutboxEntry, TelegramOutboxStatus, i64_to_u64,
    u64_to_i64,
};
use super::format::normalize_message_thread_id;
use super::redact_telegram_error;
use crate::live_progress::ReplyState;

const OUTBOX_COLS: &str = "outbox_id, connection_id, idempotency_key, lease_seq, chat_id, \
    message_thread_id, reply_to_message_id, target_external_user_id, text, parse_mode, status, \
    attempts, max_attempts, next_attempt_at_ms, created_at_ms, updated_at_ms, last_error, \
    telegram_message_id";

impl TelegramConfigStore {
    pub fn max_observed_fence(&self) -> Result<u64, TelegramConfigStoreError> {
        let conn = self.lock();
        let max_fence: i64 = conn.query_row(
            "SELECT COALESCE(MAX(highest_lease_seq), 0) FROM telegram_outbox_fences",
            [],
            |r| r.get(0),
        )?;
        Ok(i64_to_u64(max_fence))
    }

    pub fn advance_lease_fence(
        &self,
        connection_id: &str,
        lease_seq: u64,
    ) -> Result<(), TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, lease_seq)?;
        tx.commit()?;
        Ok(())
    }

    pub fn enqueue_outbox(
        &self,
        req: TelegramOutboxEnqueueRequest,
        now_ms: u64,
    ) -> Result<TelegramOutboxEnqueueOutcome, TelegramConfigStoreError> {
        if req.connection_id.trim().is_empty()
            || req.idempotency_key.trim().is_empty()
            || req.chat_id.trim().is_empty()
        {
            return Err(TelegramConfigStoreError::InvalidInput(
                "connection_id, idempotency_key, and chat_id must be non-empty".into(),
            ));
        }
        let normalized_tid = normalize_message_thread_id(req.message_thread_id);
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, &req.connection_id, req.lease_seq)?;

        if let Some(existing) =
            fetch_outbox_by_idempotency(&tx, &req.connection_id, &req.idempotency_key)?
        {
            tx.commit()?;
            return Ok(TelegramOutboxEnqueueOutcome {
                entry: existing,
                created: false,
            });
        }

        let outbox_id = format!("tg-outbox-{}", uuid::Uuid::new_v4());
        let max_attempts = req
            .max_attempts
            .unwrap_or(self.outbox_config.max_attempts)
            .max(1);
        let now_i64 = u64_to_i64(now_ms);
        tx.execute(
            "INSERT INTO telegram_outbox (
                outbox_id, connection_id, idempotency_key, lease_seq, chat_id,
                message_thread_id, reply_to_message_id, target_external_user_id,
                text, parse_mode, status, attempts, max_attempts,
                next_attempt_at_ms, created_at_ms, updated_at_ms, last_error, telegram_message_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', 0, ?11, ?12, ?13, ?14, NULL, NULL)",
            params![
                outbox_id,
                req.connection_id,
                req.idempotency_key,
                u64_to_i64(req.lease_seq),
                req.chat_id,
                normalized_tid,
                req.reply_to_message_id,
                req.target_external_user_id,
                req.text,
                req.parse_mode,
                max_attempts,
                now_i64,
                now_i64,
                now_i64,
            ],
        )?;
        let entry = TelegramOutboxEntry {
            outbox_id,
            connection_id: req.connection_id,
            idempotency_key: req.idempotency_key,
            lease_seq: req.lease_seq,
            chat_id: req.chat_id,
            message_thread_id: normalized_tid,
            reply_to_message_id: req.reply_to_message_id,
            target_external_user_id: req.target_external_user_id,
            text: req.text,
            parse_mode: req.parse_mode,
            status: TelegramOutboxStatus::Pending,
            attempts: 0,
            max_attempts,
            next_attempt_at_ms: now_ms,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            last_error: None,
            telegram_message_id: None,
        };
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok(TelegramOutboxEnqueueOutcome {
            entry,
            created: true,
        })
    }

    /// Where the answers of `thread_id` queued since `since_ms` are. Their keys are `reply:<thread>:<seq>#<part>`
    /// (unified_outbox.rs).
    pub(crate) fn reply_state(
        &self,
        connection_id: &str,
        thread_id: &str,
        since_ms: u64,
    ) -> Result<ReplyState, TelegramConfigStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT status FROM telegram_outbox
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
            match outbox_status_from_str(&status)? {
                TelegramOutboxStatus::Pending | TelegramOutboxStatus::InFlight => {
                    return Ok(ReplyState::Pending);
                }
                TelegramOutboxStatus::Delivered if state == ReplyState::None => {
                    state = ReplyState::Delivered;
                }
                TelegramOutboxStatus::Delivered => {}
                _ => state = ReplyState::Unconfirmed,
            }
        }
        Ok(state)
    }

    /// Claims up to `limit` due `pending` rows. Never claims `ambiguous`, `dead_letter`,
    /// `delivered`, `failed`, or `in_flight` rows.
    pub fn claim_due_outbox(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<TelegramOutboxEntry>, TelegramConfigStoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, current_lease_seq)?;
        let now_i64 = u64_to_i64(now_ms);
        let mut ids = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT outbox_id FROM telegram_outbox
                 WHERE connection_id = ?1 AND status = 'pending' AND next_attempt_at_ms <= ?2
                 ORDER BY next_attempt_at_ms ASC, created_at_ms ASC, outbox_id ASC LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![connection_id, now_i64, limit as i64])?;
            while let Some(row) = rows.next()? {
                ids.push(row.get::<_, String>(0)?);
            }
        }
        let mut claimed = Vec::with_capacity(ids.len());
        for id in ids {
            tx.execute(
                "UPDATE telegram_outbox
                 SET status = 'in_flight', lease_seq = ?2, attempts = attempts + 1, updated_at_ms = ?3
                 WHERE outbox_id = ?1 AND status = 'pending'",
                params![id, u64_to_i64(current_lease_seq), now_i64],
            )?;
            if let Some(entry) = fetch_outbox_by_id(&tx, &id)? {
                claimed.push(entry);
            }
        }
        tx.commit()?;
        Ok(claimed)
    }

    pub fn mark_outbox_delivered(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        telegram_message_id: i64,
        now_ms: u64,
    ) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        tx.execute(
            "UPDATE telegram_outbox
             SET status = 'delivered', lease_seq = ?2, telegram_message_id = ?3,
                 last_error = NULL, updated_at_ms = ?4
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                u64_to_i64(lease_seq),
                telegram_message_id,
                u64_to_i64(now_ms)
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn mark_outbox_retryable_failure(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        retry_after_ms: Option<u64>,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;

        let redacted = redact_telegram_error(raw_error, extra_secrets);
        let (next_status, next_attempt_at_ms) = if existing.attempts >= existing.max_attempts {
            (TelegramOutboxStatus::DeadLetter, now_ms)
        } else {
            let shift = existing.attempts.saturating_sub(1).min(30);
            let exp = self
                .outbox_config
                .base_backoff_ms
                .saturating_mul(1u64 << shift)
                .min(self.outbox_config.max_backoff_ms);
            (
                TelegramOutboxStatus::Pending,
                now_ms.saturating_add(retry_after_ms.unwrap_or(exp)),
            )
        };
        tx.execute(
            "UPDATE telegram_outbox
             SET status = ?2, lease_seq = ?3, next_attempt_at_ms = ?4,
                 last_error = ?5, updated_at_ms = ?6
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                outbox_status_to_str(next_status),
                u64_to_i64(lease_seq),
                u64_to_i64(next_attempt_at_ms),
                redacted,
                u64_to_i64(now_ms),
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        Ok(updated)
    }

    /// Puts a claimed entry back until `until_ms` because nothing was sent: the claim costs no attempt.
    pub(crate) fn defer_outbox(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        until_ms: u64,
        now_ms: u64,
    ) -> Result<(), TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        tx.execute(
            "UPDATE telegram_outbox
             SET status = 'pending', attempts = MAX(attempts - 1, 0), next_attempt_at_ms = ?2,
                 updated_at_ms = ?3
             WHERE outbox_id = ?1",
            params![outbox_id, u64_to_i64(until_ms), u64_to_i64(now_ms)],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mark_outbox_permanent_failure(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
        self.mark_terminal_outbox_status(
            outbox_id,
            lease_seq,
            "dead_letter",
            raw_error,
            extra_secrets,
            now_ms,
        )
    }

    /// Marks an entry `ambiguous`: the send may have reached Telegram, so it is NEVER retried.
    pub fn mark_outbox_ambiguous(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
        self.mark_terminal_outbox_status(
            outbox_id,
            lease_seq,
            "ambiguous",
            raw_error,
            extra_secrets,
            now_ms,
        )
    }

    fn mark_terminal_outbox_status(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        status: &str,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        check_row_fence(&tx, &existing, lease_seq)?;
        let redacted = redact_telegram_error(raw_error, extra_secrets);
        tx.execute(
            "UPDATE telegram_outbox
             SET status = ?2, lease_seq = ?3, last_error = ?4, updated_at_ms = ?5
             WHERE outbox_id = ?1",
            params![
                outbox_id,
                status,
                u64_to_i64(lease_seq),
                redacted,
                u64_to_i64(now_ms)
            ],
        )?;
        let updated = fetch_outbox_by_id(&tx, outbox_id)?
            .ok_or_else(|| TelegramConfigStoreError::OutboxNotFound(outbox_id.to_owned()))?;
        tx.commit()?;
        Ok(updated)
    }

    /// Marks `in_flight` rows left behind by an older lease as `ambiguous` (never auto-retried).
    pub fn mark_stale_in_flight_ambiguous(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
    ) -> Result<usize, TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_and_advance_fence(&tx, connection_id, current_lease_seq)?;
        let changed = tx.execute(
            "UPDATE telegram_outbox
             SET status = 'ambiguous', lease_seq = ?2,
                 last_error = 'delivery outcome unknown: previous holder stopped mid-send',
                 updated_at_ms = ?3
             WHERE connection_id = ?1 AND status = 'in_flight' AND lease_seq < ?2",
            params![
                connection_id,
                u64_to_i64(current_lease_seq),
                u64_to_i64(now_ms)
            ],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    pub fn list_outbox(
        &self,
        connection_id: &str,
    ) -> Result<Vec<TelegramOutboxEntry>, TelegramConfigStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUTBOX_COLS} FROM telegram_outbox
             WHERE connection_id = ?1 ORDER BY created_at_ms ASC, outbox_id ASC"
        ))?;
        let mut rows = stmt.query(params![connection_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_outbox_entry(row)?);
        }
        Ok(out)
    }

    /// Returns true if any `pending` or `in_flight` row exists for `connection_id` (or globally when `None`).
    pub fn has_active_outbox(&self, connection_id: Option<&str>) -> bool {
        let conn = self.lock();
        match connection_id {
            Some(cid) => conn
                .query_row(
                    "SELECT 1 FROM telegram_outbox WHERE connection_id = ?1 AND status IN ('pending', 'in_flight') LIMIT 1",
                    params![cid],
                    |_| Ok(()),
                )
                .is_ok(),
            None => conn
                .query_row(
                    "SELECT 1 FROM telegram_outbox WHERE status IN ('pending', 'in_flight') LIMIT 1",
                    [],
                    |_| Ok(()),
                )
                .is_ok(),
        }
    }
}

fn check_and_advance_fence(
    conn: &Connection,
    connection_id: &str,
    lease_seq: u64,
) -> Result<(), TelegramConfigStoreError> {
    let highest = conn
        .query_row(
            "SELECT highest_lease_seq FROM telegram_outbox_fences WHERE connection_id = ?1",
            params![connection_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .map(i64_to_u64)
        .unwrap_or(0);
    if lease_seq == 0 || lease_seq < highest {
        return Err(TelegramConfigStoreError::StaleLeaseFence {
            provided: lease_seq,
            highest,
        });
    }
    if lease_seq > highest {
        conn.execute(
            "INSERT OR REPLACE INTO telegram_outbox_fences (connection_id, highest_lease_seq) VALUES (?1, ?2)",
            params![connection_id, u64_to_i64(lease_seq)],
        )?;
    }
    Ok(())
}

fn check_row_fence(
    conn: &Connection,
    existing: &TelegramOutboxEntry,
    lease_seq: u64,
) -> Result<(), TelegramConfigStoreError> {
    check_and_advance_fence(conn, &existing.connection_id, lease_seq)?;
    if lease_seq < existing.lease_seq {
        return Err(TelegramConfigStoreError::StaleLeaseFence {
            provided: lease_seq,
            highest: existing.lease_seq,
        });
    }
    Ok(())
}

fn fetch_outbox_by_id(
    conn: &Connection,
    outbox_id: &str,
) -> Result<Option<TelegramOutboxEntry>, TelegramConfigStoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {OUTBOX_COLS} FROM telegram_outbox WHERE outbox_id = ?1"
    ))?;
    let mut rows = stmt.query(params![outbox_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_outbox_entry(row)?)),
        None => Ok(None),
    }
}

fn fetch_outbox_by_idempotency(
    conn: &Connection,
    connection_id: &str,
    idempotency_key: &str,
) -> Result<Option<TelegramOutboxEntry>, TelegramConfigStoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {OUTBOX_COLS} FROM telegram_outbox WHERE connection_id = ?1 AND idempotency_key = ?2"
    ))?;
    let mut rows = stmt.query(params![connection_id, idempotency_key])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_outbox_entry(row)?)),
        None => Ok(None),
    }
}

fn row_to_outbox_entry(row: &Row<'_>) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
    let status_raw: String = row.get(10)?;
    Ok(TelegramOutboxEntry {
        outbox_id: row.get(0)?,
        connection_id: row.get(1)?,
        idempotency_key: row.get(2)?,
        lease_seq: i64_to_u64(row.get(3)?),
        chat_id: row.get(4)?,
        message_thread_id: row.get(5)?,
        reply_to_message_id: row.get(6)?,
        target_external_user_id: row.get(7)?,
        text: row.get(8)?,
        parse_mode: row.get(9)?,
        status: outbox_status_from_str(&status_raw)?,
        attempts: row.get(11)?,
        max_attempts: row.get(12)?,
        next_attempt_at_ms: i64_to_u64(row.get(13)?),
        created_at_ms: i64_to_u64(row.get(14)?),
        updated_at_ms: i64_to_u64(row.get(15)?),
        last_error: row.get(16)?,
        telegram_message_id: row.get(17)?,
    })
}

fn outbox_status_to_str(status: TelegramOutboxStatus) -> &'static str {
    match status {
        TelegramOutboxStatus::Pending => "pending",
        TelegramOutboxStatus::InFlight => "in_flight",
        TelegramOutboxStatus::Delivered => "delivered",
        TelegramOutboxStatus::Ambiguous => "ambiguous",
        TelegramOutboxStatus::DeadLetter => "dead_letter",
        TelegramOutboxStatus::Failed => "failed",
    }
}

fn outbox_status_from_str(s: &str) -> Result<TelegramOutboxStatus, TelegramConfigStoreError> {
    match s {
        "pending" => Ok(TelegramOutboxStatus::Pending),
        "in_flight" => Ok(TelegramOutboxStatus::InFlight),
        "delivered" => Ok(TelegramOutboxStatus::Delivered),
        "ambiguous" => Ok(TelegramOutboxStatus::Ambiguous),
        "dead_letter" => Ok(TelegramOutboxStatus::DeadLetter),
        "failed" => Ok(TelegramOutboxStatus::Failed),
        other => Err(TelegramConfigStoreError::InvalidInput(format!(
            "unknown outbox status {other}"
        ))),
    }
}
