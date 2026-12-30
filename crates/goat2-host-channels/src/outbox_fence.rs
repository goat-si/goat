//! Shared SQLite outbox fencing, status-string conversion, stale `in_flight` settling,
//! finished-row immutability guards, retry backoff updates, and batched 7-day terminal retention
//! helpers shared across Slack, Discord, and Telegram outbox ledgers.
//!
//! Row schemas, idempotent enqueue payloads, and platform delivery stay per-channel; every table
//! and column identifier below is a compile-time `&'static str` descriptor.

use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{
    Connection, OptionalExtension, Rows, ToSql, Transaction, TransactionBehavior, params,
};

use crate::live_progress::ReplyState;

/// Retention window for finished outbox rows (`delivered`, `failed`, `dead_letter`, `ambiguous`):
/// 7 days in milliseconds. Pruning also removes the idempotency key, so the 7-day window MUST stay.
pub(crate) const OUTBOX_TERMINAL_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Maximum finished rows deleted per retention sweep so pruning never stalls hot SQLite writes.
pub(crate) const OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT: i64 = 512;

/// Write-change interval between periodic best-effort 7-day retention sweeps.
pub(crate) const OUTBOX_MAINTENANCE_WRITE_INTERVAL: u64 = 128;

/// Static table/column names for a channel's durable outbox tables.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OutboxTables {
    pub outbox_table: &'static str,
    pub fences_table: &'static str,
    pub claim_tiebreak_col: &'static str,
    pub delivered_id_col: &'static str,
}

pub(crate) const SLACK_OUTBOX: OutboxTables = OutboxTables {
    outbox_table: "slack_outbox",
    fences_table: "slack_outbox_fences",
    claim_tiebreak_col: "rowid",
    delivered_id_col: "slack_message_ts",
};

pub(crate) const DISCORD_OUTBOX: OutboxTables = OutboxTables {
    outbox_table: "discord_outbox",
    fences_table: "discord_outbox_fences",
    claim_tiebreak_col: "outbox_id",
    delivered_id_col: "discord_message_id",
};

pub(crate) const TELEGRAM_OUTBOX: OutboxTables = OutboxTables {
    outbox_table: "telegram_outbox",
    fences_table: "telegram_outbox_fences",
    claim_tiebreak_col: "outbox_id",
    delivered_id_col: "telegram_message_id",
};

/// Canonical outbox lifecycle status shared across Slack, Discord, and Telegram SQLite storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutboxStatus {
    Pending,
    InFlight,
    Delivered,
    Ambiguous,
    DeadLetter,
    Failed,
}

impl OutboxStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Delivered => "delivered",
            Self::Ambiguous => "ambiguous",
            Self::DeadLetter => "dead_letter",
            Self::Failed => "failed",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "pending" => Ok(Self::Pending),
            "in_flight" => Ok(Self::InFlight),
            "delivered" => Ok(Self::Delivered),
            "ambiguous" => Ok(Self::Ambiguous),
            "dead_letter" => Ok(Self::DeadLetter),
            "failed" => Ok(Self::Failed),
            other => Err(format!("unknown outbox status {other}")),
        }
    }

    /// Finished rows (`delivered`, `ambiguous`, `dead_letter`, `failed`) are immutable and never
    /// claimed or retried.
    pub(crate) const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Delivered | Self::Ambiguous | Self::DeadLetter | Self::Failed
        )
    }
}

