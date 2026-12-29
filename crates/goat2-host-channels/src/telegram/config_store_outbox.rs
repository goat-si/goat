//! [`TelegramConfigStore`] lease-fenced outbox methods (`telegram_outbox` +
//! `telegram_outbox_fences`). `ambiguous` entries are terminal and NEVER auto-retried.

use std::sync::atomic::AtomicU64;

use rusqlite::{Connection, Row, TransactionBehavior, params};

use super::config_store::{
    TELEGRAM_OUTBOX_TERMINAL_RETENTION_MS, TelegramConfigStore, TelegramConfigStoreError,
    TelegramOutboxEnqueueOutcome, TelegramOutboxEnqueueRequest, TelegramOutboxEntry,
    TelegramOutboxStatus, i64_to_u64, u64_to_i64,
};
use super::format::normalize_message_thread_id;
use super::redact_telegram_error;
use crate::live_progress::ReplyState;
use crate::outbox_fence::{
    OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT, OUTBOX_TERMINAL_RETENTION_MS, OutboxFenceError,
    OutboxRowMeta, OutboxStatus, OutboxStoreSpec, OutboxTables, RetryRequest, TELEGRAM_OUTBOX,
    advance_fence_tx, check_and_advance_fence, claim_due_entries, fold_reply_state,
    has_active_outbox, impl_outbox_status_conversions, mark_delivered_tx, mark_retryable_tx,
    mark_terminal_tx, max_observed_fence, maybe_prune_terminal_on_outbox_write, mutate_outbox_row,
    prune_terminal_batch, settle_stale_in_flight_tx,
};

static TELEGRAM_OUTBOX_WRITES_SINCE_PRUNE: AtomicU64 = AtomicU64::new(0);

const _: () = assert!(TELEGRAM_OUTBOX_TERMINAL_RETENTION_MS == OUTBOX_TERMINAL_RETENTION_MS);

const OUTBOX_COLS: &str = "outbox_id, connection_id, idempotency_key, lease_seq, chat_id, \
    message_thread_id, reply_to_message_id, target_external_user_id, text, parse_mode, status, \
    attempts, max_attempts, next_attempt_at_ms, created_at_ms, updated_at_ms, last_error, \
    telegram_message_id";

impl_outbox_status_conversions!(TelegramOutboxStatus);

struct TelegramOutboxSpec;

impl OutboxStoreSpec for TelegramOutboxSpec {
    type Entry = TelegramOutboxEntry;
    type Error = TelegramConfigStoreError;

    const TABLES: OutboxTables = TELEGRAM_OUTBOX;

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
        TelegramConfigStoreError::OutboxNotFound(outbox_id)
    }

    fn map_fence_err(err: OutboxFenceError) -> Self::Error {
        match err {
            OutboxFenceError::StaleLeaseFence { provided, highest } => {
                TelegramConfigStoreError::StaleLeaseFence { provided, highest }
            }
            OutboxFenceError::Terminal { outbox_id, status } => {
                TelegramConfigStoreError::InvalidInput(format!(
                    "outbox entry {outbox_id} is in terminal status {status}"
                ))
            }
            OutboxFenceError::InvalidStatus(msg) => TelegramConfigStoreError::InvalidInput(msg),
            OutboxFenceError::Sqlite(err) => TelegramConfigStoreError::Sqlite(err),
        }
    }
}

impl TelegramConfigStore {
    fn after_outbox_write(&self, conn: &Connection, now_ms: u64) {
        maybe_prune_terminal_on_outbox_write(
            conn,
            TELEGRAM_OUTBOX,
            &TELEGRAM_OUTBOX_WRITES_SINCE_PRUNE,
            now_ms,
        );
        self.maybe_maintain_locked(conn);
    }

    pub fn max_observed_fence(&self) -> Result<u64, TelegramConfigStoreError> {
        Ok(max_observed_fence(&self.lock(), TELEGRAM_OUTBOX)?)
    }

    pub fn advance_lease_fence(
        &self,
        connection_id: &str,
        lease_seq: u64,
    ) -> Result<(), TelegramConfigStoreError> {
        advance_fence_tx::<TelegramOutboxSpec>(&mut self.lock(), connection_id, lease_seq)
    }

