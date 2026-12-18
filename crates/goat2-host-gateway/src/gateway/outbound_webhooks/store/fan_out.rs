//! Event fan-out with per-subscription payload modes (B-07 v3). A subscription's
//! [PayloadMode] lives in `outbound_webhook_payload_modes` (absent means [PayloadMode::Full]),
//! deleted with its subscription.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::super::{OutboundEventKind, PayloadMode};
use super::{
    MAX_QUEUED_DELIVERIES, OutboundWebhookStore, decode_events, sql_timestamp,
    tighten_sqlite_files_best_effort,
};
use crate::gateway::store::GatewayStoreError;

pub(super) fn init_schema(conn: &Connection) -> Result<(), GatewayStoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS outbound_webhook_payload_modes (
            subscription_id TEXT PRIMARY KEY
                REFERENCES outbound_webhook_subscriptions(id) ON DELETE CASCADE,
            mode TEXT NOT NULL
        );",
    )
    .map_err(|_| GatewayStoreError::Sqlite)
}

impl OutboundWebhookStore {
    /// Sets a subscription's payload mode; false when no such subscription exists.
    pub fn set_payload_mode(&self, id: &str, mode: PayloadMode) -> Result<bool, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM outbound_webhook_subscriptions WHERE id = ?1)",
                params![id],
                |row| row.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if !exists {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO outbound_webhook_payload_modes (subscription_id, mode) VALUES (?1, ?2)
             ON CONFLICT(subscription_id) DO UPDATE SET mode = excluded.mode",
            params![id, mode.as_str()],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(true)
    }

    /// A subscription's payload mode ([PayloadMode::Full] when none was set).
    pub fn payload_mode(&self, id: &str) -> Result<PayloadMode, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mode: Option<String> = conn
            .query_row(
                "SELECT mode FROM outbound_webhook_payload_modes WHERE subscription_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?;
        match mode {
            None => Ok(PayloadMode::Full),
            Some(mode) => PayloadMode::parse(&mode)
                .ok_or(GatewayStoreError::CorruptData("invalid payload mode")),
        }
    }

    /// Fans an event out with one body for every subscriber (see [Self::enqueue_event_bodies]).
    pub fn enqueue_event(
        &self,
        event_id: &str,
        kind: OutboundEventKind,
        body: &[u8],
        now_ms: u64,
    ) -> Result<usize, GatewayStoreError> {
        self.enqueue_event_bodies(event_id, kind, body, body, now_ms)
    }

    /// Fans an event out: one pending delivery (due at `now_ms`) per enabled subscription whose
    /// events include `kind`, carrying `generic` for [PayloadMode::SafeGeneric] subscriptions
    /// and `full` otherwise; a (subscription, event id) pair is inserted at most once. Returns
    /// how many were inserted. Refuses an event whose fan-out would take the pending and
    /// in-flight rows past [MAX_QUEUED_DELIVERIES].
    pub fn enqueue_event_bodies(
        &self,
        event_id: &str,
        kind: OutboundEventKind,
        full: &[u8],
        generic: &[u8],
        now_ms: u64,
    ) -> Result<usize, GatewayStoreError> {
        let now = sql_timestamp(now_ms)?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let queued: i64 = tx
            .query_row(
                "SELECT count(*) FROM outbound_webhook_deliveries WHERE status IN ('pending', 'in_flight')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let subscriptions = {
            let mut stmt = tx
                .prepare(
                    "SELECT s.id, s.events_json, m.mode FROM outbound_webhook_subscriptions s
                     LEFT JOIN outbound_webhook_payload_modes m ON m.subscription_id = s.id
                     WHERE s.enabled = 1",
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(|_| GatewayStoreError::Sqlite)?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|_| GatewayStoreError::Sqlite)?
        };
        let mut matching = Vec::new();
        for (subscription_id, events_json, mode) in subscriptions {
            if !decode_events(&events_json)?.contains(&kind) {
                continue;
            }
            // An unreadable mode never falls back to the full payload.
            let mode = match mode {
                None => PayloadMode::Full,
                Some(mode) => PayloadMode::parse(&mode)
                    .ok_or(GatewayStoreError::CorruptData("invalid payload mode"))?,
            };
            matching.push((subscription_id, mode));
        }
        let incoming = i64::try_from(matching.len())
            .map_err(|_| GatewayStoreError::CorruptData("subscription count overflow"))?;
        if incoming > 0 && queued.saturating_add(incoming) > MAX_QUEUED_DELIVERIES {
            return Err(GatewayStoreError::CorruptData(
                "outbound webhook queue capacity reached",
            ));
        }
        let mut inserted = 0usize;
        for (subscription_id, mode) in matching {
            let body = match mode {
                PayloadMode::Full => full,
                PayloadMode::SafeGeneric => generic,
            };
            inserted += tx
                .execute(
                    "INSERT OR IGNORE INTO outbound_webhook_deliveries (
                        id, subscription_id, event_id, event_kind, body, status, attempts,
                        next_attempt_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, ?6, ?6, ?6)",
                    params![
                        format!("odl_{}", uuid::Uuid::new_v4().simple()),
                        subscription_id,
                        event_id,
                        kind.as_str(),
                        body,
                        now,
                    ],
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(inserted)
    }
}