macro_rules! impl_outbox_status_conversions {
    ($platform:ty) => {
        impl From<$platform> for crate::outbox_fence::OutboxStatus {
            fn from(status: $platform) -> Self {
                match status {
                    <$platform>::Pending => Self::Pending,
                    <$platform>::InFlight => Self::InFlight,
                    <$platform>::Delivered => Self::Delivered,
                    <$platform>::Ambiguous => Self::Ambiguous,
                    <$platform>::DeadLetter => Self::DeadLetter,
                    <$platform>::Failed => Self::Failed,
                }
            }
        }

        impl From<crate::outbox_fence::OutboxStatus> for $platform {
            fn from(status: crate::outbox_fence::OutboxStatus) -> Self {
                match status {
                    crate::outbox_fence::OutboxStatus::Pending => Self::Pending,
                    crate::outbox_fence::OutboxStatus::InFlight => Self::InFlight,
                    crate::outbox_fence::OutboxStatus::Delivered => Self::Delivered,
                    crate::outbox_fence::OutboxStatus::Ambiguous => Self::Ambiguous,
                    crate::outbox_fence::OutboxStatus::DeadLetter => Self::DeadLetter,
                    crate::outbox_fence::OutboxStatus::Failed => Self::Failed,
                }
            }
        }
    };
}
pub(crate) use impl_outbox_status_conversions;

/// Shared fence/immutability/status error mapped into each platform store's public error enum.
#[derive(Debug)]
pub(crate) enum OutboxFenceError {
    StaleLeaseFence {
        provided: u64,
        highest: u64,
    },
    Terminal {
        outbox_id: String,
        status: &'static str,
    },
    InvalidStatus(String),
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for OutboxFenceError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// Existing outbox row metadata checked before any state transition.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OutboxRowMeta<'a> {
    pub connection_id: &'a str,
    pub outbox_id: &'a str,
    pub lease_seq: u64,
    pub status: OutboxStatus,
    pub attempts: u32,
    pub max_attempts: u32,
}

/// Retry backoff policy parameters supplied by each platform store.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RetryRequest<'a> {
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub retry_after_ms: Option<u64>,
    pub redacted_error: &'a str,
}

/// Per-platform row/error adapter used by the shared transactional outbox helpers below.
pub(crate) trait OutboxStoreSpec {
    type Entry;
    type Error: From<rusqlite::Error>;

    const TABLES: OutboxTables;

    fn fetch_by_id(conn: &Connection, outbox_id: &str) -> Result<Option<Self::Entry>, Self::Error>;
    fn row_meta(entry: &Self::Entry) -> OutboxRowMeta<'_>;
    fn not_found(outbox_id: String) -> Self::Error;
    fn map_fence_err(err: OutboxFenceError) -> Self::Error;
}

pub(crate) fn u64_to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

pub(crate) fn i64_to_u64(value: i64) -> u64 {
    value.max(0) as u64
}

pub(crate) fn max_observed_fence(conn: &Connection, tables: OutboxTables) -> rusqlite::Result<u64> {
    let max_fence: i64 = conn.query_row(
        &format!(
            "SELECT COALESCE(MAX(highest_lease_seq), 0) FROM {}",
            tables.fences_table
        ),
        [],
        |row| row.get(0),
    )?;
    Ok(i64_to_u64(max_fence))
}

pub(crate) fn check_and_advance_fence(
    conn: &Connection,
    tables: OutboxTables,
    connection_id: &str,
    lease_seq: u64,
) -> Result<(), OutboxFenceError> {
    let highest = conn
        .query_row(
            &format!(
                "SELECT highest_lease_seq FROM {} WHERE connection_id = ?1",
                tables.fences_table
            ),
            params![connection_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .map(i64_to_u64)
        .unwrap_or(0);
    if lease_seq == 0 || lease_seq < highest {
        return Err(OutboxFenceError::StaleLeaseFence {
            provided: lease_seq,
            highest,
        });
    }
    if lease_seq > highest {
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO {} (connection_id, highest_lease_seq) VALUES (?1, ?2)",
                tables.fences_table
            ),
            params![connection_id, u64_to_i64(lease_seq)],
        )?;
    }
    Ok(())
}

pub(crate) fn advance_fence_tx<S: OutboxStoreSpec>(
    conn: &mut Connection,
    connection_id: &str,
    lease_seq: u64,
) -> Result<(), S::Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_and_advance_fence(&tx, S::TABLES, connection_id, lease_seq).map_err(S::map_fence_err)?;
    tx.commit()?;
    Ok(())
}

