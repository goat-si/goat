//! Hardened SQLite subscription table and delivery log for outbound webhooks (B-07).
//!
//! The database file and its WAL/SHM sidecars are `0o600` and symlinks are refused (the gateway's
//! [crate::gateway::store] opener). A subscription's target URL and signing secret live in the
//! host secret store under `secret_ref`; SQLite holds only the URL's origin for display.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::OutboundEventKind;
use crate::gateway::store::{
    GatewayStoreError, harden_gateway_sqlite_files, maintain_gateway_sqlite_locked,
    open_hardened_gateway_sqlite, tighten_sqlite_files_best_effort,
};
use crate::gateway::webhooks::WebhookSecret;
use crate::secrets::store::SecretStore;

/// Deliveries waiting or in flight before new events are refused.
pub const MAX_QUEUED_DELIVERIES: i64 = 10_000;
/// Finished deliveries kept (oldest pruned first) in addition to the age bound.
pub const MAX_FINISHED_DELIVERIES: i64 = 50_000;
/// Subscriptions one host may hold.
pub const MAX_SUBSCRIPTIONS: i64 = 64;
/// Longest stored error summary, in characters.
pub const MAX_ERROR_CHARS: usize = 200;

/// A subscription as stored and listed (no secret material).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionRecord {
    pub id: String,
    pub name: Option<String>,
    /// The target's origin (`scheme://host[:port]`); path and query may carry tokens and are
    /// never stored here.
    pub url_display: String,
    /// Sorted and unique.
    pub events: Vec<OutboundEventKind>,
    pub enabled: bool,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// A subscription's target URL and signing secret, read from the secret store to deliver.
#[derive(Clone)]
pub struct SubscriptionSecrets {
    pub url: String,
    pub secret: WebhookSecret,
}

impl fmt::Debug for SubscriptionSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SubscriptionSecrets(<redacted>)")
    }
}

/// Where a delivery stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    Pending,
    InFlight,
    Succeeded,
    Failed,
}

impl DeliveryStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Pending, Self::InFlight, Self::Succeeded, Self::Failed]
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

/// One event for one subscription, with its latest attempt's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRecord {
    pub id: String,
    pub subscription_id: String,
    pub event_id: String,
    pub event_kind: OutboundEventKind,
    /// The exact JSON body every attempt posts (signed per attempt).
    pub body: Vec<u8>,
    pub status: DeliveryStatus,
    /// Attempts made so far.
    pub attempts: u32,
    pub next_attempt_at_ms: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub last_status_code: Option<u16>,
    /// Value-free summary such as `http_503`, `timeout` or `ssrf_blocked`.
    pub last_error: Option<String>,
    pub last_latency_ms: Option<u64>,
}

/// What one attempt ended as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptOutcome {
    Succeeded,
    /// Failed; another attempt is scheduled.
    Retrying,
    /// Failed for good.
    Failed,
}

impl AttemptOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Retrying => "retrying",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Succeeded, Self::Retrying, Self::Failed]
            .into_iter()
            .find(|outcome| outcome.as_str() == value)
    }
}

/// One attempt in the delivery log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptRecord {
    pub delivery_id: String,
    /// 1-based.
    pub attempt: u32,
    pub started_at_ms: u64,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub outcome: AttemptOutcome,
    pub error: Option<String>,
}

/// What follows an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextStep {
    Succeeded,
    RetryAt(u64),
    Failed,
}

