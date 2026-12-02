//! 24-hour multi-key inbound Slack event deduplication store backed by SQLite.
//!
//! Slack Socket Mode can redeliver envelopes with the same `event_id`, retry a client message with
//! the same `client_msg_id` under a new `event_id`, or deliver both `app_mention` and `message`
//! events for the same `(team_id, channel_id, message_ts)` without `client_msg_id`. This store
//! atomically checks and records all provided keys scoped by `connection_id` so duplicates are not
//! re-admitted within 24 hours.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, TransactionBehavior, params};

/// Default deduplication retention window: 24 hours in milliseconds.
pub const SLACK_DEDUP_TTL_MS: u64 = 24 * 60 * 60 * 1000;

const KEY_KIND_EVENT_ID: &str = "event_id";
const KEY_KIND_CLIENT_MSG_ID: &str = "client_msg_id";
const KEY_KIND_MESSAGE_TS: &str = "message_ts";

/// Which deduplication key(s) matched a previously seen inbound event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupMatchKind {
    EventId,
    ClientMsgId,
    MessageKey,
    Both,
    Multiple,
}

/// Result of checking and atomically recording an inbound Slack event's dedup keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupOutcome {
    Admitted,
    Duplicate { matched_by: DedupMatchKind },
}

#[derive(Debug, thiserror::Error)]
pub enum SlackDedupError {
    #[error("slack dedup requires a non-empty connection_id")]
    EmptyConnectionId,
    #[error("slack dedup requires at least one of event_id, client_msg_id, or message_key")]
    EmptyKeys,
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// Durable SQLite-backed 24h dual deduplication store (`event_id` + `client_msg_id`).
pub struct SlackDedupStore {
    conn: Mutex<Connection>,
    ttl_ms: u64,
}

impl SlackDedupStore {
    /// Opens (or creates) a durable SQLite dedup store at `path` in WAL mode.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SlackDedupError> {
        Self::open_with_ttl(path, SLACK_DEDUP_TTL_MS)
    }