/// Runs an IMMEDIATE transaction that fetches `outbox_id`, verifies monotonic lease fencing and
/// finished-row immutability, applies `mutate`, re-fetches the updated row, and commits.
pub(crate) fn mutate_outbox_row<S: OutboxStoreSpec>(
    conn: &mut Connection,
    outbox_id: &str,
    lease_seq: u64,
    mutate: impl FnOnce(&Transaction<'_>, OutboxRowMeta<'_>) -> Result<(), S::Error>,
) -> Result<S::Entry, S::Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing = S::fetch_by_id(&tx, outbox_id)?.ok_or_else(|| S::not_found(outbox_id.into()))?;
    let meta = S::row_meta(&existing);
    check_and_advance_fence(&tx, S::TABLES, meta.connection_id, lease_seq)
        .map_err(S::map_fence_err)?;
    if lease_seq < meta.lease_seq {
        return Err(S::map_fence_err(OutboxFenceError::StaleLeaseFence {
            provided: lease_seq,
            highest: meta.lease_seq,
        }));
    }
    if meta.status.is_terminal() {
        return Err(S::map_fence_err(OutboxFenceError::Terminal {
            outbox_id: meta.outbox_id.to_owned(),
            status: meta.status.as_str(),
        }));
    }
    mutate(&tx, meta)?;
    let updated = S::fetch_by_id(&tx, outbox_id)?.ok_or_else(|| S::not_found(outbox_id.into()))?;
    tx.commit()?;
    Ok(updated)
}

/// Claims up to `limit` due `pending` rows under `lease_seq`. Never claims finished or `in_flight` rows.
pub(crate) fn claim_due_entries<S: OutboxStoreSpec>(
    conn: &mut Connection,
    connection_id: &str,
    lease_seq: u64,
    now_ms: u64,
    limit: usize,
) -> Result<Vec<S::Entry>, S::Error> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_and_advance_fence(&tx, S::TABLES, connection_id, lease_seq).map_err(S::map_fence_err)?;
    let now_i64 = u64_to_i64(now_ms);
    let mut ids = Vec::new();
    {
        let mut stmt = tx.prepare(&format!(
            "SELECT outbox_id FROM {}
             WHERE connection_id = ?1 AND status = 'pending' AND next_attempt_at_ms <= ?2
             ORDER BY next_attempt_at_ms ASC, created_at_ms ASC, {} ASC LIMIT ?3",
            S::TABLES.outbox_table,
            S::TABLES.claim_tiebreak_col
        ))?;
        let mut rows = stmt.query(params![connection_id, now_i64, limit as i64])?;
        while let Some(row) = rows.next()? {
            ids.push(row.get::<_, String>(0)?);
        }
    }
    let lease_i64 = u64_to_i64(lease_seq);
    let mut claimed = Vec::with_capacity(ids.len());
    for id in ids {
        tx.execute(
            &format!(
                "UPDATE {}
                 SET status = 'in_flight', lease_seq = ?2, attempts = attempts + 1, updated_at_ms = ?3
                 WHERE outbox_id = ?1 AND status = 'pending'",
                S::TABLES.outbox_table
            ),
            params![id, lease_i64, now_i64],
        )?;
        if let Some(entry) = S::fetch_by_id(&tx, &id)? {
            claimed.push(entry);
        }
    }
    tx.commit()?;
    Ok(claimed)
}