/// Thread-safe outbound webhook store.
pub struct OutboundWebhookStore {
    conn: Mutex<Connection>,
    path: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl fmt::Debug for OutboundWebhookStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutboundWebhookStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct StoredSubscriptionSecrets {
    url: String,
    secret: String,
}

type SubscriptionRow = (String, Option<String>, String, String, i64, i64, i64);
type DeliveryRow = (
    String,
    String,
    String,
    String,
    Vec<u8>,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<i64>,
    Option<String>,
    Option<i64>,
);
type AttemptRow = (String, i64, i64, i64, Option<i64>, String, Option<String>);

impl OutboundWebhookStore {
    /// Opens or creates the hardened database at `path`.
    pub fn open(
        path: impl AsRef<Path>,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Self, GatewayStoreError> {
        let path = path.as_ref().to_path_buf();
        let conn = open_hardened_gateway_sqlite(&path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS outbound_webhook_subscriptions (
                id TEXT PRIMARY KEY,
                name TEXT,
                url_display TEXT NOT NULL,
                events_json TEXT NOT NULL,
                enabled INTEGER NOT NULL,
                secret_ref TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS outbound_webhook_deliveries (
                id TEXT PRIMARY KEY,
                subscription_id TEXT NOT NULL REFERENCES outbound_webhook_subscriptions(id) ON DELETE CASCADE,
                event_id TEXT NOT NULL,
                event_kind TEXT NOT NULL,
                body BLOB NOT NULL,
                status TEXT NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_attempt_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                last_status_code INTEGER,
                last_error TEXT,
                last_latency_ms INTEGER,
                UNIQUE(subscription_id, event_id)
            );
            CREATE TABLE IF NOT EXISTS outbound_webhook_attempts (
                delivery_id TEXT NOT NULL REFERENCES outbound_webhook_deliveries(id) ON DELETE CASCADE,
                attempt INTEGER NOT NULL,
                started_at_ms INTEGER NOT NULL,
                latency_ms INTEGER NOT NULL,
                status_code INTEGER,
                outcome TEXT NOT NULL,
                error TEXT,
                PRIMARY KEY(delivery_id, attempt)
            );
            CREATE INDEX IF NOT EXISTS idx_outbound_webhook_deliveries_due
                ON outbound_webhook_deliveries(status, next_attempt_at_ms);
            CREATE INDEX IF NOT EXISTS idx_outbound_webhook_deliveries_subscription
                ON outbound_webhook_deliveries(subscription_id, created_at_ms);",
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        harden_gateway_sqlite_files(&path)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
            secrets,
        })
    }

    /// Stores the URL and secret in the secret store, then the row; removes the secret again when
    /// the row cannot be written. Refuses past [MAX_SUBSCRIPTIONS].
    pub fn create_subscription(
        &self,
        record: &SubscriptionRecord,
        url: &str,
        secret: &WebhookSecret,
    ) -> Result<(), GatewayStoreError> {
        let created_at_ms = sql_timestamp(record.created_at_ms)?;
        let updated_at_ms = sql_timestamp(record.updated_at_ms)?;
        let events_json = serde_json::to_string(&record.events)
            .map_err(|_| GatewayStoreError::CorruptData("invalid subscription events"))?;
        let stored_secrets = serde_json::to_vec(&StoredSubscriptionSecrets {
            url: url.to_owned(),
            secret: BASE64_STANDARD.encode(secret.as_bytes()),
        })
        .map_err(|_| GatewayStoreError::CorruptData("invalid subscription secrets"))?;
        let secret_ref = format!("outbound-webhook-{}", uuid::Uuid::new_v4());

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let count: i64 = tx
            .query_row(
                "SELECT count(*) FROM outbound_webhook_subscriptions",
                [],
                |row| row.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if count >= MAX_SUBSCRIPTIONS {
            return Err(GatewayStoreError::CorruptData(
                "outbound webhook subscription limit reached",
            ));
        }
        self.secrets
            .create(&secret_ref, &stored_secrets)
            .map_err(|_| GatewayStoreError::Io)?;
        if tx
            .execute(
                "INSERT INTO outbound_webhook_subscriptions (
                    id, name, url_display, events_json, enabled, secret_ref, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    record.id,
                    record.name,
                    record.url_display,
                    events_json,
                    i64::from(record.enabled),
                    secret_ref,
                    created_at_ms,
                    updated_at_ms,
                ],
            )
            .is_err()
        {
            let _ = self.secrets.remove(&secret_ref);
            return Err(GatewayStoreError::Sqlite);
        }
        if tx.commit().is_err() {
            let _ = self.secrets.remove(&secret_ref);
            return Err(GatewayStoreError::Sqlite);
        }
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    pub fn list_subscriptions(&self) -> Result<Vec<SubscriptionRecord>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT id, name, url_display, events_json, enabled, created_at_ms, updated_at_ms
                 FROM outbound_webhook_subscriptions ORDER BY created_at_ms, id",
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let rows = stmt
            .query_map([], read_subscription_row)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut records = Vec::new();
        for row in rows {
            records.push(decode_subscription(
                row.map_err(|_| GatewayStoreError::Sqlite)?,
            )?);
        }
        Ok(records)
    }

    pub fn get_subscription(
        &self,
        id: &str,
    ) -> Result<Option<SubscriptionRecord>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.query_row(
            "SELECT id, name, url_display, events_json, enabled, created_at_ms, updated_at_ms
             FROM outbound_webhook_subscriptions WHERE id = ?1",
            params![id],
            read_subscription_row,
        )
        .optional()
        .map_err(|_| GatewayStoreError::Sqlite)?
        .map(decode_subscription)
        .transpose()
    }

