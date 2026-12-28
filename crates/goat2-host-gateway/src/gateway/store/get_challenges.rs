//! The verify token of a webhook that answers GET address checks (hub.mode=subscribe): a reference in SQLite, the value
//! in the file secret store. A webhook without one answers no GET.

use super::*;

fn sql<T>(result: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    result.map_err(|_| GatewayStoreError::Sqlite)
}

fn token_ref(conn: &Connection, webhook_id: &str) -> Result<Option<String>, GatewayStoreError> {
    sql(conn
        .query_row(
            "SELECT token_ref FROM webhook_get_challenges WHERE webhook_id = ?1",
            params![webhook_id],
            |row| row.get(0),
        )
        .optional())
}

/// Every secret file an endpoint owns besides its signing and URL secret: its previous secret and its verify token.
/// Read them before the endpoint row goes, for the caller to remove once it is gone.
pub(in crate::gateway) fn side_secret_refs(
    conn: &Connection,
    webhook_id: &str,
) -> Result<Vec<String>, GatewayStoreError> {
    let previous: Option<Option<String>> = sql(conn
        .query_row(
            "SELECT previous_secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
            params![webhook_id],
            |row| row.get(0),
        )
        .optional())?;
    Ok(previous
        .flatten()
        .into_iter()
        .chain(token_ref(conn, webhook_id)?)
        .collect())
}

impl GatewayStore {
    /// Let a webhook answer GET address checks that carry this verify token (16 to 256 bytes), or with None stop it.
    pub fn set_get_challenge_token(
        &self,
        webhook_id: &str,
        token: Option<&WebhookSecret>,
    ) -> Result<(), GatewayStoreError> {
        if token.is_some_and(|t| !(16..=256).contains(&t.as_bytes().len())) {
            return Err(GatewayStoreError::CorruptData(
                "a verify token has 16 to 256 bytes",
            ));
        }
        let _replacing = self.replace_secrets();
        let new_ref = token
            .map(|token| {
                let new_ref = format!("webhook-verify-{}", uuid::Uuid::new_v4());
                self.secrets
                    .create(&new_ref, token.as_bytes())
                    .map_err(|_| GatewayStoreError::Io)?;
                Ok(new_ref)
            })
            .transpose()?;
        let result = (|| {
            let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
            if fenced(&tx, webhook_id)? {
                return Err(GatewayStoreError::TransferFenced);
            }
            let old = token_ref(&tx, webhook_id)?;
            sql(tx.execute(
                "DELETE FROM webhook_get_challenges WHERE webhook_id = ?1",
                params![webhook_id],
            ))?;
            if let Some(new_ref) = &new_ref {
                let added = sql(tx.execute(
                    "INSERT INTO webhook_get_challenges (webhook_id, token_ref) \
                     SELECT webhook_id, ?2 FROM webhook_endpoints WHERE webhook_id = ?1",
                    params![webhook_id, new_ref],
                ))?;
                if added == 0 {
                    return Err(GatewayStoreError::CorruptData("no such webhook"));
                }
            }
            sql(tx.commit())?;
            Ok(old)
        })();
        match result {
            Ok(old) => {
                self.remove_secret_refs(old);
                tighten_sqlite_files_best_effort(&self.path);
                Ok(())
            }
            Err(err) => {
                self.remove_secret_refs(new_ref);
                Err(err)
            }
        }
    }

    /// The verify token of a webhook that answers GET address checks.
    pub fn get_challenge_token(
        &self,
        webhook_id: &str,
    ) -> Result<Option<WebhookSecret>, GatewayStoreError> {
        const MISSING: GatewayStoreError = GatewayStoreError::CorruptData("missing verify token");
        let token_ref = {
            let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            token_ref(&conn, webhook_id)?
        };
        token_ref
            .map(|token_ref| {
                let bytes = self
                    .secrets
                    .get(&token_ref)
                    .map_err(|_| GatewayStoreError::Io)?
                    .ok_or(MISSING)?;
                WebhookSecret::new(bytes).map_err(|_| MISSING)
            })
            .transpose()
    }
}