pub(crate) fn mark_delivered_tx<S: OutboxStoreSpec, T: ToSql>(
    conn: &mut Connection,
    outbox_id: &str,
    lease_seq: u64,
    message_id: T,
    now_ms: u64,
) -> Result<S::Entry, S::Error> {
    mutate_outbox_row::<S>(conn, outbox_id, lease_seq, |tx, _| {
        tx.execute(
            &format!(
                "UPDATE {}
                 SET status = 'delivered', lease_seq = ?2, {} = ?3, last_error = NULL, updated_at_ms = ?4
                 WHERE outbox_id = ?1",
                S::TABLES.outbox_table,
                S::TABLES.delivered_id_col
            ),
            params![outbox_id, u64_to_i64(lease_seq), message_id, u64_to_i64(now_ms)],
        )?;
        Ok(())
    })
}

pub(crate) fn mark_retryable_tx<S: OutboxStoreSpec>(
    conn: &mut Connection,
    outbox_id: &str,
    lease_seq: u64,
    req: RetryRequest<'_>,
    now_ms: u64,
) -> Result<S::Entry, S::Error> {
    mutate_outbox_row::<S>(conn, outbox_id, lease_seq, |tx, meta| {
        let (next_status, next_attempt_at_ms) = if meta.attempts >= meta.max_attempts {
            (OutboxStatus::DeadLetter, now_ms)
        } else {
            let shift = meta.attempts.saturating_sub(1).min(30);
            let exp_backoff = req
                .base_backoff_ms
                .saturating_mul(1u64 << shift)
                .min(req.max_backoff_ms);
            (
                OutboxStatus::Pending,
                now_ms.saturating_add(req.retry_after_ms.unwrap_or(exp_backoff)),
            )
        };
        tx.execute(
            &format!(
                "UPDATE {}
                 SET status = ?2, lease_seq = ?3, next_attempt_at_ms = ?4, last_error = ?5, updated_at_ms = ?6
                 WHERE outbox_id = ?1",
                S::TABLES.outbox_table
            ),
            params![
                outbox_id,
                next_status.as_str(),
                u64_to_i64(lease_seq),
                u64_to_i64(next_attempt_at_ms),
                req.redacted_error,
                u64_to_i64(now_ms),
            ],
        )?;
        Ok(())
    })
}

/// Persists a terminal error status (`failed` on Slack, `dead_letter` on Discord/Telegram, or
/// `ambiguous` on all platforms) with caller-redacted `redacted_error`.
pub(crate) fn mark_terminal_tx<S: OutboxStoreSpec>(
    conn: &mut Connection,
    outbox_id: &str,
    lease_seq: u64,
    status: OutboxStatus,
    redacted_error: &str,
    now_ms: u64,
) -> Result<S::Entry, S::Error> {
    debug_assert!(status.is_terminal());
    mutate_outbox_row::<S>(conn, outbox_id, lease_seq, |tx, _| {
        tx.execute(
            &format!(
                "UPDATE {} SET status = ?2, lease_seq = ?3, last_error = ?4, updated_at_ms = ?5
                 WHERE outbox_id = ?1",
                S::TABLES.outbox_table
            ),
            params![
                outbox_id,
                status.as_str(),
                u64_to_i64(lease_seq),
                redacted_error,
                u64_to_i64(now_ms),
            ],
        )?;
        Ok(())
    })
}

/// Settles `in_flight` rows from older leases into `ambiguous` (never auto-retried).
pub(crate) fn settle_stale_in_flight_tx<S: OutboxStoreSpec>(
    conn: &mut Connection,
    connection_id: &str,
    current_lease_seq: u64,
    now_ms: u64,
) -> Result<usize, S::Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_and_advance_fence(&tx, S::TABLES, connection_id, current_lease_seq)
        .map_err(S::map_fence_err)?;
    let changed = tx.execute(
        &format!(
            "UPDATE {}
             SET status = 'ambiguous', lease_seq = ?2,
                 last_error = 'delivery outcome unknown: previous holder stopped mid-send',
                 updated_at_ms = ?3
             WHERE connection_id = ?1 AND status = 'in_flight' AND lease_seq < ?2",
            S::TABLES.outbox_table
        ),
        params![
            connection_id,
            u64_to_i64(current_lease_seq),
            u64_to_i64(now_ms),
        ],
    )?;
    tx.commit()?;
    Ok(changed)
}

