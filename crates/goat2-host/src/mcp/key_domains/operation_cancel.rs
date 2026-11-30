//! Durable, caller-scoped cancel request fingerprints. Repeats observe current state.
use crate::mcp::keys::{KEY_LIFETIME_MS, KeyDomain, KeyStore};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(in crate::mcp) static DOMAIN: CancelDomain = CancelDomain;
pub(in crate::mcp) struct CancelDomain;

impl KeyDomain for CancelDomain {
    fn schema(&self) -> &'static str {
        "CREATE TABLE IF NOT EXISTS operation_cancel (
            domain_key TEXT PRIMARY KEY, args_digest TEXT NOT NULL,
            state TEXT NOT NULL, boot TEXT NOT NULL, expires_at INTEGER NOT NULL
        )"
    }
    fn prune(&self, db: &Connection, now: i64) -> rusqlite::Result<usize> {
        db.execute(
            "DELETE FROM operation_cancel WHERE state = 'completed' AND expires_at <= ?1",
            params![now],
        )
    }
    fn name(&self) -> &'static str {
        "operation"
    }
}

/// Bind a normalized request before invoking any cooperative cancel. No result is cached.
pub(in crate::mcp) fn admit(
    store: &KeyStore,
    caller: &str,
    key: &str,
    args: &Value,
    now: i64,
) -> rusqlite::Result<bool> {
    let domain_key = store.digest(&json!([caller, "operation.cancel", key]));
    let args_digest = store.digest(args);
    store.with_db(|db| {
        let tx = db.transaction()?;
        DOMAIN.prune(&tx, now)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT args_digest FROM operation_cancel WHERE domain_key = ?1",
                params![domain_key],
                |row| row.get(0),
            )
            .optional()?;
        let matches = match old {
            Some(old) => old == args_digest,
            None => {
                tx.execute(
                    "INSERT INTO operation_cancel VALUES (?1, ?2, 'completed', ?3, ?4)",
                    params![domain_key, args_digest, store.boot(), now + KEY_LIFETIME_MS],
                )?;
                true
            }
        };
        tx.commit()?;
        Ok(matches)
    })
}
