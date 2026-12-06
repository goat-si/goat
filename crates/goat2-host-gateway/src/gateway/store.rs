//! Hardened `0o600` SQLite persistence for guest share links, webhook endpoints, and replay nonces.
//!
//! All database files and WAL/SHM sidecars are restricted to owner-only (`0o600`) on Unix, and
//! symlinks at the database or sidecar paths are refused fail-closed.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{
    GuestShareRecord, GuestShareScope, GuestShareStatus, ThreadId, WebhookIngressConfig,
    WebhookSignatureEncoding,
};
use rusqlite::OptionalExtension;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

use super::webhooks::{WebhookAuthScheme, WebhookEndpoint, WebhookSecret};
use crate::secrets::store::{FileSecretStore, SecretStore};

/// Value-free storage error for gateway SQLite persistence (never echoes secrets or row contents).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GatewayStoreError {
    #[error("invalid gateway database path: {0}")]
    InvalidPath(&'static str),
    #[error("gateway database I/O failed")]
    Io,
    #[error("gateway database operation failed")]
    Sqlite,
    #[error("corrupt gateway database row: {0}")]
    CorruptData(&'static str),
}

impl GatewayStoreError {
    /// Stable low-cardinality kind tag for wrapping in higher-level value-free errors.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::InvalidPath(_) => "invalid_path",
            Self::Io => "io_error",
            Self::Sqlite => "sqlite_error",
            Self::CorruptData(_) => "corrupt_data",
        }
    }
}

/// Upper bound on SQLite WAL file size after checkpoints (64 MiB, matching `thread-store`).
pub const GATEWAY_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
const SQLITE_BUSY_TIMEOUT_MS: i64 = 5000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const GATEWAY_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;

/// Thread-safe, `0o600`-hardened SQLite store shared by gateway services.
pub struct GatewayStore {
    pub(super) conn: Mutex<Connection>,
    pub(super) path: PathBuf,
    secrets: FileSecretStore,
    writes_since_maintenance: AtomicU64,
}

pub use super::outbox::{MAX_PENDING_WEBHOOK_BYTES, MAX_PENDING_WEBHOOKS, PendingWebhook};