/// Deletes up to `batch_limit` finished rows whose `updated_at_ms <= older_than_ms`, preserving
/// active (`pending`, `in_flight`) rows.
pub(crate) fn prune_terminal_batch(
    conn: &Connection,
    tables: OutboxTables,
    older_than_ms: u64,
    batch_limit: i64,
) -> rusqlite::Result<usize> {
    conn.execute(
        &format!(
            "DELETE FROM {} WHERE rowid IN (
                SELECT rowid FROM {}
                WHERE status IN ('delivered', 'failed', 'dead_letter', 'ambiguous')
                  AND updated_at_ms <= ?1
                LIMIT ?2
             )",
            tables.outbox_table, tables.outbox_table
        ),
        params![u64_to_i64(older_than_ms), batch_limit.max(1)],
    )
}

/// Best-effort periodic 7-day retention pruning triggered every
/// [`OUTBOX_MAINTENANCE_WRITE_INTERVAL`] outbox writes on this platform. Counted independently of
/// SQLite `total_changes()` so unrelated dedup/offset/conversation writes and batch deletes can
/// never skip or shift the prune cadence.
pub(crate) fn maybe_prune_terminal_on_outbox_write(
    conn: &Connection,
    tables: OutboxTables,
    counter: &AtomicU64,
    now_ms: u64,
) {
    let count = counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if count.is_multiple_of(OUTBOX_MAINTENANCE_WRITE_INTERVAL)
        && let Some(cutoff) = now_ms.checked_sub(OUTBOX_TERMINAL_RETENTION_MS)
    {
        let _ = prune_terminal_batch(conn, tables, cutoff, OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT);
    }
}

pub(crate) fn has_active_outbox(
    conn: &Connection,
    tables: OutboxTables,
    connection_id: Option<&str>,
) -> bool {
    match connection_id {
        Some(cid) => conn
            .query_row(
                &format!(
                    "SELECT 1 FROM {} WHERE connection_id = ?1 AND status IN ('pending', 'in_flight') LIMIT 1",
                    tables.outbox_table
                ),
                params![cid],
                |_| Ok(()),
            )
            .is_ok(),
        None => conn
            .query_row(
                &format!(
                    "SELECT 1 FROM {} WHERE status IN ('pending', 'in_flight') LIMIT 1",
                    tables.outbox_table
                ),
                [],
                |_| Ok(()),
            )
            .is_ok(),
    }
}