    /// Deletes up to one bounded batch of finished outbox rows whose `updated_at_ms <= older_than_ms`,
    /// preserving active (`pending`, `in_flight`) rows and the 7-day idempotency window.
    pub fn prune_terminal_outbox(
        &self,
        older_than_ms: u64,
    ) -> Result<usize, TelegramConfigStoreError> {
        let conn = self.lock();
        let removed = prune_terminal_batch(
            &conn,
            TELEGRAM_OUTBOX,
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
        check_and_advance_fence(&tx, TELEGRAM_OUTBOX, &req.connection_id, req.lease_seq)
            .map_err(TelegramOutboxSpec::map_fence_err)?;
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
        self.after_outbox_write(&conn, now_ms);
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
        let rows = stmt.query(params![
            connection_id,
            format!("reply:{thread_id}:"),
            format!("reply:{thread_id};"),
            u64_to_i64(since_ms),
        ])?;
        fold_reply_state(rows).map_err(TelegramOutboxSpec::map_fence_err)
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
        let mut conn = self.lock();
        let claimed = claim_due_entries::<TelegramOutboxSpec>(
            &mut conn,
            connection_id,
            current_lease_seq,
            now_ms,
            limit,
        )?;
        if !claimed.is_empty() {
            self.after_outbox_write(&conn, now_ms);
        }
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
        let updated = mark_delivered_tx::<TelegramOutboxSpec, _>(
            &mut conn,
            outbox_id,
            lease_seq,
            telegram_message_id,
            now_ms,
        )?;
        self.after_outbox_write(&conn, now_ms);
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
        let redacted = redact_telegram_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_retryable_tx::<TelegramOutboxSpec>(
            &mut conn,
            outbox_id,
            lease_seq,
            RetryRequest {
                base_backoff_ms: self.outbox_config.base_backoff_ms,
                max_backoff_ms: self.outbox_config.max_backoff_ms,
                retry_after_ms,
                redacted_error: &redacted,
            },
            now_ms,
        )?;
        self.after_outbox_write(&conn, now_ms);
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
        mutate_outbox_row::<TelegramOutboxSpec>(&mut conn, outbox_id, lease_seq, |tx, _| {
            tx.execute(
                "UPDATE telegram_outbox
                 SET status = 'pending', attempts = MAX(attempts - 1, 0), next_attempt_at_ms = ?2,
                     updated_at_ms = ?3
                 WHERE outbox_id = ?1",
                params![outbox_id, u64_to_i64(until_ms), u64_to_i64(now_ms)],
            )?;
            Ok(())
        })?;
        self.after_outbox_write(&conn, now_ms);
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
        let redacted = redact_telegram_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_terminal_tx::<TelegramOutboxSpec>(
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

    /// Marks an entry `ambiguous`: the send may have reached Telegram, so it is NEVER retried.
    pub fn mark_outbox_ambiguous(
        &self,
        outbox_id: &str,
        lease_seq: u64,
        raw_error: &str,
        extra_secrets: &[&str],
        now_ms: u64,
    ) -> Result<TelegramOutboxEntry, TelegramConfigStoreError> {
        let redacted = redact_telegram_error(raw_error, extra_secrets);
        let mut conn = self.lock();
        let updated = mark_terminal_tx::<TelegramOutboxSpec>(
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

    /// Marks `in_flight` rows left behind by an older lease as `ambiguous` (never auto-retried).
    pub fn mark_stale_in_flight_ambiguous(
        &self,
        connection_id: &str,
        current_lease_seq: u64,
        now_ms: u64,
    ) -> Result<usize, TelegramConfigStoreError> {
        let mut conn = self.lock();
        let changed = settle_stale_in_flight_tx::<TelegramOutboxSpec>(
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
        has_active_outbox(&self.lock(), TELEGRAM_OUTBOX, connection_id)
    }
}

fn fetch_outbox_by_id(
    conn: &Connection,
    outbox_id: &str,
) -> Result<Option<TelegramOutboxEntry>, TelegramConfigStoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {OUTBOX_COLS} FROM telegram_outbox WHERE outbox_id = ?1"
    ))?;
    let mut rows = stmt.query(params![outbox_id])?;
    rows.next()?.map(row_to_outbox_entry).transpose()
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
    rows.next()?.map(row_to_outbox_entry).transpose()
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
        status: OutboxStatus::parse(&status_raw)
            .map(TelegramOutboxStatus::from)
            .map_err(TelegramConfigStoreError::InvalidInput)?,
        attempts: row.get(11)?,
        max_attempts: row.get(12)?,
        next_attempt_at_ms: i64_to_u64(row.get(13)?),
        created_at_ms: i64_to_u64(row.get(14)?),
        updated_at_ms: i64_to_u64(row.get(15)?),
        last_error: row.get(16)?,
        telegram_message_id: row.get(17)?,
    })
}