    pub fn open_with_ttl(path: impl AsRef<Path>, ttl_ms: u64) -> Result<Self, SlackDedupError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        configure_connection(&conn, true)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            ttl_ms: ttl_ms.max(1),
        })
    }

    /// Opens an in-memory SQLite dedup store for deterministic unit/integration tests.
    pub fn open_in_memory() -> Result<Self, SlackDedupError> {
        Self::open_in_memory_with_ttl(SLACK_DEDUP_TTL_MS)
    }

    pub fn open_in_memory_with_ttl(ttl_ms: u64) -> Result<Self, SlackDedupError> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            ttl_ms: ttl_ms.max(1),
        })
    }

    pub fn ttl_ms(&self) -> u64 {
        self.ttl_ms
    }

    /// Atomically checks whether `event_id` OR `client_msg_id` is active for `connection_id` at
    /// `now_ms`. If neither is active, records all provided non-empty keys in a single transaction
    /// and returns [`DedupOutcome::Admitted`]; otherwise leaves existing TTLs unchanged and returns
    /// [`DedupOutcome::Duplicate`].
    pub fn check_and_record(
        &self,
        connection_id: &str,
        event_id: Option<&str>,
        client_msg_id: Option<&str>,
        now_ms: u64,
    ) -> Result<DedupOutcome, SlackDedupError> {
        self.check_and_record_with_message_key(connection_id, event_id, client_msg_id, None, now_ms)
    }

    /// Read-only check whether any of `event_id`, `client_msg_id`, or `message_key`
    /// (`team_id:channel_id:message_ts`) is currently live for `connection_id` at `now_ms`.
    pub fn check_duplicate(
        &self,
        connection_id: &str,
        event_id: Option<&str>,
        client_msg_id: Option<&str>,
        message_key: Option<&str>,
        now_ms: u64,
    ) -> Result<Option<DedupMatchKind>, SlackDedupError> {
        let connection_id = connection_id.trim();
        if connection_id.is_empty() {
            return Err(SlackDedupError::EmptyConnectionId);
        }
        let event_id = event_id.map(str::trim).filter(|s| !s.is_empty());
        let client_msg_id = client_msg_id.map(str::trim).filter(|s| !s.is_empty());
        let message_key = message_key.map(str::trim).filter(|s| !s.is_empty());
        if event_id.is_none() && client_msg_id.is_none() && message_key.is_none() {
            return Ok(None);
        }

        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now_i64 = u64_to_i64(now_ms);
        let event_seen = match event_id {
            Some(eid) => key_is_live(&conn, connection_id, KEY_KIND_EVENT_ID, eid, now_i64)?,
            None => false,
        };
        let client_msg_seen = match client_msg_id {
            Some(cmid) => key_is_live(&conn, connection_id, KEY_KIND_CLIENT_MSG_ID, cmid, now_i64)?,
            None => false,
        };
        let message_key_seen = match message_key {
            Some(mk) => key_is_live(&conn, connection_id, KEY_KIND_MESSAGE_TS, mk, now_i64)?,
            None => false,
        };
        Ok(classify_match(
            event_seen,
            client_msg_seen,
            message_key_seen,
        ))
    }

    /// Atomically checks whether `event_id`, `client_msg_id`, or `message_key`
    /// (`team_id:channel_id:message_ts`) is active for `connection_id` at `now_ms`. If none are
    /// active, records all provided non-empty keys in a single transaction and returns
    /// [`DedupOutcome::Admitted`]; otherwise leaves existing TTLs unchanged and returns
    /// [`DedupOutcome::Duplicate`].
    pub fn check_and_record_with_message_key(
        &self,
        connection_id: &str,
        event_id: Option<&str>,
        client_msg_id: Option<&str>,
        message_key: Option<&str>,
        now_ms: u64,
    ) -> Result<DedupOutcome, SlackDedupError> {
        let connection_id = connection_id.trim();
        if connection_id.is_empty() {
            return Err(SlackDedupError::EmptyConnectionId);
        }
        let event_id = event_id.map(str::trim).filter(|s| !s.is_empty());
        let client_msg_id = client_msg_id.map(str::trim).filter(|s| !s.is_empty());
        let message_key = message_key.map(str::trim).filter(|s| !s.is_empty());
        if event_id.is_none() && client_msg_id.is_none() && message_key.is_none() {
            return Err(SlackDedupError::EmptyKeys);
        }

        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now_i64 = u64_to_i64(now_ms);

        let event_seen = match event_id {
            Some(eid) => key_is_live(&tx, connection_id, KEY_KIND_EVENT_ID, eid, now_i64)?,
            None => false,
        };
        let client_msg_seen = match client_msg_id {
            Some(cmid) => key_is_live(&tx, connection_id, KEY_KIND_CLIENT_MSG_ID, cmid, now_i64)?,
            None => false,
        };
        let message_key_seen = match message_key {
            Some(mk) => key_is_live(&tx, connection_id, KEY_KIND_MESSAGE_TS, mk, now_i64)?,
            None => false,
        };

        if let Some(matched_by) = classify_match(event_seen, client_msg_seen, message_key_seen) {
            return Ok(DedupOutcome::Duplicate { matched_by });
        }

        let expires_at_i64 = u64_to_i64(now_ms.saturating_add(self.ttl_ms));
        if let Some(eid) = event_id {
            upsert_key(
                &tx,
                connection_id,
                KEY_KIND_EVENT_ID,
                eid,
                now_i64,
                expires_at_i64,
            )?;
        }
        if let Some(cmid) = client_msg_id {
            upsert_key(
                &tx,
                connection_id,
                KEY_KIND_CLIENT_MSG_ID,
                cmid,
                now_i64,
                expires_at_i64,
            )?;
        }
        if let Some(mk) = message_key {
            upsert_key(
                &tx,
                connection_id,
                KEY_KIND_MESSAGE_TS,
                mk,
                now_i64,
                expires_at_i64,
            )?;
        }
        tx.commit()?;
        Ok(DedupOutcome::Admitted)
    }

    /// Records an outbound Slack message timestamp sent by this host so any inbound echo with
    /// `(connection_id, channel_id, slack_message_ts)` is immediately rejected as a self-loop.
    pub fn record_spent_send(
        &self,
        connection_id: &str,
        channel_id: &str,
        slack_message_ts: &str,
        outbox_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), SlackDedupError> {
        let connection_id = connection_id.trim();
        let channel_id = channel_id.trim();
        let slack_message_ts = slack_message_ts.trim();
        if connection_id.is_empty() {
            return Err(SlackDedupError::EmptyConnectionId);
        }
        if channel_id.is_empty() || slack_message_ts.is_empty() {
            return Ok(());
        }
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now_i64 = u64_to_i64(now_ms);
        let expires_at_i64 = u64_to_i64(now_ms.saturating_add(self.ttl_ms));
        conn.execute(
            "INSERT OR REPLACE INTO slack_spent_sends
                (connection_id, channel_id, slack_message_ts, outbox_id, recorded_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                connection_id,
                channel_id,
                slack_message_ts,
                outbox_id,
                now_i64,
                expires_at_i64,
            ],
        )?;
        Ok(())
    }

    /// Returns `true` if `(connection_id, channel_id, slack_message_ts)` matches a live
    /// outbound message sent by this host (spent-send echo guard).
    pub fn is_spent_send(
        &self,
        connection_id: &str,
        channel_id: &str,
        slack_message_ts: &str,
        now_ms: u64,
    ) -> Result<bool, SlackDedupError> {
        let connection_id = connection_id.trim();
        let channel_id = channel_id.trim();
        let slack_message_ts = slack_message_ts.trim();
        if connection_id.is_empty() {
            return Err(SlackDedupError::EmptyConnectionId);
        }
        if channel_id.is_empty() || slack_message_ts.is_empty() {
            return Ok(false);
        }
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare_cached(
            "SELECT 1 FROM slack_spent_sends
             WHERE connection_id = ?1 AND channel_id = ?2 AND slack_message_ts = ?3
               AND expires_at_ms > ?4
             LIMIT 1",
        )?;
        let mut rows = stmt.query(params![
            connection_id,
            channel_id,
            slack_message_ts,
            u64_to_i64(now_ms)
        ])?;
        Ok(rows.next()?.is_some())
    }

    /// Removes all dedup and spent-send entries whose `expires_at_ms <= now_ms` and returns the
    /// total count deleted.
    pub fn prune_expired(&self, now_ms: u64) -> Result<usize, SlackDedupError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now_i64 = u64_to_i64(now_ms);
        let removed_keys = conn.execute(
            "DELETE FROM slack_dedup_keys WHERE expires_at_ms <= ?1",
            params![now_i64],
        )?;
        let removed_spent = conn.execute(
            "DELETE FROM slack_spent_sends WHERE expires_at_ms <= ?1",
            params![now_i64],
        )?;
        Ok(removed_keys + removed_spent)
    }

    /// Number of currently live (unexpired) dedup keys at `now_ms`.
    pub fn active_count(&self, now_ms: u64) -> Result<usize, SlackDedupError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM slack_dedup_keys WHERE expires_at_ms > ?1",
            params![u64_to_i64(now_ms)],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }
}

