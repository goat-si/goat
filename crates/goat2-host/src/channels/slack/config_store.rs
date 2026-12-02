//! Durable SQLite persistence for non-secret Slack connection configuration metadata.
//!
//! Secrets (`app_token`, `bot_token`, `signing_secret`) are never stored here; their presence
//! flags are recomputed live from `SecretStore`.

use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::{
    RuntimeMode, SlackAuthMode, SlackBotBinding, SlackChannelScope, SlackDeliveryError,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

/// Non-secret persisted Slack connection record stored in `slack_connections`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedSlackConnection {
    pub connection_id: String,
    pub enabled: bool,
    pub team_id: Option<String>,
    pub bot_user_id: Option<String>,
    pub auth_mode: SlackAuthMode,
    pub unlinked_runtime_mode_ceiling: RuntimeMode,
    pub channel_scope: SlackChannelScope,
    pub allowed_channel_ids: Vec<String>,
    pub bot_bindings: Vec<SlackBotBinding>,
    pub last_error: Option<String>,
    pub last_delivery_error: Option<SlackDeliveryError>,
}

#[derive(Debug, thiserror::Error)]
pub enum SlackConfigStoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// Durable SQLite store for Slack connection metadata (`slack_connections` table).
pub struct SlackConfigStore {
    conn: Mutex<Connection>,
}

impl SlackConfigStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SlackConfigStoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn open_in_memory() -> Result<Self, SlackConfigStoreError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Inserts or replaces a connection's non-secret configuration metadata.
    pub fn upsert(&self, record: &PersistedSlackConnection) -> Result<(), SlackConfigStoreError> {
        let auth_mode_json = serde_json::to_string(&record.auth_mode)?;
        let ceiling_json = serde_json::to_string(&record.unlinked_runtime_mode_ceiling)?;
        let scope_json = serde_json::to_string(&record.channel_scope)?;
        let allowed_json = serde_json::to_string(&record.allowed_channel_ids)?;
        let bindings_json = serde_json::to_string(&record.bot_bindings)?;
        let delivery_error_json = record
            .last_delivery_error
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "INSERT OR REPLACE INTO slack_connections (
                connection_id, enabled, team_id, bot_user_id, auth_mode,
                unlinked_runtime_mode_ceiling, channel_scope,
                allowed_channel_ids_json, bot_bindings_json,
                last_error, last_delivery_error_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                record.connection_id,
                i64::from(record.enabled),
                record.team_id,
                record.bot_user_id,
                auth_mode_json,
                ceiling_json,
                scope_json,
                allowed_json,
                bindings_json,
                record.last_error,
                delivery_error_json,
            ],
        )?;
        Ok(())
    }

    /// Loads all persisted connection records ordered by `connection_id`.
    pub fn load_all(&self) -> Result<Vec<PersistedSlackConnection>, SlackConfigStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare(
            "SELECT connection_id, enabled, team_id, bot_user_id, auth_mode,
                    unlinked_runtime_mode_ceiling, channel_scope,
                    allowed_channel_ids_json, bot_bindings_json,
                    last_error, last_delivery_error_json
             FROM slack_connections
             ORDER BY connection_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_record(row)?);
        }
        Ok(out)
    }

    /// Persists a mapping from a Slack conversation `(connection_id, channel_id, root_ts)` to a
    /// GOAT `thread_id` so restarts preserve thread continuity and tracked-thread follow-ups.
    pub fn upsert_conversation_thread(
        &self,
        connection_id: &str,
        channel_id: &str,
        root_ts: &str,
        thread_id: &str,
        now_ms: u64,
    ) -> Result<(), SlackConfigStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "INSERT OR REPLACE INTO slack_conversation_threads (
                connection_id, channel_id, root_ts, thread_id, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                connection_id.trim(),
                channel_id.trim(),
                root_ts.trim(),
                thread_id.trim(),
                now_ms.min(i64::MAX as u64) as i64,
            ],
        )?;
        Ok(())
    }

    /// Looks up the persisted GOAT `thread_id` for `(connection_id, channel_id, root_ts)`.
    pub fn get_conversation_thread(
        &self,
        connection_id: &str,
        channel_id: &str,
        root_ts: &str,
    ) -> Result<Option<String>, SlackConfigStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let found = conn
            .query_row(
                "SELECT thread_id FROM slack_conversation_threads
                 WHERE connection_id = ?1 AND channel_id = ?2 AND root_ts = ?3",
                params![connection_id.trim(), channel_id.trim(), root_ts.trim()],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(found)
    }

    /// Lists up to `limit` most recently active `"<channel_id>:<root_ts>"` keys for `connection_id`
    /// so the Socket Mode sidecar routes thread follow-ups without requiring `@mention`.
    pub fn list_tracked_thread_keys(
        &self,
        connection_id: &str,
        limit: usize,
    ) -> Result<Vec<String>, SlackConfigStoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare(
            "SELECT channel_id, root_ts FROM slack_conversation_threads
             WHERE connection_id = ?1 AND root_ts != 'dm'
             ORDER BY updated_at_ms DESC
             LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![connection_id.trim(), limit as i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let channel_id: String = row.get(0)?;
            let root_ts: String = row.get(1)?;
            if !channel_id.is_empty() && !root_ts.is_empty() {
                out.push(format!("{channel_id}:{root_ts}"));
            }
        }
        Ok(out)
    }
}

fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_connections (
            connection_id TEXT PRIMARY KEY,
            enabled INTEGER NOT NULL,
            team_id TEXT,
            bot_user_id TEXT,
            auth_mode TEXT NOT NULL,
            unlinked_runtime_mode_ceiling TEXT NOT NULL,
            channel_scope TEXT NOT NULL,
            allowed_channel_ids_json TEXT NOT NULL,
            bot_bindings_json TEXT NOT NULL,
            last_error TEXT,
            last_delivery_error_json TEXT
        );
        CREATE TABLE IF NOT EXISTS slack_conversation_threads (
            connection_id TEXT NOT NULL,
            channel_id TEXT NOT NULL,
            root_ts TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, channel_id, root_ts)
        );
        CREATE INDEX IF NOT EXISTS idx_slack_conv_threads_conn
            ON slack_conversation_threads (connection_id, updated_at_ms DESC);",
    )
}

fn row_to_record(row: &Row<'_>) -> Result<PersistedSlackConnection, SlackConfigStoreError> {
    let enabled_int: i64 = row.get(1)?;
    let auth_mode_raw: String = row.get(4)?;
    let ceiling_raw: String = row.get(5)?;
    let scope_raw: String = row.get(6)?;
    let allowed_raw: String = row.get(7)?;
    let bindings_raw: String = row.get(8)?;
    let delivery_error_raw: Option<String> = row.get(10)?;

    let auth_mode: SlackAuthMode = serde_json::from_str(&auth_mode_raw)?;
    let unlinked_runtime_mode_ceiling: RuntimeMode = serde_json::from_str(&ceiling_raw)?;
    let channel_scope: SlackChannelScope = serde_json::from_str(&scope_raw)?;
    let allowed_channel_ids: Vec<String> = serde_json::from_str(&allowed_raw)?;
    let bot_bindings: Vec<SlackBotBinding> = serde_json::from_str(&bindings_raw)?;
    let last_delivery_error: Option<SlackDeliveryError> = delivery_error_raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;

    Ok(PersistedSlackConnection {
        connection_id: row.get(0)?,
        enabled: enabled_int != 0,
        team_id: row.get(2)?,
        bot_user_id: row.get(3)?,
        auth_mode,
        unlinked_runtime_mode_ceiling,
        channel_scope,
        allowed_channel_ids,
        bot_bindings,
        last_error: row.get(9)?,
        last_delivery_error,
    })
}