impl fmt::Debug for GatewayStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GatewayStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl GatewayStore {
    /// Open or create a hardened SQLite gateway database at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, GatewayStoreError> {
        let path = path.as_ref().to_path_buf();
        let secrets = FileSecretStore::open(sidecar_path(&path, "-secrets"))
            .map_err(|_| GatewayStoreError::Io)?;
        Self::open_with_secrets(path, secrets)
    }

    pub fn open_with_secrets(
        path: impl AsRef<Path>,
        secrets: FileSecretStore,
    ) -> Result<Self, GatewayStoreError> {
        let path = path.as_ref().to_path_buf();
        let conn = open_hardened_sqlite(&path)?;
        init_schema(&conn).map_err(|_| GatewayStoreError::Sqlite)?;
        migrate_webhook_secrets(&conn, &secrets)?;
        for (name, default) in [
            ("headers_json", "'{}'"),
            ("request_path", "''"),
            ("request_query", "''"),
        ] {
            let mut stmt = conn
                .prepare("PRAGMA table_info(webhook_outbox)")
                .map_err(|_| GatewayStoreError::Sqlite)?;
            let columns = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|_| GatewayStoreError::Sqlite)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| GatewayStoreError::Sqlite)?;
            drop(stmt);
            if !columns.iter().any(|c| c == name) {
                conn.execute_batch(&format!(
                    "ALTER TABLE webhook_outbox ADD COLUMN {name} TEXT NOT NULL DEFAULT {default}"
                ))
                .map_err(|_| GatewayStoreError::Sqlite)?;
            }
        }
        harden_sqlite_files(&path)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
            secrets,
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    /// Best-effort SQLite hygiene on `gateway.sqlite`: bounded `incremental_vacuum` +
    /// non-blocking `wal_checkpoint(PASSIVE)` (with non-blocking `TRUNCATE` when safe),
    /// preserving `0o600` sidecar permissions.
    pub fn maintain(&self, truncate: bool) {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        maintain_sqlite_locked(&conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
    }

    pub(super) fn maybe_maintain_locked(&self, conn: &Connection) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= GATEWAY_MAINTENANCE_WRITE_INTERVAL {
            maintain_sqlite_locked(conn, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    /// Borrow the underlying database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load all persisted guest share records.
    pub fn load_guest_shares(
        &self,
    ) -> Result<HashMap<String, GuestShareRecord>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT share_id, thread_id, scope, snapshot_seq, status, \
                 created_at_ms, expires_at_ms, revoked_at_ms, redacted, label \
                 FROM guest_shares",
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;

        let rows = stmt
            .query_map([], |row| {
                let share_id: String = row.get(0)?;
                let thread_id: String = row.get(1)?;
                let scope_raw: String = row.get(2)?;
                let snapshot_seq_raw: Option<i64> = row.get(3)?;
                let status_raw: String = row.get(4)?;
                let created_at_raw: i64 = row.get(5)?;
                let expires_at_raw: i64 = row.get(6)?;
                let revoked_at_raw: Option<i64> = row.get(7)?;
                let redacted_raw: i64 = row.get(8)?;
                let label: Option<String> = row.get(9)?;
                Ok((
                    share_id,
                    thread_id,
                    scope_raw,
                    snapshot_seq_raw,
                    status_raw,
                    created_at_raw,
                    expires_at_raw,
                    revoked_at_raw,
                    redacted_raw,
                    label,
                ))
            })
            .map_err(|_| GatewayStoreError::Sqlite)?;

        let mut out = HashMap::new();
        for row in rows {
            let (
                share_id,
                thread_id,
                scope_raw,
                snapshot_seq_raw,
                status_raw,
                created_at_raw,
                expires_at_raw,
                revoked_at_raw,
                redacted_raw,
                label,
            ) = row.map_err(|_| GatewayStoreError::Sqlite)?;

            let scope = decode_share_scope(&scope_raw)?;
            let status = decode_share_status(&status_raw)?;
            let snapshot_seq = match snapshot_seq_raw {
                Some(v) => Some(
                    u64::try_from(v)
                        .map_err(|_| GatewayStoreError::CorruptData("invalid snapshot_seq"))?,
                ),
                None => None,
            };
            let created_at_ms = u64::try_from(created_at_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid created_at_ms"))?;
            let expires_at_ms = u64::try_from(expires_at_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid expires_at_ms"))?;
            let revoked_at_ms = match revoked_at_raw {
                Some(v) => Some(
                    u64::try_from(v)
                        .map_err(|_| GatewayStoreError::CorruptData("invalid revoked_at_ms"))?,
                ),
                None => None,
            };

            let record = GuestShareRecord {
                share_id: share_id.clone(),
                thread_id: ThreadId::from(thread_id),
                scope,
                snapshot_seq,
                status,
                created_at_ms,
                expires_at_ms,
                revoked_at_ms,
                redacted: redacted_raw != 0,
                label,
            };
            out.insert(share_id, record);
        }
        Ok(out)
    }

    /// Persist a new or updated guest share record, optionally pruning expired shares and evicting
    /// specific share IDs atomically in one transaction.
    pub fn persist_guest_share_issue(
        &self,
        record: &GuestShareRecord,
        prune_before_ms: u64,
        evict_ids: &[String],
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;

        let prune_i64 = i64::try_from(prune_before_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        tx.execute(
            "DELETE FROM guest_shares WHERE expires_at_ms <= ?1",
            params![prune_i64],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;

        for id in evict_ids {
            tx.execute("DELETE FROM guest_shares WHERE share_id = ?1", params![id])
                .map_err(|_| GatewayStoreError::Sqlite)?;
        }

        upsert_guest_share_in_tx(&tx, record)?;
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Persist an updated guest share record (e.g. revocation).
    pub fn upsert_guest_share(&self, record: &GuestShareRecord) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        upsert_guest_share_in_tx(&tx, record)?;
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Persist bulk revocation for all active unexpired shares of `thread_id`.
    pub fn revoke_guest_shares_for_thread(
        &self,
        thread_id: &str,
        now_ms: u64,
    ) -> Result<(), GatewayStoreError> {
        let now_i64 = i64::try_from(now_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute(
            "UPDATE guest_shares SET status = 'revoked', revoked_at_ms = ?1 \
             WHERE thread_id = ?2 AND status = 'active' AND expires_at_ms > ?1",
            params![now_i64, thread_id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Load all persisted webhook endpoints.
    pub fn load_webhook_endpoints(&self) -> Result<Vec<WebhookEndpoint>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT webhook_id, scheme, signature_header, timestamp_header, signature_prefix, \
                 encoding, replay_window_secs, max_payload_bytes, rate_limit_per_minute, held, \
                 timestamp_in_signed_payload, secret_ref \
                 FROM webhook_endpoints",
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;

        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, String>(11)?,
                ))
            })
            .map_err(|_| GatewayStoreError::Sqlite)?;

        let mut out = Vec::new();
        for row in rows {
            let (
                webhook_id,
                scheme_raw,
                signature_header,
                timestamp_header,
                signature_prefix,
                encoding_raw,
                replay_window_raw,
                max_payload_raw,
                rate_limit_raw,
                held_raw,
                ts_signed_raw,
                secret_ref,
            ) = row.map_err(|_| GatewayStoreError::Sqlite)?;

            let scheme = decode_webhook_scheme(&scheme_raw)?;
            let encoding = decode_signature_encoding(&encoding_raw)?;
            let replay_window_secs = u32::try_from(replay_window_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid replay_window_secs"))?;
            let max_payload_bytes = u32::try_from(max_payload_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid max_payload_bytes"))?;
            let rate_limit_per_minute = u32::try_from(rate_limit_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid rate_limit_per_minute"))?;
            let secret_bytes = self
                .secrets
                .get(&secret_ref)
                .map_err(|_| GatewayStoreError::Io)?
                .ok_or(GatewayStoreError::CorruptData("missing webhook secret"))?;
            let secret = WebhookSecret::new(secret_bytes)
                .map_err(|_| GatewayStoreError::CorruptData("empty webhook secret"))?;

            let config = WebhookIngressConfig {
                webhook_id,
                signature_header,
                timestamp_header,
                signature_prefix,
                encoding,
                replay_window_secs,
                max_payload_bytes,
                rate_limit_per_minute,
                held: held_raw != 0,
            };
            out.push(WebhookEndpoint {
                config,
                secret,
                timestamp_in_signed_payload: ts_signed_raw != 0,
                scheme,
            });
        }
        Ok(out)
    }

    /// Persist a webhook endpoint (inserting or updating configuration, scheme, and secret).
    pub fn upsert_webhook_endpoint(
        &self,
        endpoint: &WebhookEndpoint,
    ) -> Result<(), GatewayStoreError> {
        let cfg = &endpoint.config;
        let secret_ref = format!("webhook-{}", uuid::Uuid::new_v4());
        self.secrets
            .create(&secret_ref, endpoint.secret.as_bytes())
            .map_err(|_| GatewayStoreError::Io)?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let old_ref: Option<String> = conn
            .query_row(
                "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                params![cfg.webhook_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let result = conn
            .execute(
                "INSERT INTO webhook_endpoints ( \
                webhook_id, scheme, signature_header, timestamp_header, signature_prefix, \
                encoding, replay_window_secs, max_payload_bytes, rate_limit_per_minute, held, \
                timestamp_in_signed_payload, secret, secret_ref \
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, X'', ?12) \
             ON CONFLICT(webhook_id) DO UPDATE SET \
                scheme = excluded.scheme, \
                signature_header = excluded.signature_header, \
                timestamp_header = excluded.timestamp_header, \
                signature_prefix = excluded.signature_prefix, \
                encoding = excluded.encoding, \
                replay_window_secs = excluded.replay_window_secs, \
                max_payload_bytes = excluded.max_payload_bytes, \
                rate_limit_per_minute = excluded.rate_limit_per_minute, \
                held = excluded.held, \
                timestamp_in_signed_payload = excluded.timestamp_in_signed_payload, \
                secret = excluded.secret, secret_ref = excluded.secret_ref",
                params![
                    cfg.webhook_id,
                    encode_webhook_scheme(endpoint.scheme),
                    cfg.signature_header,
                    cfg.timestamp_header,
                    cfg.signature_prefix,
                    encode_signature_encoding(cfg.encoding),
                    i64::from(cfg.replay_window_secs),
                    i64::from(cfg.max_payload_bytes),
                    i64::from(cfg.rate_limit_per_minute),
                    i64::from(cfg.held),
                    i64::from(endpoint.timestamp_in_signed_payload),
                    secret_ref,
                ],
            )
            .map_err(|_| GatewayStoreError::Sqlite);
        drop(conn);
        if let Err(err) = result {
            let _ = self.secrets.remove(&secret_ref);
            return Err(err);
        }
        if let Some(old_ref) = old_ref {
            let _ = self.secrets.remove(&old_ref);
        }
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Persist an updated `held` flag for an existing webhook endpoint.
    pub fn update_webhook_held(
        &self,
        webhook_id: &str,
        held: bool,
    ) -> Result<(), GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute(
            "UPDATE webhook_endpoints SET held = ?1 WHERE webhook_id = ?2",
            params![i64::from(held), webhook_id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Delete a webhook endpoint and its cascaded replay nonces.
    pub fn delete_webhook_endpoint(&self, webhook_id: &str) -> Result<(), GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let old_ref: Option<String> = conn
            .query_row(
                "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                params![webhook_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?;
        conn.execute(
            "DELETE FROM webhook_endpoints WHERE webhook_id = ?1",
            params![webhook_id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        if let Some(old_ref) = old_ref {
            let _ = self.secrets.remove(&old_ref);
        }
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Prune expired replay nonces (`expires_at_ms <= now_ms`) and return all live nonces ordered
    /// monotonically by `(expires_at_ms ASC, replay_key ASC)`.
    pub fn load_live_replay_nonces(
        &self,
        now_ms: u64,
    ) -> Result<Vec<(String, String, u64)>, GatewayStoreError> {
        let now_i64 = i64::try_from(now_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        tx.execute(
            "DELETE FROM webhook_replay_nonces WHERE expires_at_ms <= ?1",
            params![now_i64],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;

        let mut out = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT webhook_id, replay_key, expires_at_ms \
                     FROM webhook_replay_nonces \
                     WHERE expires_at_ms > ?1 \
                     ORDER BY expires_at_ms ASC, replay_key ASC",
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
            let rows = stmt
                .query_map(params![now_i64], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .map_err(|_| GatewayStoreError::Sqlite)?;
            for row in rows {
                let (webhook_id, key, exp_raw) = row.map_err(|_| GatewayStoreError::Sqlite)?;
                let exp_ms = u64::try_from(exp_raw)
                    .map_err(|_| GatewayStoreError::CorruptData("invalid replay expires_at_ms"))?;
                out.push((webhook_id, key, exp_ms));
            }
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(out)
    }

    /// Atomically prune expired replay nonces for `webhook_id` and record newly accepted replay keys.
    pub fn record_replay_nonces(
        &self,
        webhook_id: &str,
        keys: &[String],
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<(), GatewayStoreError> {
        let now_i64 = i64::try_from(now_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let exp_i64 = i64::try_from(expires_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        tx.execute(
            "DELETE FROM webhook_replay_nonces WHERE webhook_id = ?1 AND expires_at_ms <= ?2",
            params![webhook_id, now_i64],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        for key in keys {
            tx.execute(
                "INSERT OR REPLACE INTO webhook_replay_nonces (webhook_id, replay_key, expires_at_ms) \
                 VALUES (?1, ?2, ?3)",
                params![webhook_id, key, exp_i64],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn query_pragma_i64_for_test(&self, pragma: &str) -> i64 {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.pragma_query_value(None, pragma, |row| row.get(0))
            .expect("query pragma")
    }
}

fn upsert_guest_share_in_tx(
    tx: &rusqlite::Transaction<'_>,
    record: &GuestShareRecord,
) -> Result<(), GatewayStoreError> {
    let snapshot_seq = match record.snapshot_seq {
        Some(v) => {
            Some(i64::try_from(v).map_err(|_| GatewayStoreError::CorruptData("seq overflow"))?)
        }
        None => None,
    };
    let created_at_ms = i64::try_from(record.created_at_ms)
        .map_err(|_| GatewayStoreError::CorruptData("created_at_ms overflow"))?;
    let expires_at_ms = i64::try_from(record.expires_at_ms)
        .map_err(|_| GatewayStoreError::CorruptData("expires_at_ms overflow"))?;
    let revoked_at_ms = match record.revoked_at_ms {
        Some(v) => Some(
            i64::try_from(v)
                .map_err(|_| GatewayStoreError::CorruptData("revoked_at_ms overflow"))?,
        ),
        None => None,
    };

    tx.execute(
        "INSERT INTO guest_shares ( \
            share_id, thread_id, scope, snapshot_seq, status, \
            created_at_ms, expires_at_ms, revoked_at_ms, redacted, label \
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
         ON CONFLICT(share_id) DO UPDATE SET \
            thread_id = excluded.thread_id, \
            scope = excluded.scope, \
            snapshot_seq = excluded.snapshot_seq, \
            status = excluded.status, \
            created_at_ms = excluded.created_at_ms, \
            expires_at_ms = excluded.expires_at_ms, \
            revoked_at_ms = excluded.revoked_at_ms, \
            redacted = excluded.redacted, \
            label = excluded.label",
        params![
            record.share_id,
            record.thread_id.as_str(),
            encode_share_scope(record.scope),
            snapshot_seq,
            encode_share_status(record.status),
            created_at_ms,
            expires_at_ms,
            revoked_at_ms,
            i64::from(record.redacted),
            record.label,
        ],
    )
    .map_err(|_| GatewayStoreError::Sqlite)?;
    Ok(())
}

fn open_hardened_sqlite(path: &Path) -> Result<Connection, GatewayStoreError> {
    if path.as_os_str().is_empty() {
        return Err(GatewayStoreError::InvalidPath("database path is empty"));
    }

    ensure_not_symlink_or_special(path)?;
    for suffix in ["-wal", "-shm"] {
        ensure_not_symlink_or_special(&sidecar_path(path, suffix))?;
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(parent).map_err(|_| GatewayStoreError::Io)?;
    }

    // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, and macOS system paths such as
    // /var -> /private/var are symlinks: resolve the parent directory once, keep the file itself
    // under the no-symlink checks above and below.
    let resolved;
    let path: &Path = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            resolved = std::fs::canonicalize(parent)
                .map_err(|_| GatewayStoreError::Io)?
                .join(name);
            ensure_not_symlink_or_special(&resolved)?;
            &resolved
        }
        _ => path,
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if !path.exists() {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    ensure_not_symlink_or_special(path)?;
                }
                Err(_) => return Err(GatewayStoreError::Io),
            }
        }
        restrict_file_0600(path)?;
    }

    let open_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn =
        Connection::open_with_flags(path, open_flags).map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "busy_timeout", SQLITE_BUSY_TIMEOUT_MS)
        .map_err(|_| GatewayStoreError::Sqlite)?;
    // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
    configure_auto_vacuum(&conn).map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "journal_size_limit", GATEWAY_JOURNAL_SIZE_LIMIT_BYTES)
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "secure_delete", "ON")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "busy_timeout", SQLITE_BUSY_TIMEOUT_MS)
        .map_err(|_| GatewayStoreError::Sqlite)?;
    Ok(conn)
}

fn configure_auto_vacuum(conn: &Connection) -> rusqlite::Result<()> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(());
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(());
    }
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    if db_bytes <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.pragma_update(None, "auto_vacuum", "INCREMENTAL");
        let _ = conn.execute_batch("VACUUM;");
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS as u64));
    }
    Ok(())
}

fn maintain_sqlite_locked(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    // PRAGMA incremental_vacuum(N) yields one row per freed page; step through all rows so
    // up to N pages are reclaimed rather than stopping after 1 page.
    if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS as u64));
    }
}

fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS guest_shares (
            share_id TEXT PRIMARY KEY NOT NULL,
            thread_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            snapshot_seq INTEGER,
            status TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            revoked_at_ms INTEGER,
            redacted INTEGER NOT NULL,
            label TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_guest_shares_thread_id
            ON guest_shares(thread_id);
        CREATE INDEX IF NOT EXISTS idx_guest_shares_expires_at
            ON guest_shares(expires_at_ms);

        CREATE TABLE IF NOT EXISTS webhook_endpoints (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            scheme TEXT NOT NULL,
            signature_header TEXT NOT NULL,
            timestamp_header TEXT NOT NULL,
            signature_prefix TEXT,
            encoding TEXT NOT NULL,
            replay_window_secs INTEGER NOT NULL,
            max_payload_bytes INTEGER NOT NULL,
            rate_limit_per_minute INTEGER NOT NULL,
            held INTEGER NOT NULL,
            timestamp_in_signed_payload INTEGER NOT NULL,
            secret BLOB NOT NULL
        );

        CREATE TABLE IF NOT EXISTS webhook_replay_nonces (
            webhook_id TEXT NOT NULL,
            replay_key TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (webhook_id, replay_key),
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_webhook_replay_expires
            ON webhook_replay_nonces(webhook_id, expires_at_ms);
        CREATE TABLE IF NOT EXISTS webhook_outbox (
            delivery_id TEXT PRIMARY KEY NOT NULL, webhook_id TEXT NOT NULL,
            body BLOB NOT NULL, received_at_ms INTEGER NOT NULL
        );",
    )
}

fn migrate_webhook_secrets(
    conn: &Connection,
    secrets: &FileSecretStore,
) -> Result<(), GatewayStoreError> {
    let has_ref = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(webhook_endpoints)")
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut found = false;
        for col in cols {
            found |= col.map_err(|_| GatewayStoreError::Sqlite)? == "secret_ref";
        }
        found
    };
    if !has_ref {
        conn.execute_batch("CREATE TABLE IF NOT EXISTS gateway_migration_state (name TEXT PRIMARY KEY); INSERT OR IGNORE INTO gateway_migration_state VALUES ('scrub_webhook_secrets');").map_err(|_| GatewayStoreError::Sqlite)?;
        conn.execute(
            "ALTER TABLE webhook_endpoints ADD COLUMN secret_ref TEXT",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gateway_migration_state (name TEXT PRIMARY KEY)",
    )
    .map_err(|_| GatewayStoreError::Sqlite)?;
    let rows = {
        let mut stmt = conn
            .prepare("SELECT webhook_id, secret FROM webhook_endpoints WHERE secret_ref IS NULL")
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|_| GatewayStoreError::Sqlite)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayStoreError::Sqlite)?
    };
    if !rows.is_empty() {
        conn.execute(
            "INSERT OR IGNORE INTO gateway_migration_state VALUES ('scrub_webhook_secrets')",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    for (id, bytes) in rows {
        let secret = WebhookSecret::new(bytes)
            .map_err(|_| GatewayStoreError::CorruptData("empty webhook secret"))?;
        let name = format!("webhook-{}", uuid::Uuid::new_v4());
        secrets
            .create(&name, secret.as_bytes())
            .map_err(|_| GatewayStoreError::Io)?;
        conn.execute("UPDATE webhook_endpoints SET secret = X'', secret_ref = ?2 WHERE webhook_id = ?1 AND secret_ref IS NULL", params![id, name]).map_err(|_| GatewayStoreError::Sqlite)?;
    }
    let scrub: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM gateway_migration_state WHERE name = 'scrub_webhook_secrets')", [], |row| row.get(0)).map_err(|_| GatewayStoreError::Sqlite)?;
    if scrub {
        conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        conn.execute(
            "DELETE FROM gateway_migration_state WHERE name = 'scrub_webhook_secrets'",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    Ok(())
}

fn ensure_not_symlink_or_special(path: &Path) -> Result<(), GatewayStoreError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(GatewayStoreError::InvalidPath(
            "database path must be a regular file (symlinks are refused)",
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(GatewayStoreError::Io),
    }
}

fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

#[cfg(unix)]
fn restrict_file_0600(path: &Path) -> Result<(), GatewayStoreError> {
    use std::os::unix::fs::PermissionsExt as _;
    ensure_not_symlink_or_special(path)?;
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(GatewayStoreError::Io),
    }
}

fn harden_sqlite_files(db_path: &Path) -> Result<(), GatewayStoreError> {
    #[cfg(unix)]
    {
        restrict_file_0600(db_path)?;
        restrict_file_0600(&sidecar_path(db_path, "-wal"))?;
        restrict_file_0600(&sidecar_path(db_path, "-shm"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = db_path;
    }
    Ok(())
}

/// Best-effort sidecar permission tightening run after a write has already committed so we never
/// falsely report a committed SQLite transaction as failed (which would desync memory from disk).
pub(super) fn tighten_sqlite_files_best_effort(db_path: &Path) {
    let _ = harden_sqlite_files(db_path);
}

fn encode_share_scope(scope: GuestShareScope) -> &'static str {
    match scope {
        GuestShareScope::ThreadSnapshot => "thread_snapshot",
        GuestShareScope::ThreadReadOnly => "thread_read_only",
    }
}

fn decode_share_scope(raw: &str) -> Result<GuestShareScope, GatewayStoreError> {
    match raw {
        "thread_snapshot" => Ok(GuestShareScope::ThreadSnapshot),
        "thread_read_only" => Ok(GuestShareScope::ThreadReadOnly),
        _ => Err(GatewayStoreError::CorruptData("unknown guest share scope")),
    }
}

fn encode_share_status(status: GuestShareStatus) -> &'static str {
    match status {
        GuestShareStatus::Active => "active",
        GuestShareStatus::Revoked => "revoked",
        GuestShareStatus::Expired => "expired",
    }
}

fn decode_share_status(raw: &str) -> Result<GuestShareStatus, GatewayStoreError> {
    match raw {
        "active" => Ok(GuestShareStatus::Active),
        "revoked" => Ok(GuestShareStatus::Revoked),
        "expired" => Ok(GuestShareStatus::Expired),
        _ => Err(GatewayStoreError::CorruptData("unknown guest share status")),
    }
}

fn encode_webhook_scheme(scheme: WebhookAuthScheme) -> &'static str {
    match scheme {
        WebhookAuthScheme::Standard => "standard",
        WebhookAuthScheme::GitHub => "github",
        WebhookAuthScheme::Slack => "slack",
    }
}

fn decode_webhook_scheme(raw: &str) -> Result<WebhookAuthScheme, GatewayStoreError> {
    match raw {
        "standard" => Ok(WebhookAuthScheme::Standard),
        "github" => Ok(WebhookAuthScheme::GitHub),
        "slack" => Ok(WebhookAuthScheme::Slack),
        _ => Err(GatewayStoreError::CorruptData("unknown webhook scheme")),
    }
}

fn encode_signature_encoding(encoding: WebhookSignatureEncoding) -> &'static str {
    match encoding {
        WebhookSignatureEncoding::Hex => "hex",
        WebhookSignatureEncoding::Base64 => "base64",
    }
}

fn decode_signature_encoding(raw: &str) -> Result<WebhookSignatureEncoding, GatewayStoreError> {
    match raw {
        "hex" => Ok(WebhookSignatureEncoding::Hex),
        "base64" => Ok(WebhookSignatureEncoding::Base64),
        _ => Err(GatewayStoreError::CorruptData("unknown signature encoding")),
    }
}