fn configure_connection(conn: &Connection, wal: bool) -> Result<(), rusqlite::Error> {
    if wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    conn.pragma_update(None, "busy_timeout", 5000)?;
    Ok(())
}

fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_dedup_keys (
            connection_id TEXT NOT NULL,
            key_kind TEXT NOT NULL,
            key_value TEXT NOT NULL,
            seen_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, key_kind, key_value)
        );
        CREATE INDEX IF NOT EXISTS idx_slack_dedup_expires
            ON slack_dedup_keys (expires_at_ms);
        CREATE TABLE IF NOT EXISTS slack_spent_sends (
            connection_id TEXT NOT NULL,
            channel_id TEXT NOT NULL,
            slack_message_ts TEXT NOT NULL,
            outbox_id TEXT,
            recorded_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, channel_id, slack_message_ts)
        );
        CREATE INDEX IF NOT EXISTS idx_slack_spent_sends_expires
            ON slack_spent_sends (expires_at_ms);",
    )
}

fn key_is_live(
    conn: &Connection,
    connection_id: &str,
    key_kind: &str,
    key_value: &str,
    now_ms: i64,
) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT 1 FROM slack_dedup_keys
         WHERE connection_id = ?1 AND key_kind = ?2 AND key_value = ?3 AND expires_at_ms > ?4
         LIMIT 1",
    )?;
    let mut rows = stmt.query(params![connection_id, key_kind, key_value, now_ms])?;
    Ok(rows.next()?.is_some())
}

fn upsert_key(
    conn: &Connection,
    connection_id: &str,
    key_kind: &str,
    key_value: &str,
    seen_at_ms: i64,
    expires_at_ms: i64,
) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT OR REPLACE INTO slack_dedup_keys
            (connection_id, key_kind, key_value, seen_at_ms, expires_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            connection_id,
            key_kind,
            key_value,
            seen_at_ms,
            expires_at_ms
        ],
    )?;
    Ok(())
}

fn classify_match(
    event_seen: bool,
    client_msg_seen: bool,
    message_key_seen: bool,
) -> Option<DedupMatchKind> {
    match (event_seen, client_msg_seen, message_key_seen) {
        (false, false, false) => None,
        (true, false, false) => Some(DedupMatchKind::EventId),
        (false, true, false) => Some(DedupMatchKind::ClientMsgId),
        (false, false, true) => Some(DedupMatchKind::MessageKey),
        (true, true, false) => Some(DedupMatchKind::Both),
        (true, false, true) | (false, true, true) | (true, true, true) => {
            Some(DedupMatchKind::Multiple)
        }
    }
}

fn u64_to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}