    pub fn subscription_secrets(
        &self,
        id: &str,
    ) -> Result<Option<SubscriptionSecrets>, GatewayStoreError> {
        let secret_ref = {
            let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            conn.query_row(
                "SELECT secret_ref FROM outbound_webhook_subscriptions WHERE id = ?1",
                params![id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?
        };
        let Some(secret_ref) = secret_ref else {
            return Ok(None);
        };
        let stored = self
            .secrets
            .get(&secret_ref)
            .map_err(|_| GatewayStoreError::Io)?
            .ok_or(GatewayStoreError::CorruptData(
                "missing outbound webhook secret",
            ))?;
        let stored: StoredSubscriptionSecrets = serde_json::from_slice(&stored)
            .map_err(|_| GatewayStoreError::CorruptData("invalid subscription secrets"))?;
        let secret = BASE64_STANDARD
            .decode(stored.secret)
            .map_err(|_| GatewayStoreError::CorruptData("invalid subscription secret"))?;
        let secret = WebhookSecret::new(secret)
            .map_err(|_| GatewayStoreError::CorruptData("empty outbound webhook secret"))?;
        Ok(Some(SubscriptionSecrets {
            url: stored.url,
            secret,
        }))
    }

    /// False when no such subscription exists.
    pub fn set_subscription_enabled(
        &self,
        id: &str,
        enabled: bool,
        now_ms: u64,
    ) -> Result<bool, GatewayStoreError> {
        let now = sql_timestamp(now_ms)?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let updated = conn
            .execute(
                "UPDATE outbound_webhook_subscriptions SET enabled = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![id, i64::from(enabled), now],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(updated > 0)
    }

    /// Deletes the row, its deliveries and attempts, and its secret; false when absent.
    pub fn delete_subscription(&self, id: &str) -> Result<bool, GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let secret_ref = tx
            .query_row(
                "SELECT secret_ref FROM outbound_webhook_subscriptions WHERE id = ?1",
                params![id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let Some(secret_ref) = secret_ref else {
            return Ok(false);
        };
        tx.execute(
            "DELETE FROM outbound_webhook_subscriptions WHERE id = ?1",
            params![id],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        let _ = self.secrets.remove(&secret_ref);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(true)
    }

    pub fn count_enabled_subscriptions(&self) -> Result<usize, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM outbound_webhook_subscriptions WHERE enabled = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        usize::try_from(count)
            .map_err(|_| GatewayStoreError::CorruptData("subscription count overflow"))
    }

    /// Fans an event out: one pending delivery (due at `now_ms`) per enabled subscription whose
    /// events include `kind`; a (subscription, event id) pair is inserted at most once. Returns
    /// how many were inserted. Refuses an event whose fan-out would take the pending and in-flight
    /// rows past [MAX_QUEUED_DELIVERIES].
    pub fn enqueue_event(
        &self,
        event_id: &str,
        kind: OutboundEventKind,
        body: &[u8],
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
                    "SELECT id, events_json FROM outbound_webhook_subscriptions WHERE enabled = 1",
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|_| GatewayStoreError::Sqlite)?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|_| GatewayStoreError::Sqlite)?
        };
        let mut matching = Vec::new();
        for (subscription_id, events_json) in subscriptions {
            if decode_events(&events_json)?.contains(&kind) {
                matching.push(subscription_id);
            }
        }
        let incoming = i64::try_from(matching.len())
            .map_err(|_| GatewayStoreError::CorruptData("subscription count overflow"))?;
        if incoming > 0 && queued.saturating_add(incoming) > MAX_QUEUED_DELIVERIES {
            return Err(GatewayStoreError::CorruptData(
                "outbound webhook queue capacity reached",
            ));
        }
        let mut inserted = 0usize;
        for subscription_id in matching {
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

    /// Atomically moves up to `limit` due pending deliveries to in flight, earliest first.
    pub fn claim_due(
        &self,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<DeliveryRecord>, GatewayStoreError> {
        let now = sql_timestamp(now_ms)?;
        let limit =
            i64::try_from(limit).map_err(|_| GatewayStoreError::CorruptData("limit overflow"))?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut claimed = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, subscription_id, event_id, event_kind, body, status, attempts,
                            next_attempt_at_ms, created_at_ms, updated_at_ms, last_status_code,
                            last_error, last_latency_ms
                     FROM outbound_webhook_deliveries
                     WHERE status = 'pending' AND next_attempt_at_ms <= ?1
                       AND subscription_id IN (
                           SELECT id FROM outbound_webhook_subscriptions WHERE enabled = 1)
                     ORDER BY next_attempt_at_ms, id LIMIT ?2",
                )
                .map_err(|_| GatewayStoreError::Sqlite)?;
            let rows = stmt
                .query_map(params![now, limit], read_delivery_row)
                .map_err(|_| GatewayStoreError::Sqlite)?;
            let mut claimed = Vec::new();
            for row in rows {
                claimed.push(decode_delivery(
                    row.map_err(|_| GatewayStoreError::Sqlite)?,
                )?);
            }
            claimed
        };
        for delivery in &mut claimed {
            tx.execute(
                "UPDATE outbound_webhook_deliveries
                 SET status = 'in_flight', updated_at_ms = ?2 WHERE id = ?1",
                params![delivery.id, now],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
            delivery.status = DeliveryStatus::InFlight;
            delivery.updated_at_ms = now_ms;
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(claimed)
    }

    /// Appends the attempt to the log and updates its delivery in one transaction.
    pub fn record_attempt(
        &self,
        attempt: &AttemptRecord,
        next: NextStep,
    ) -> Result<(), GatewayStoreError> {
        let started_at_ms = sql_timestamp(attempt.started_at_ms)?;
        let latency_ms = sql_latency(attempt.latency_ms)?;
        let updated_at_ms =
            sql_timestamp(attempt.started_at_ms.saturating_add(attempt.latency_ms))?;
        let attempt_number = i64::from(attempt.attempt);
        let status_code = attempt.status_code.map(i64::from);
        let error = attempt
            .error
            .as_deref()
            .map(|error| error.chars().take(MAX_ERROR_CHARS).collect::<String>());
        let (status, next_attempt_at_ms) = match next {
            NextStep::Succeeded => (DeliveryStatus::Succeeded.as_str(), None),
            NextStep::RetryAt(at) => (DeliveryStatus::Pending.as_str(), Some(sql_timestamp(at)?)),
            NextStep::Failed => (DeliveryStatus::Failed.as_str(), None),
        };

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM outbound_webhook_deliveries WHERE id = ?1)",
                params![attempt.delivery_id],
                |row| row.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if !exists {
            return Err(GatewayStoreError::CorruptData("unknown delivery"));
        }
        tx.execute(
            "INSERT INTO outbound_webhook_attempts (
                delivery_id, attempt, started_at_ms, latency_ms, status_code, outcome, error
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                attempt.delivery_id,
                attempt_number,
                started_at_ms,
                latency_ms,
                status_code,
                attempt.outcome.as_str(),
                error,
            ],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        let updated = tx
            .execute(
                "UPDATE outbound_webhook_deliveries SET
                    attempts = ?2, last_status_code = ?3, last_error = ?4, last_latency_ms = ?5,
                    updated_at_ms = ?6, status = ?7,
                    next_attempt_at_ms = coalesce(?8, next_attempt_at_ms)
                 WHERE id = ?1",
                params![
                    attempt.delivery_id,
                    attempt_number,
                    status_code,
                    error,
                    latency_ms,
                    updated_at_ms,
                    status,
                    next_attempt_at_ms,
                ],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if updated == 0 {
            return Err(GatewayStoreError::CorruptData("unknown delivery"));
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Returns a claimed delivery to pending, due at `next_attempt_at_ms`, without counting an
    /// attempt (its subscription was disabled after the claim, or its attempt could not be
    /// logged). False when the delivery is no longer in flight.
    pub fn release_claim(
        &self,
        delivery_id: &str,
        next_attempt_at_ms: u64,
    ) -> Result<bool, GatewayStoreError> {
        let next = sql_timestamp(next_attempt_at_ms)?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let released = conn
            .execute(
                "UPDATE outbound_webhook_deliveries
                 SET status = 'pending', next_attempt_at_ms = ?2
                 WHERE id = ?1 AND status = 'in_flight'",
                params![delivery_id, next],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(released == 1)
    }

    /// Startup recovery: in-flight deliveries a crash interrupted become pending, due now.
    pub fn recover_in_flight(&self, now_ms: u64) -> Result<usize, GatewayStoreError> {
        let now = sql_timestamp(now_ms)?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let recovered = conn
            .execute(
                "UPDATE outbound_webhook_deliveries
                 SET status = 'pending', next_attempt_at_ms = ?1, updated_at_ms = ?1
                 WHERE status = 'in_flight'",
                params![now],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(recovered)
    }

    /// The earliest `next_attempt_at_ms` among pending deliveries.
    pub fn next_due_at(&self) -> Result<Option<u64>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let next = conn
            .query_row(
                "SELECT min(next_attempt_at_ms) FROM outbound_webhook_deliveries
                 WHERE status = 'pending' AND subscription_id IN (
                     SELECT id FROM outbound_webhook_subscriptions WHERE enabled = 1)",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        next.map(|at| {
            u64::try_from(at).map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))
        })
        .transpose()
    }

    pub fn get_delivery(&self, id: &str) -> Result<Option<DeliveryRecord>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.query_row(
            "SELECT id, subscription_id, event_id, event_kind, body, status, attempts,
                    next_attempt_at_ms, created_at_ms, updated_at_ms, last_status_code,
                    last_error, last_latency_ms
             FROM outbound_webhook_deliveries WHERE id = ?1",
            params![id],
            read_delivery_row,
        )
        .optional()
        .map_err(|_| GatewayStoreError::Sqlite)?
        .map(decode_delivery)
        .transpose()
    }

    /// Newest first.
    pub fn deliveries_for(
        &self,
        subscription_id: &str,
        limit: usize,
    ) -> Result<Vec<DeliveryRecord>, GatewayStoreError> {
        let limit =
            i64::try_from(limit).map_err(|_| GatewayStoreError::CorruptData("limit overflow"))?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT id, subscription_id, event_id, event_kind, body, status, attempts,
                        next_attempt_at_ms, created_at_ms, updated_at_ms, last_status_code,
                        last_error, last_latency_ms
                 FROM outbound_webhook_deliveries WHERE subscription_id = ?1
                 ORDER BY created_at_ms DESC, id DESC LIMIT ?2",
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![subscription_id, limit], read_delivery_row)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut deliveries = Vec::new();
        for row in rows {
            deliveries.push(decode_delivery(
                row.map_err(|_| GatewayStoreError::Sqlite)?,
            )?);
        }
        Ok(deliveries)
    }

    /// Oldest first.
    pub fn attempts_for(&self, delivery_id: &str) -> Result<Vec<AttemptRecord>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT delivery_id, attempt, started_at_ms, latency_ms, status_code, outcome, error
                 FROM outbound_webhook_attempts WHERE delivery_id = ?1 ORDER BY attempt ASC",
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![delivery_id], read_attempt_row)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut attempts = Vec::new();
        for row in rows {
            attempts.push(decode_attempt(row.map_err(|_| GatewayStoreError::Sqlite)?)?);
        }
        Ok(attempts)
    }

