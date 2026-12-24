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

mod public_routes;
mod sqlite;
mod url_secrets;

pub use public_routes::{PublicRouteTask, PublicWebhookRoute, RelayOffers};
pub(super) use public_routes::{drop_route, put_route, valid_route};
pub(super) use sqlite::tighten_sqlite_files_best_effort;
use sqlite::{
    harden_sqlite_files, init_schema, maintain_sqlite_locked, migrate_webhook_auth_mode,
    migrate_webhook_secrets, open_hardened_sqlite, sidecar_path,
};
pub(in crate::gateway) use sqlite::{
    harden_sqlite_files as harden_gateway_sqlite_files,
    maintain_sqlite_locked as maintain_gateway_sqlite_locked,
    open_hardened_sqlite as open_hardened_gateway_sqlite,
};
pub(super) use url_secrets::{set_url_secret_ref, url_secret_ref};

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
    /// The bounded webhook outbox (count or bytes) is full: a retryable `503`, never a `504`.
    #[error("gateway webhook outbox is full")]
    OutboxFull,
    /// The webhook is fenced by an Auto-Hub transfer: a retryable `503` until the transfer finishes or aborts.
    #[error("gateway webhook is fenced by a transfer")]
    TransferFenced,
}

impl GatewayStoreError {
    /// Stable low-cardinality kind tag for wrapping in higher-level value-free errors.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::InvalidPath(_) => "invalid_path",
            Self::Io => "io_error",
            Self::Sqlite => "sqlite_error",
            Self::CorruptData(_) => "corrupt_data",
            Self::OutboxFull => "outbox_full",
            Self::TransferFenced => "webhook_migrating",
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
    pub(super) secrets: FileSecretStore,
    writes_since_maintenance: AtomicU64,
    relay_offers: RelayOffers,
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
        migrate_webhook_auth_mode(&conn)?;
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
        // Auto-Hub transfer claim (B-02): 1 once the consumer has started a delivery (it then keeps retrying it even
        // under a transfer fence); 0 for a delivery nobody has started, which a fence holds back for the transfer.
        // Rows already in the outbox when the column is added came from a consumer without claims and may have
        // been admitted: the same transaction marks them started, so they drain here and are never exported.
        {
            let has_claimed: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('webhook_outbox') WHERE name = 'claimed')",
                    [],
                    |r| r.get(0),
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
            if !has_claimed {
                conn.execute_batch(
                    "BEGIN IMMEDIATE; \
                     ALTER TABLE webhook_outbox ADD COLUMN claimed INTEGER NOT NULL DEFAULT 0; \
                     UPDATE webhook_outbox SET claimed = 1; \
                     COMMIT;",
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
            }
        }
        harden_sqlite_files(&path)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
            secrets,
            writes_since_maintenance: AtomicU64::new(0),
            relay_offers: RelayOffers::default(),
        })
    }

    /// Atomically claim replay keys with independent expirations and persist the delivery, with the delivery's own
    /// proof that a signature scheme (not a URL token alone) verified it. The only path into `webhook_outbox` for
    /// new deliveries ([`Self::enqueue_webhook`] calls it): a webhook fenced by an Auto-Hub transfer is refused
    /// (`TransferFenced`, a retryable 503) and a full outbox is `OutboxFull` (also 503).
    pub(super) fn enqueue_webhook_with_replay_expirations(
        &self,
        delivery: &PendingWebhook,
        keys: &[(String, u64)],
        now_ms: u64,
        signature_verified: bool,
    ) -> Result<bool, GatewayStoreError> {
        let now = i64::try_from(now_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let received = i64::try_from(delivery.received_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?;
        let expirations = keys
            .iter()
            .map(|(_, expires_at_ms)| {
                i64::try_from(*expires_at_ms)
                    .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if fenced(&tx, &delivery.webhook_id)? {
            return Err(GatewayStoreError::TransferFenced);
        }
        tx.execute(
            "DELETE FROM webhook_replay_nonces WHERE webhook_id = ?1 AND expires_at_ms <= ?2",
            params![delivery.webhook_id, now],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        for (key, _) in keys {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM webhook_replay_nonces WHERE webhook_id = ?1 AND replay_key = ?2)", params![delivery.webhook_id, key], |r| r.get(0)).map_err(|_| GatewayStoreError::Sqlite)?;
            if exists {
                return Ok(false);
            }
        }
        let (count, bytes): (i64, i64) = tx
            .query_row(
                "SELECT count(*), coalesce(sum(length(body) + length(headers_json) + length(request_path) + length(request_query)), 0) FROM webhook_outbox",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let headers_json = serde_json::to_string(&delivery.headers)
            .map_err(|_| GatewayStoreError::CorruptData("invalid headers"))?;
        let incoming = i64::try_from(
            delivery
                .body
                .len()
                .saturating_add(headers_json.len())
                .saturating_add(delivery.path.len())
                .saturating_add(delivery.query.len()),
        )
        .map_err(|_| GatewayStoreError::CorruptData("webhook body size overflow"))?;
        if count >= MAX_PENDING_WEBHOOKS
            || bytes.saturating_add(incoming) > MAX_PENDING_WEBHOOK_BYTES
        {
            return Err(GatewayStoreError::OutboxFull);
        }
        let inserted = tx.execute("INSERT OR IGNORE INTO webhook_outbox (delivery_id, webhook_id, body, received_at_ms, headers_json, request_path, request_query) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", params![delivery.delivery_id, delivery.webhook_id, delivery.body, received, headers_json, delivery.path, delivery.query]).map_err(|_| GatewayStoreError::Sqlite)?;
        if inserted == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT OR REPLACE INTO webhook_signature_proofs (delivery_id, verified) VALUES (?1, ?2)",
            params![delivery.delivery_id, signature_verified],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        for ((key, _), expires) in keys.iter().zip(expirations) {
            tx.execute("INSERT INTO webhook_replay_nonces (webhook_id, replay_key, expires_at_ms) VALUES (?1, ?2, ?3)", params![delivery.webhook_id, key, expires]).map_err(|_| GatewayStoreError::Sqlite)?;
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(true)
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
                 timestamp_in_signed_payload, secret_ref, auth_mode, \
                 (SELECT u.secret_ref FROM webhook_url_secrets u \
                  WHERE u.webhook_id = webhook_endpoints.webhook_id) \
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
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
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
                auth_mode,
                url_secret,
            ) = row.map_err(|_| GatewayStoreError::Sqlite)?;

            let persisted_scheme = match decode_webhook_scheme(&scheme_raw) {
                Ok(scheme) => scheme,
                Err(_) => {
                    tracing::warn!(
                        webhook_id = %webhook_id,
                        "skipping webhook endpoint with unknown scheme"
                    );
                    continue;
                }
            };
            let scheme = match auth_mode.as_deref() {
                None => persisted_scheme,
                Some("body_hmac") => WebhookAuthScheme::BodyHmac,
                Some("standard_webhooks") => WebhookAuthScheme::StandardWebhooks,
                Some("bearer_or_path_secret") => WebhookAuthScheme::BearerOrPathSecret,
                Some(_) => {
                    tracing::warn!(
                        webhook_id = %webhook_id,
                        "skipping webhook endpoint with unknown auth mode"
                    );
                    continue;
                }
            };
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
                url_secret_required: false,
            };
            out.push(
                WebhookEndpoint {
                    config,
                    secret,
                    timestamp_in_signed_payload: ts_signed_raw != 0,
                    scheme,
                    url_secret: None,
                }
                .with_url_secret(self.read_url_secret(url_secret)?),
            );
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
        let url_ref = match self.create_url_secret(endpoint.url_secret.as_ref()) {
            Ok(url_ref) => url_ref,
            Err(err) => {
                self.remove_secret_refs([secret_ref]);
                return Err(err);
            }
        };
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let result = (|| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| GatewayStoreError::Sqlite)?;
            // A webhook fenced by an Auto-Hub transfer keeps its endpoint generation until the transfer ends.
            if fenced(&tx, &cfg.webhook_id)? {
                return Err(GatewayStoreError::TransferFenced);
            }
            let old_ref: Option<String> = tx
                .query_row(
                    "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                    params![cfg.webhook_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| GatewayStoreError::Sqlite)?;
            tx.execute(
                "INSERT INTO webhook_endpoints ( \
                webhook_id, scheme, signature_header, timestamp_header, signature_prefix, \
                encoding, replay_window_secs, max_payload_bytes, rate_limit_per_minute, held, \
                timestamp_in_signed_payload, secret, secret_ref, auth_mode \
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, X'', ?12, ?13) \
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
                secret = excluded.secret, secret_ref = excluded.secret_ref, \
                auth_mode = excluded.auth_mode",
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
                    encode_webhook_auth_mode(endpoint.scheme),
                ],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
            let old_url_ref = set_url_secret_ref(&tx, &cfg.webhook_id, url_ref.as_deref())?;
            tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
            Ok([old_ref, old_url_ref])
        })();
        drop(conn);
        match result {
            Ok(replaced) => self.remove_secret_refs(replaced.into_iter().flatten()),
            Err(err) => {
                self.remove_secret_refs([Some(secret_ref), url_ref].into_iter().flatten());
                return Err(err);
            }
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
        if fenced(&conn, webhook_id)? {
            return Err(GatewayStoreError::TransferFenced);
        }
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
        if fenced(&conn, webhook_id)? {
            return Err(GatewayStoreError::TransferFenced);
        }
        let old_ref: Option<String> = conn
            .query_row(
                "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                params![webhook_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let old_url_ref = url_secret_ref(&conn, webhook_id)?;
        conn.execute(
            "DELETE FROM webhook_endpoints WHERE webhook_id = ?1",
            params![webhook_id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        self.remove_secret_refs([old_ref, old_url_ref].into_iter().flatten());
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

/// Whether an Auto-Hub transfer fences `webhook_id` (see `transfer.rs`).
pub(super) fn fenced(conn: &Connection, webhook_id: &str) -> Result<bool, GatewayStoreError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM webhook_transfer_fences WHERE webhook_id = ?1)",
        params![webhook_id],
        |r| r.get(0),
    )
    .map_err(|_| GatewayStoreError::Sqlite)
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

pub(super) fn encode_webhook_scheme(scheme: WebhookAuthScheme) -> &'static str {
    match scheme {
        WebhookAuthScheme::Standard => "standard",
        WebhookAuthScheme::GitHub => "github",
        WebhookAuthScheme::Slack => "slack",
        WebhookAuthScheme::BodyHmac
        | WebhookAuthScheme::StandardWebhooks
        | WebhookAuthScheme::BearerOrPathSecret => "standard",
    }
}

pub(super) fn encode_webhook_auth_mode(scheme: WebhookAuthScheme) -> Option<&'static str> {
    match scheme {
        WebhookAuthScheme::Standard | WebhookAuthScheme::GitHub | WebhookAuthScheme::Slack => None,
        WebhookAuthScheme::BodyHmac => Some("body_hmac"),
        WebhookAuthScheme::StandardWebhooks => Some("standard_webhooks"),
        WebhookAuthScheme::BearerOrPathSecret => Some("bearer_or_path_secret"),
    }
}

pub(super) fn decode_webhook_scheme(raw: &str) -> Result<WebhookAuthScheme, GatewayStoreError> {
    match raw {
        "standard" => Ok(WebhookAuthScheme::Standard),
        "github" => Ok(WebhookAuthScheme::GitHub),
        "slack" => Ok(WebhookAuthScheme::Slack),
        _ => Err(GatewayStoreError::CorruptData("unknown webhook scheme")),
    }
}

/// The full scheme from the `scheme` and `auth_mode` columns (the newer schemes are stored as `standard` plus
/// an auth mode; see [`encode_webhook_auth_mode`]).
pub(super) fn decode_webhook_scheme_with_auth_mode(
    scheme_raw: &str,
    auth_mode: Option<&str>,
) -> Result<WebhookAuthScheme, GatewayStoreError> {
    let persisted = decode_webhook_scheme(scheme_raw)?;
    match auth_mode {
        None => Ok(persisted),
        Some("body_hmac") => Ok(WebhookAuthScheme::BodyHmac),
        Some("standard_webhooks") => Ok(WebhookAuthScheme::StandardWebhooks),
        Some("bearer_or_path_secret") => Ok(WebhookAuthScheme::BearerOrPathSecret),
        Some(_) => Err(GatewayStoreError::CorruptData("unknown webhook auth mode")),
    }
}

pub(super) fn encode_signature_encoding(encoding: WebhookSignatureEncoding) -> &'static str {
    match encoding {
        WebhookSignatureEncoding::Hex => "hex",
        WebhookSignatureEncoding::Base64 => "base64",
    }
}

pub(super) fn decode_signature_encoding(
    raw: &str,
) -> Result<WebhookSignatureEncoding, GatewayStoreError> {
    match raw {
        "hex" => Ok(WebhookSignatureEncoding::Hex),
        "base64" => Ok(WebhookSignatureEncoding::Base64),
        _ => Err(GatewayStoreError::CorruptData("unknown signature encoding")),
    }
}