pub(crate) fn fold_reply_state(mut rows: Rows<'_>) -> Result<ReplyState, OutboxFenceError> {
    let mut state = ReplyState::None;
    while let Some(row) = rows.next()? {
        let status_raw: String = row.get(0)?;
        match OutboxStatus::parse(&status_raw).map_err(OutboxFenceError::InvalidStatus)? {
            OutboxStatus::Pending | OutboxStatus::InFlight => return Ok(ReplyState::Pending),
            OutboxStatus::Delivered if state == ReplyState::None => state = ReplyState::Delivered,
            OutboxStatus::Delivered => {}
            OutboxStatus::Ambiguous | OutboxStatus::DeadLetter | OutboxStatus::Failed => {
                state = ReplyState::Unconfirmed;
            }
        }
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{ReplyAddress, SlackOutboxStatus};

    use super::{OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT, OUTBOX_TERMINAL_RETENTION_MS};
    use crate::discord::config_store::{
        DiscordOutboxEnqueueRequest, DiscordOutboxStatus, DiscordStateStore, DiscordStoreError,
    };
    use crate::slack::outbox::{OutboxEnqueueRequest, OutboxError, SlackOutboxLedger};
    use crate::telegram::config_store::{
        TelegramConfigStore, TelegramConfigStoreError, TelegramOutboxEnqueueRequest,
        TelegramOutboxStatus,
    };

    const DAY_MS: u64 = 24 * 60 * 60 * 1000;
    const T0: u64 = 1_700_000_000_000;

    fn discord_req(key: &str) -> DiscordOutboxEnqueueRequest {
        DiscordOutboxEnqueueRequest {
            connection_id: "d1".into(),
            idempotency_key: key.into(),
            lease_seq: 1,
            channel_id: "c1".into(),
            discord_thread_id: None,
            reply_to_message_id: None,
            target_external_user_id: None,
            text: "hi".into(),
            max_attempts: None,
        }
    }

    fn telegram_req(key: &str) -> TelegramOutboxEnqueueRequest {
        TelegramOutboxEnqueueRequest {
            connection_id: "t1".into(),
            idempotency_key: key.into(),
            lease_seq: 1,
            chat_id: "100".into(),
            message_thread_id: None,
            reply_to_message_id: None,
            target_external_user_id: None,
            text: "hi".into(),
            parse_mode: None,
            max_attempts: None,
        }
    }

    #[test]
    fn slack_refuses_mutating_finished_rows_and_preserves_failed_status_and_redaction() {
        let ledger = SlackOutboxLedger::open_in_memory().unwrap();
        let secret = "xoxb-111111-222222-SUPERSECRETTOKEN";
        let make = |key: &str, max_attempts: Option<u32>| {
            let entry = ledger
                .enqueue(
                    OutboxEnqueueRequest {
                        connection_id: "s1".into(),
                        idempotency_key: key.into(),
                        lease_seq: 1,
                        reply_address: ReplyAddress {
                            channel_id: "C1".into(),
                            thread_ts: Some("1700000000.0001".into()),
                            team_id: Some("T1".into()),
                            reply_broadcast: false,
                        },
                        text: "hi".into(),
                        max_attempts,
                    },
                    T0,
                )
                .unwrap()
                .entry;
            ledger.claim_due("s1", 1, T0, 1).unwrap();
            entry.outbox_id
        };

        let delivered = make("k-del", None);
        ledger.mark_delivered(&delivered, 1, "1.1", T0).unwrap();
        let failed = make("k-fail", None);
        let failed_row = ledger
            .mark_permanent_failure(&failed, 1, &format!("denied {secret}"), &[secret], T0)
            .unwrap();
        assert_eq!(failed_row.status, SlackOutboxStatus::Failed);
        assert!(!failed_row.last_error.as_deref().unwrap().contains(secret));
        let dead = make("k-dead", Some(1));
        assert_eq!(
            ledger
                .mark_retryable_failure(&dead, 1, &format!("err {secret}"), None, &[secret], T0)
                .unwrap()
                .status,
            SlackOutboxStatus::DeadLetter
        );
        let ambig = make("k-amb", None);
        let ambig_row = ledger
            .mark_ambiguous(&ambig, 1, &format!("timeout {secret}"), &[secret], T0)
            .unwrap();
        assert_eq!(ambig_row.status, SlackOutboxStatus::Ambiguous);
        assert!(!ambig_row.last_error.as_deref().unwrap().contains(secret));

        for id in [&delivered, &failed, &dead, &ambig] {
            assert!(matches!(
                ledger.mark_delivered(id, 2, "2.2", T0 + 1),
                Err(OutboxError::OutboxTerminal { .. })
            ));
            assert!(matches!(
                ledger.mark_retryable_failure(id, 2, "retry", None, &[], T0 + 1),
                Err(OutboxError::OutboxTerminal { .. })
            ));
            assert!(matches!(
                ledger.mark_permanent_failure(id, 2, "perm", &[], T0 + 1),
                Err(OutboxError::OutboxTerminal { .. })
            ));
            assert!(matches!(
                ledger.mark_ambiguous(id, 2, "amb", &[], T0 + 1),
                Err(OutboxError::OutboxTerminal { .. })
            ));
        }
        assert_eq!(ledger.max_observed_fence().unwrap(), 1);
        assert!(
            ledger
                .claim_due("s1", 1, T0 + 10_000, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn telegram_refuses_mutating_finished_rows_refunds_deferral_and_preserves_dead_letter() {
        let store = TelegramConfigStore::open_in_memory().unwrap();
        let secret = "123456:ABCDEF_SECRET_TOKEN_VALUE";
        let make = |key: &str| {
            let id = store
                .enqueue_outbox(telegram_req(key), T0)
                .unwrap()
                .entry
                .outbox_id;
            store.claim_due_outbox("t1", 1, T0, 1).unwrap();
            id
        };

        let deferred_id = make("k-defer");
        store.defer_outbox(&deferred_id, 1, T0 + 5_000, T0).unwrap();
        let deferred = store
            .list_outbox("t1")
            .unwrap()
            .into_iter()
            .find(|e| e.outbox_id == deferred_id)
            .unwrap();
        assert_eq!(deferred.status, TelegramOutboxStatus::Pending);
        assert_eq!(deferred.attempts, 0, "defer_outbox must refund attempt");
        assert_eq!(deferred.next_attempt_at_ms, T0 + 5_000);

        let delivered = make("k-del");
        store.mark_outbox_delivered(&delivered, 1, 77, T0).unwrap();
        let perm = make("k-perm");
        let perm_row = store
            .mark_outbox_permanent_failure(&perm, 1, &format!("403 {secret}"), &[secret], T0)
            .unwrap();
        assert_eq!(perm_row.status, TelegramOutboxStatus::DeadLetter);
        assert!(!perm_row.last_error.as_deref().unwrap().contains(secret));
        let ambig = make("k-amb");
        let ambig_row = store
            .mark_outbox_ambiguous(&ambig, 1, &format!("502 {secret}"), &[secret], T0)
            .unwrap();
        assert_eq!(ambig_row.status, TelegramOutboxStatus::Ambiguous);
        assert!(!ambig_row.last_error.as_deref().unwrap().contains(secret));

        for id in [&delivered, &perm, &ambig] {
            assert!(matches!(
                store.mark_outbox_delivered(id, 2, 88, T0 + 1),
                Err(TelegramConfigStoreError::InvalidInput(_))
            ));
            assert!(matches!(
                store.mark_outbox_retryable_failure(id, 2, "retry", None, &[], T0 + 1),
                Err(TelegramConfigStoreError::InvalidInput(_))
            ));
            assert!(matches!(
                store.mark_outbox_permanent_failure(id, 2, "perm", &[], T0 + 1),
                Err(TelegramConfigStoreError::InvalidInput(_))
            ));
            assert!(matches!(
                store.mark_outbox_ambiguous(id, 2, "amb", &[], T0 + 1),
                Err(TelegramConfigStoreError::InvalidInput(_))
            ));
            assert!(matches!(
                store.defer_outbox(id, 2, T0 + 10_000, T0 + 1),
                Err(TelegramConfigStoreError::InvalidInput(_))
            ));
        }
        assert_eq!(store.max_observed_fence().unwrap(), 1);
    }

    #[test]
    fn discord_and_telegram_prune_finished_rows_after_7_days_in_small_batches() {
        let discord = DiscordStateStore::open_in_memory().unwrap();
        let telegram = TelegramConfigStore::open_in_memory().unwrap();
        let backlog = (OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT as usize) + 40;

        for i in 0..backlog {
            let d = discord
                .enqueue_outbox(discord_req(&format!("old-{i}")), T0)
                .unwrap()
                .entry;
            discord
                .mark_outbox_delivered(&d.outbox_id, 1, "m", T0)
                .unwrap();
            let t = telegram
                .enqueue_outbox(telegram_req(&format!("old-{i}")), T0)
                .unwrap()
                .entry;
            telegram
                .mark_outbox_delivered(&t.outbox_id, 1, i as i64, T0)
                .unwrap();
        }

        let t_recent = T0 + 2 * DAY_MS;
        let t_now = T0 + OUTBOX_TERMINAL_RETENTION_MS + 1;
        let d_pending = discord
            .enqueue_outbox(discord_req("old-pending"), T0)
            .unwrap()
            .entry;
        let d_recent = discord
            .enqueue_outbox(discord_req("recent-del"), t_recent)
            .unwrap()
            .entry;
        discord
            .mark_outbox_delivered(&d_recent.outbox_id, 1, "m-rec", t_recent)
            .unwrap();
        assert!(matches!(
            discord.mark_outbox_ambiguous(&d_recent.outbox_id, 2, "nope", &[], t_recent),
            Err(DiscordStoreError::OutboxTerminal { .. })
        ));
        assert_eq!(
            discord.max_observed_fence().unwrap(),
            1,
            "rejected terminal Discord mutation must roll back lease fence"
        );

        let t_pending = telegram
            .enqueue_outbox(telegram_req("old-pending"), T0)
            .unwrap()
            .entry;
        let t_recent_row = telegram
            .enqueue_outbox(telegram_req("recent-del"), t_recent)
            .unwrap()
            .entry;
        telegram
            .mark_outbox_delivered(&t_recent_row.outbox_id, 1, 999, t_recent)
            .unwrap();

        let cutoff = t_now - OUTBOX_TERMINAL_RETENTION_MS;
        assert_eq!(
            discord.prune_terminal_outbox(cutoff).unwrap(),
            OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT as usize
        );
        assert_eq!(
            telegram.prune_terminal_outbox(cutoff).unwrap(),
            OUTBOX_TERMINAL_PRUNE_BATCH_LIMIT as usize
        );
        assert_eq!(discord.prune_terminal_outbox(cutoff).unwrap(), 40);
        assert_eq!(telegram.prune_terminal_outbox(cutoff).unwrap(), 40);

        let d_left = discord.list_outbox("d1").unwrap();
        assert_eq!(d_left.len(), 2);
        assert!(d_left.iter().any(
            |e| e.outbox_id == d_pending.outbox_id && e.status == DiscordOutboxStatus::Pending
        ));
        assert!(d_left.iter().any(
            |e| e.outbox_id == d_recent.outbox_id && e.status == DiscordOutboxStatus::Delivered
        ));

        let t_left = telegram.list_outbox("t1").unwrap();
        assert_eq!(t_left.len(), 2);
        assert!(t_left.iter().any(
            |e| e.outbox_id == t_pending.outbox_id && e.status == TelegramOutboxStatus::Pending
        ));
        assert!(t_left.iter().any(|e| e.outbox_id == t_recent_row.outbox_id
            && e.status == TelegramOutboxStatus::Delivered));

        // Interleave unrelated dedup writes before every outbox write so they cannot skip pruning.
        let t_later = t_recent + OUTBOX_TERMINAL_RETENTION_MS + 1;
        for i in 0..128 {
            discord
                .record_dedup_key(
                    "d1",
                    crate::discord::config_store::DiscordDedupKeyKind::MessageId,
                    &format!("interleaved-{i}"),
                    t_later,
                )
                .unwrap();
            discord
                .enqueue_outbox(discord_req(&format!("auto-{i}")), t_later)
                .unwrap();
            telegram
                .record_dedup_keys("t1", [10_000 + i as i64], None, t_later)
                .unwrap();
            telegram
                .enqueue_outbox(telegram_req(&format!("auto-{i}")), t_later)
                .unwrap();
        }
        assert!(
            !discord
                .list_outbox("d1")
                .unwrap()
                .iter()
                .any(|e| e.outbox_id == d_recent.outbox_id)
        );
        assert!(
            !telegram
                .list_outbox("t1")
                .unwrap()
                .iter()
                .any(|e| e.outbox_id == t_recent_row.outbox_id)
        );
    }
}