    /// Deletes finished deliveries (and their attempts) last updated before `now_ms - retain_ms`,
    /// then the oldest beyond [MAX_FINISHED_DELIVERIES]. Returns how many deliveries went.
    pub fn prune(&self, now_ms: u64, retain_ms: u64) -> Result<usize, GatewayStoreError> {
        let cutoff = sql_timestamp(now_ms.saturating_sub(retain_ms))?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut deleted = tx
            .execute(
                "DELETE FROM outbound_webhook_deliveries
                 WHERE status IN ('succeeded', 'failed') AND updated_at_ms < ?1",
                params![cutoff],
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let finished: i64 = tx
            .query_row(
                "SELECT count(*) FROM outbound_webhook_deliveries WHERE status IN ('succeeded', 'failed')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if finished > MAX_FINISHED_DELIVERIES {
            deleted = deleted.saturating_add(
                tx.execute(
                    "DELETE FROM outbound_webhook_deliveries WHERE id IN (
                        SELECT id FROM outbound_webhook_deliveries
                        WHERE status IN ('succeeded', 'failed')
                        ORDER BY updated_at_ms, id LIMIT ?1
                     )",
                    params![finished - MAX_FINISHED_DELIVERIES],
                )
                .map_err(|_| GatewayStoreError::Sqlite)?,
            );
        }
        tx.commit().map_err(|_| GatewayStoreError::Sqlite)?;
        if deleted > 0 {
            maintain_gateway_sqlite_locked(&conn, 256, false);
        }
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(deleted)
    }
}

fn sql_timestamp(value: u64) -> Result<i64, GatewayStoreError> {
    i64::try_from(value).map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))
}

