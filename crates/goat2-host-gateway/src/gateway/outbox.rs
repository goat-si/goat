//! Durable bounded webhook outbox.

use super::store::{GatewayStore, GatewayStoreError, tighten_sqlite_files_best_effort};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{collections::BTreeMap, fmt};

/// A verified delivery waiting for durable scheduler admission.
#[derive(Clone)]
pub struct PendingWebhook {
    pub delivery_id: String,
    pub webhook_id: String,
    pub body: Vec<u8>,
    pub headers: BTreeMap<String, String>,
    pub path: String,
    pub query: String,
    pub received_at_ms: u64,
}

impl fmt::Debug for PendingWebhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingWebhook")
            .field("delivery_id", &self.delivery_id)
            .field("webhook_id", &self.webhook_id)
            .field("body_len", &self.body.len())
            .field("received_at_ms", &self.received_at_ms)
            .finish()
    }
}

pub const MAX_PENDING_WEBHOOKS: i64 = 4096;
/// Bound pending payload disk use independently of the per-delivery size limit.
pub const MAX_PENDING_WEBHOOK_BYTES: i64 = 64 * 1024 * 1024;

impl GatewayStore {
    /// Read pending deliveries in stable arrival order for the host consumer.
    pub fn pending_webhooks(&self, limit: usize) -> Result<Vec<PendingWebhook>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        // A webhook fenced by an Auto-Hub transfer is skipped, except rows the consumer already started (claimed):
        // those keep their retries here and the transfer waits for them. Unstarted rows belong to the transfer.
        let mut stmt = conn.prepare("SELECT delivery_id, webhook_id, body, received_at_ms, headers_json, request_path, request_query FROM webhook_outbox WHERE claimed = 1 OR webhook_id NOT IN (SELECT webhook_id FROM webhook_transfer_fences) ORDER BY received_at_ms, delivery_id LIMIT ?1").map_err(|_| GatewayStoreError::Sqlite)?;
        let limit = i64::try_from(limit.min(MAX_PENDING_WEBHOOKS as usize))
            .map_err(|_| GatewayStoreError::CorruptData("limit overflow"))?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut pending = Vec::new();
        for row in rows {
            let (delivery_id, webhook_id, body, received, headers_json, path, query) =
                row.map_err(|_| GatewayStoreError::Sqlite)?;
            pending.push(PendingWebhook {
                delivery_id,
                webhook_id,
                body,
                headers: serde_json::from_str(&headers_json)
                    .map_err(|_| GatewayStoreError::CorruptData("invalid headers"))?,
                path,
                query,
                received_at_ms: u64::try_from(received)
                    .map_err(|_| GatewayStoreError::CorruptData("invalid timestamp"))?,
            });
        }
        Ok(pending)
    }

    /// Claim one outbox row before admitting it (one transaction). A row nobody started is refused (`false`) while
    /// an Auto-Hub transfer fences its webhook, so a batch the consumer read before the fence can not start it; a
    /// row already claimed stays claimable for its retries. A missing row is `false`.
    pub fn claim_webhook(&self, delivery_id: &str) -> Result<bool, GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT webhook_id, claimed FROM webhook_outbox WHERE delivery_id = ?1",
                params![delivery_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let Some((webhook_id, claimed)) = row else {
            return Ok(false);
        };
        if claimed == 0 {
            if super::store::fenced(&tx, &webhook_id)? {
                return Ok(false);
            }
            tx.execute(
                "UPDATE webhook_outbox SET claimed = 1 WHERE delivery_id = ?1",
                params![delivery_id],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        Ok(true)
    }

    /// Rows of `webhook_id` the consumer has started and not completed: a source transfer exports only at 0.
    pub fn claimed_webhook_rows(&self, webhook_id: &str) -> Result<usize, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM webhook_outbox WHERE webhook_id = ?1 AND claimed = 1",
                params![webhook_id],
                |r| r.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        Ok(usize::try_from(n).unwrap_or(usize::MAX))
    }

    /// Whether this delivery was verified by a signature scheme at ingress (recorded with the
    /// delivery, so a later change to the endpoint cannot change it). Unknown: false.
    pub fn delivery_signature_verified(
        &self,
        delivery_id: &str,
    ) -> Result<bool, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        match conn.query_row(
            "SELECT verified FROM webhook_signature_proofs WHERE delivery_id = ?1",
            params![delivery_id],
            |r| r.get::<_, bool>(0),
        ) {
            Ok(verified) => Ok(verified),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(_) => Err(GatewayStoreError::Sqlite),
        }
    }

    /// Remove an outbox row after the scheduler has durably recorded its outcome.
    pub fn complete_webhook(&self, delivery_id: &str) -> Result<(), GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute(
            "DELETE FROM webhook_outbox WHERE delivery_id = ?1",
            params![delivery_id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        conn.execute(
            "DELETE FROM webhook_signature_proofs WHERE delivery_id = ?1",
            params![delivery_id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Atomically claim replay keys and persist the delivery. Duplicate claims return false. Every key gets the
    /// same expiry; this goes through the one guarded enqueue path (transfer fence, outbox caps). No signature
    /// verified these deliveries (owner tests, replays, the CLI), so they carry no signature proof.
    pub fn enqueue_webhook(
        &self,
        delivery: &PendingWebhook,
        keys: &[String],
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<bool, GatewayStoreError> {
        let keys: Vec<(String, u64)> = keys.iter().map(|k| (k.clone(), expires_at_ms)).collect();
        self.enqueue_webhook_with_replay_expirations(delivery, &keys, now_ms, false, None)
    }
}
