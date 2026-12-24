//! Declared URL secrets of webhook endpoints: a reference in SQLite, the value in the file secret store.

use super::*;
use crate::gateway::webhooks::WebhookUrlSecret;

fn sql<T>(result: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    result.map_err(|_| GatewayStoreError::Sqlite)
}

/// The secret-store reference of a webhook's URL secret. Read it before the endpoint row goes: the row cascades.
pub(in crate::gateway) fn url_secret_ref(
    conn: &Connection,
    webhook_id: &str,
) -> Result<Option<String>, GatewayStoreError> {
    sql(conn
        .query_row(
            "SELECT secret_ref FROM webhook_url_secrets WHERE webhook_id = ?1",
            params![webhook_id],
            |row| row.get(0),
        )
        .optional())
}

/// Point a webhook's URL secret at new_ref, or drop it, inside the caller's transaction. Returns the reference it
/// replaced, for the caller to remove once the transaction is committed.
pub(in crate::gateway) fn set_url_secret_ref(
    tx: &rusqlite::Transaction<'_>,
    webhook_id: &str,
    new_ref: Option<&str>,
) -> Result<Option<String>, GatewayStoreError> {
    let old = url_secret_ref(tx, webhook_id)?;
    match new_ref {
        Some(new_ref) => sql(tx.execute(
            "INSERT INTO webhook_url_secrets (webhook_id, secret_ref) VALUES (?1, ?2) \
             ON CONFLICT(webhook_id) DO UPDATE SET secret_ref = excluded.secret_ref",
            params![webhook_id, new_ref],
        ))?,
        None => sql(tx.execute(
            "DELETE FROM webhook_url_secrets WHERE webhook_id = ?1",
            params![webhook_id],
        ))?,
    };
    Ok(old)
}

impl GatewayStore {
    /// Write a URL secret to the file secret store and return its reference.
    pub(in crate::gateway) fn create_url_secret(
        &self,
        secret: Option<&WebhookUrlSecret>,
    ) -> Result<Option<String>, GatewayStoreError> {
        secret
            .map(|secret| {
                let secret_ref = format!("webhook-url-{}", uuid::Uuid::new_v4());
                self.secrets
                    .create(&secret_ref, secret.as_bytes())
                    .map_err(|_| GatewayStoreError::Io)?;
                Ok(secret_ref)
            })
            .transpose()
    }

    /// Remove secret files no row refers to any more. A leftover file is harmless, so a failure is not an error.
    pub(in crate::gateway) fn remove_secret_refs(&self, refs: impl IntoIterator<Item = String>) {
        for secret_ref in refs {
            let _ = self.secrets.remove(&secret_ref);
        }
    }

    /// Read a declared URL secret. A reference without its value is an error, never an undeclared secret: the
    /// endpoint then answers a retryable 503 instead of accepting senders without the check.
    pub(in crate::gateway) fn read_url_secret(
        &self,
        secret_ref: Option<String>,
    ) -> Result<Option<WebhookUrlSecret>, GatewayStoreError> {
        const MISSING: GatewayStoreError = GatewayStoreError::CorruptData("missing url secret");
        secret_ref
            .map(|secret_ref| {
                let bytes = self
                    .secrets
                    .get(&secret_ref)
                    .map_err(|_| GatewayStoreError::Io)?
                    .ok_or(MISSING)?;
                let text = std::str::from_utf8(&bytes).map_err(|_| MISSING)?;
                WebhookUrlSecret::new(text).map_err(|_| MISSING)
            })
            .transpose()
    }
}