fn sql_latency(value: u64) -> Result<i64, GatewayStoreError> {
    i64::try_from(value).map_err(|_| GatewayStoreError::CorruptData("latency overflow"))
}

fn read_subscription_row(row: &Row<'_>) -> rusqlite::Result<SubscriptionRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn decode_subscription(row: SubscriptionRow) -> Result<SubscriptionRecord, GatewayStoreError> {
    let (id, name, url_display, events_json, enabled, created_at_ms, updated_at_ms) = row;
    let enabled = match enabled {
        0 => false,
        1 => true,
        _ => {
            return Err(GatewayStoreError::CorruptData(
                "invalid subscription enabled flag",
            ));
        }
    };
    Ok(SubscriptionRecord {
        id,
        name,
        url_display,
        events: decode_events(&events_json)?,
        enabled,
        created_at_ms: u64::try_from(created_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?,
        updated_at_ms: u64::try_from(updated_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?,
    })
}

fn decode_events(events_json: &str) -> Result<Vec<OutboundEventKind>, GatewayStoreError> {
    let names: Vec<String> = serde_json::from_str(events_json)
        .map_err(|_| GatewayStoreError::CorruptData("invalid subscription events"))?;
    names
        .iter()
        .map(|name| {
            OutboundEventKind::parse(name).ok_or(GatewayStoreError::CorruptData(
                "unknown outbound webhook event",
            ))
        })
        .collect()
}

fn read_delivery_row(row: &Row<'_>) -> rusqlite::Result<DeliveryRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
    ))
}

