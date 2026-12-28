//! Rotating a webhook's secret without losing deliveries: the previous secret stays valid until the grace ends.
//!
//! The endpoint row holds a reference to the previous secret and the last millisecond it is valid. The value stays in
//! the file secret store and is removed with the grace.

use super::*;

/// The longest time a previous secret may stay valid.
pub const MAX_SECRET_GRACE_MS: u64 = 7 * 24 * 3600 * 1000;

const NO_WEBHOOK: GatewayStoreError = GatewayStoreError::CorruptData("no such webhook");

fn sql<T>(result: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    result.map_err(|_| GatewayStoreError::Sqlite)
}

fn end_grace_in(conn: &Connection, webhook_id: &str) -> Result<(), GatewayStoreError> {
    sql(conn.execute(
        "UPDATE webhook_endpoints SET previous_secret_ref = NULL, grace_until_ms = NULL WHERE webhook_id = ?1",
        params![webhook_id],
    ))?;
    Ok(())
}

/// End the grace of an endpoint a save is about to change, unless the save keeps its secret and scheme: a secret set
/// by hand replaces every earlier one at once. Returns the reference it dropped.
pub(super) fn end_grace_unless_kept(
    tx: &rusqlite::Transaction<'_>,
    secrets: &FileSecretStore,
    endpoint: &WebhookEndpoint,
) -> Result<Option<String>, GatewayStoreError> {
    let webhook_id = &endpoint.config.webhook_id;
    let row: Option<(String, String, Option<String>, Option<String>)> = sql(tx
        .query_row(
            "SELECT secret_ref, scheme, auth_mode, previous_secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
            params![webhook_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional())?;
    let Some((secret_ref, scheme, auth_mode, Some(previous))) = row else {
        return Ok(None);
    };
    let same_scheme = scheme == encode_webhook_scheme(endpoint.scheme)
        && auth_mode.as_deref() == encode_webhook_auth_mode(endpoint.scheme, endpoint.sender);
    if same_scheme && holds(secrets, &secret_ref, &endpoint.secret)? {
        return Ok(None);
    }
    end_grace_in(tx, webhook_id)?;
    Ok(Some(previous))
}

fn holds(
    secrets: &FileSecretStore,
    secret_ref: &str,
    secret: &WebhookSecret,
) -> Result<bool, GatewayStoreError> {
    let stored = secrets.get(secret_ref).map_err(|_| GatewayStoreError::Io)?;
    Ok(stored.is_some_and(|bytes| secret.matches(&bytes)))
}

impl GatewayStore {
    /// Make new_secret the webhook's secret and keep the one it replaces valid until grace_until_ms (inclusive, at
    /// most [MAX_SECRET_GRACE_MS] away; a time that has passed ends the old one at once). Works for every scheme: for
    /// a URL-token webhook the secret is its token. Only one previous secret is kept.
    ///
    /// new_secret holds the bytes the scheme signs with, as the endpoint constructors take them. Call this before the
    /// routine that owns the webhook is saved with its new secret: a save with a secret that is not the current one
    /// ends the grace. Returns false, and changes nothing, when new_secret already is the current secret.
    pub fn rotate_with_grace(
        &self,
        webhook_id: &str,
        new_secret: &WebhookSecret,
        grace_until_ms: u64,
        now_ms: u64,
    ) -> Result<bool, GatewayStoreError> {
        let grace_ms = grace_until_ms.saturating_sub(now_ms);
        if grace_ms > MAX_SECRET_GRACE_MS {
            return Err(GatewayStoreError::CorruptData("grace is over 7 days"));
        }
        let grace_until = i64::try_from(grace_until_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let _replacing = self.replace_secrets();
        let new_ref = format!("webhook-{}", uuid::Uuid::new_v4());
        self.secrets
            .create(&new_ref, new_secret.as_bytes())
            .map_err(|_| GatewayStoreError::Io)?;
        let result = (|| {
            let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
            if fenced(&tx, webhook_id)? {
                return Err(GatewayStoreError::TransferFenced);
            }
            let (current, previous): (String, Option<String>) = sql(tx
                .query_row(
                    "SELECT secret_ref, previous_secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                    params![webhook_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional())?
            .ok_or(NO_WEBHOOK)?;
            if holds(&self.secrets, &current, new_secret)? {
                return Ok((false, [Some(new_ref.clone()), None]));
            }
            let kept = (grace_ms > 0).then_some((&current, grace_until));
            sql(tx.execute(
                "UPDATE webhook_endpoints SET secret_ref = ?2, previous_secret_ref = ?3, grace_until_ms = ?4 \
                 WHERE webhook_id = ?1",
                params![webhook_id, new_ref, kept.map(|k| k.0), kept.map(|k| k.1)],
            ))?;
            sql(tx.commit())?;
            let ended = kept.is_none().then_some(current);
            Ok((true, [previous, ended]))
        })();
        match result {
            Ok((rotated, unused)) => {
                self.remove_secret_refs(unused.into_iter().flatten());
                tighten_sqlite_files_best_effort(&self.path);
                Ok(rotated)
            }
            Err(err) => {
                self.remove_secret_refs([new_ref]);
                Err(err)
            }
        }
    }

    /// End a webhook's grace now. Returns whether a previous secret was still kept.
    pub fn end_grace(&self, webhook_id: &str) -> Result<bool, GatewayStoreError> {
        let _replacing = self.replace_secrets();
        Ok(self.end_graces(Some(webhook_id), i64::MAX)? > 0)
    }

    /// Drop every previous secret whose grace is over, with its file. The gateway does this when it opens and when it
    /// meets an expired one; a webhook under a transfer fence is left alone. Returns how many it dropped.
    pub fn clear_expired_grace(&self, now_ms: u64) -> Result<usize, GatewayStoreError> {
        let now = i64::try_from(now_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let _replacing = self.replace_secrets();
        self.end_graces(None, now)
    }

    fn end_graces(
        &self,
        webhook_id: Option<&str>,
        before_ms: i64,
    ) -> Result<usize, GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(webhook_id) = webhook_id
            && fenced(&conn, webhook_id)?
        {
            return Err(GatewayStoreError::TransferFenced);
        }
        let over = {
            let mut stmt = sql(conn.prepare(
                "SELECT webhook_id, previous_secret_ref FROM webhook_endpoints \
                 WHERE previous_secret_ref IS NOT NULL AND grace_until_ms < ?1 AND (?2 IS NULL OR webhook_id = ?2) \
                 AND webhook_id NOT IN (SELECT webhook_id FROM webhook_transfer_fences)",
            ))?;
            let rows = sql(stmt.query_map(params![before_ms, webhook_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }))?;
            sql(rows.collect::<Result<Vec<_>, _>>())?
        };
        if over.is_empty() {
            return Ok(0);
        }
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        for (webhook_id, _) in &over {
            end_grace_in(&tx, webhook_id)?;
        }
        sql(tx.commit())?;
        drop(conn);
        let ended = over.len();
        self.remove_secret_refs(over.into_iter().map(|(_, secret_ref)| secret_ref));
        tighten_sqlite_files_best_effort(&self.path);
        Ok(ended)
    }
}
