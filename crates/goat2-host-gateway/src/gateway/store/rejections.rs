//! The refused requests of each registered webhook, newest kept: what an owner reads when a sender's deliveries do not
//! arrive. Only a registered webhook has rows, so requests to made-up addresses never grow the table.

use std::collections::BTreeMap;

use serde::Serialize;

use super::*;

/// Refused requests kept per webhook.
pub const MAX_REJECTIONS_PER_WEBHOOK: usize = 50;

/// One refused request. Header values that may hold a credential or an address are already redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookIngressRejection {
    /// Rises with every row. A new record's id is set by the store.
    pub id: i64,
    pub webhook_id: String,
    pub received_at_ms: u64,
    pub http_status: u16,
    pub verdict: String,
    pub method: String,
    pub content_type: Option<String>,
    pub body_bytes: u64,
    pub redacted_headers: BTreeMap<String, String>,
    pub reason: String,
}

fn sql<T>(result: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    result.map_err(|_| GatewayStoreError::Sqlite)
}

impl GatewayStore {
    /// Keep one refused request and drop the webhook's oldest ones over [MAX_REJECTIONS_PER_WEBHOOK]. Returns false,
    /// and stores nothing, for a webhook that is not registered.
    pub(in crate::gateway) fn record_ingress_rejection(
        &self,
        rejection: &WebhookIngressRejection,
    ) -> Result<bool, GatewayStoreError> {
        const OVERFLOW: GatewayStoreError = GatewayStoreError::CorruptData("rejection overflow");
        let received = i64::try_from(rejection.received_at_ms).map_err(|_| OVERFLOW)?;
        let body_bytes = i64::try_from(rejection.body_bytes).unwrap_or(i64::MAX);
        let headers = serde_json::to_string(&rejection.redacted_headers).map_err(|_| OVERFLOW)?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let added = sql(tx.execute(
            "INSERT INTO webhook_ingress_rejections \
             (webhook_id, received_at_ms, http_status, verdict, method, content_type, body_bytes, redacted_headers, reason) \
             SELECT webhook_id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM webhook_endpoints WHERE webhook_id = ?1",
            params![
                rejection.webhook_id,
                received,
                rejection.http_status,
                rejection.verdict,
                rejection.method,
                rejection.content_type,
                body_bytes,
                headers,
                rejection.reason,
            ],
        ))?;
        if added == 0 {
            return Ok(false);
        }
        sql(tx.execute(
            "DELETE FROM webhook_ingress_rejections WHERE webhook_id = ?1 AND id NOT IN \
             (SELECT id FROM webhook_ingress_rejections WHERE webhook_id = ?1 ORDER BY id DESC LIMIT ?2)",
            params![rejection.webhook_id, MAX_REJECTIONS_PER_WEBHOOK as i64],
        ))?;
        sql(tx.commit())?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(true)
    }

    /// The latest refused requests of a webhook, newest first.
    pub fn list_ingress_rejections(
        &self,
        webhook_id: &str,
        limit: usize,
    ) -> Result<Vec<WebhookIngressRejection>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = sql(conn.prepare(
            "SELECT id, webhook_id, received_at_ms, http_status, verdict, method, content_type, body_bytes, \
             redacted_headers, reason FROM webhook_ingress_rejections WHERE webhook_id = ?1 ORDER BY id DESC LIMIT ?2",
        ))?;
        let limit = limit.min(MAX_REJECTIONS_PER_WEBHOOK) as i64;
        let rows = sql(stmt.query_map(params![webhook_id, limit], |r| {
            Ok(WebhookIngressRejection {
                id: r.get(0)?,
                webhook_id: r.get(1)?,
                received_at_ms: r.get::<_, i64>(2)?.max(0) as u64,
                http_status: r.get(3)?,
                verdict: r.get(4)?,
                method: r.get(5)?,
                content_type: r.get(6)?,
                body_bytes: r.get::<_, i64>(7)?.max(0) as u64,
                redacted_headers: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
                reason: r.get(9)?,
            })
        }))?;
        sql(rows.collect())
    }
}