fn decode_delivery(row: DeliveryRow) -> Result<DeliveryRecord, GatewayStoreError> {
    let (
        id,
        subscription_id,
        event_id,
        event_kind,
        body,
        status,
        attempts,
        next_attempt_at_ms,
        created_at_ms,
        updated_at_ms,
        last_status_code,
        last_error,
        last_latency_ms,
    ) = row;
    Ok(DeliveryRecord {
        id,
        subscription_id,
        event_id,
        event_kind: OutboundEventKind::parse(&event_kind).ok_or(GatewayStoreError::CorruptData(
            "unknown outbound webhook event",
        ))?,
        body,
        status: DeliveryStatus::parse(&status)
            .ok_or(GatewayStoreError::CorruptData("unknown delivery status"))?,
        attempts: u32::try_from(attempts)
            .map_err(|_| GatewayStoreError::CorruptData("attempt count overflow"))?,
        next_attempt_at_ms: u64::try_from(next_attempt_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?,
        created_at_ms: u64::try_from(created_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?,
        updated_at_ms: u64::try_from(updated_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?,
        last_status_code: last_status_code
            .map(u16::try_from)
            .transpose()
            .map_err(|_| GatewayStoreError::CorruptData("status code overflow"))?,
        last_error,
        last_latency_ms: last_latency_ms
            .map(u64::try_from)
            .transpose()
            .map_err(|_| GatewayStoreError::CorruptData("latency overflow"))?,
    })
}

fn read_attempt_row(row: &Row<'_>) -> rusqlite::Result<AttemptRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn decode_attempt(row: AttemptRow) -> Result<AttemptRecord, GatewayStoreError> {
    let (delivery_id, attempt, started_at_ms, latency_ms, status_code, outcome, error) = row;
    Ok(AttemptRecord {
        delivery_id,
        attempt: u32::try_from(attempt)
            .map_err(|_| GatewayStoreError::CorruptData("attempt count overflow"))?,
        started_at_ms: u64::try_from(started_at_ms)
            .map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))?,
        latency_ms: u64::try_from(latency_ms)
            .map_err(|_| GatewayStoreError::CorruptData("latency overflow"))?,
        status_code: status_code
            .map(u16::try_from)
            .transpose()
            .map_err(|_| GatewayStoreError::CorruptData("status code overflow"))?,
        outcome: AttemptOutcome::parse(&outcome)
            .ok_or(GatewayStoreError::CorruptData("unknown attempt outcome"))?,
        error,
    })
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
