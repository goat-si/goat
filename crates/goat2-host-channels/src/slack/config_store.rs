//! Durable SQLite persistence for non-secret Slack connection configuration metadata.
//!
//! Secrets (`app_token`, `bot_token`, `signing_secret`) are never stored here; their presence
//! flags are recomputed live from `SecretStore`.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    RuntimeMode, SlackAuthMode, SlackBotBinding, SlackChannelScope, SlackDeliveryError,
    SlackToolOptIns,
};
use rusqlite::{Connection, Row, params};

use super::auth::{canonicalize_persisted_slack_bot_bindings, canonicalize_slack_channel_ids};

/// Non-secret persisted Slack connection record stored in `slack_connections`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedSlackConnection {
    pub connection_id: String,
    pub enabled: bool,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub bot_user_id: Option<String>,
    pub auth_mode: SlackAuthMode,
    pub unlinked_runtime_mode_ceiling: RuntimeMode,
    pub channel_scope: SlackChannelScope,
    pub allowed_channel_ids: Vec<String>,
    pub bot_bindings: Vec<SlackBotBinding>,
    pub last_error: Option<String>,
    pub last_delivery_error: Option<SlackDeliveryError>,
    /// Slack tool opt-ins (`tool_opt_ins_json`, added later: a row without it reads all off).
    pub tool_opt_ins: SlackToolOptIns,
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
    writes_since_maintenance: AtomicU64,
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
        super::configure_sqlite_connection(&conn, true)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    pub fn open_in_memory() -> Result<Self, SlackConfigStoreError> {
        let conn = Connection::open_in_memory()?;
        super::configure_sqlite_connection(&conn, false)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls concurrent writers on `SQLITE_BUSY`.
    pub fn maintain(&self, truncate: bool) {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    fn maybe_maintain_locked(&self, conn: &Connection) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= super::SLACK_MAINTENANCE_WRITE_INTERVAL {
            super::maintain_sqlite(conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    /// Metadata writes keep the current opt-ins so a stale status update cannot restore a grant.
    pub fn upsert(&self, record: &PersistedSlackConnection) -> Result<(), SlackConfigStoreError> {
        self.upsert_settings(record, None)
    }

    /// Only an explicit settings change replaces the opt-ins. Commit both in one statement.
    pub(super) fn upsert_settings(
        &self,
        record: &PersistedSlackConnection,
        opt_ins: Option<&SlackToolOptIns>,
    ) -> Result<(), SlackConfigStoreError> {
        let opt_ins_json = opt_ins.map(serde_json::to_string).transpose()?;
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
            "INSERT INTO slack_connections (
                connection_id, enabled, team_id, bot_user_id, auth_mode,
                unlinked_runtime_mode_ceiling, channel_scope,
                allowed_channel_ids_json, bot_bindings_json,
                last_error, last_delivery_error_json, team_name, tool_opt_ins_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(connection_id) DO UPDATE SET
                enabled = excluded.enabled, team_id = excluded.team_id,
                bot_user_id = excluded.bot_user_id, auth_mode = excluded.auth_mode,
                unlinked_runtime_mode_ceiling = excluded.unlinked_runtime_mode_ceiling,
                channel_scope = excluded.channel_scope,
                allowed_channel_ids_json = excluded.allowed_channel_ids_json,
                bot_bindings_json = excluded.bot_bindings_json,
                last_error = excluded.last_error,
                last_delivery_error_json = excluded.last_delivery_error_json,
                team_name = excluded.team_name,
                tool_opt_ins_json = COALESCE(excluded.tool_opt_ins_json, slack_connections.tool_opt_ins_json)",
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
                record.team_name,
                opt_ins_json,
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    /// Writes the Slack tool opt-ins of a saved connection (the row must exist).
    pub fn set_tool_opt_ins(
        &self,
        connection_id: &str,
        opt_ins: &SlackToolOptIns,
    ) -> Result<(), SlackConfigStoreError> {
        let json = serde_json::to_string(opt_ins)?;
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let updated = conn.execute(
            "UPDATE slack_connections SET tool_opt_ins_json = ?2 WHERE connection_id = ?1",
            params![connection_id, json],
        )?;
        if updated != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        self.maybe_maintain_locked(&conn);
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
                    last_error, last_delivery_error_json, tool_opt_ins_json, team_name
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

    /// Removes one persisted Slack connection row by `connection_id`.
    pub fn delete(&self, connection_id: &str) -> Result<bool, SlackConfigStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "DELETE FROM slack_room_names WHERE connection_id = ?1",
            params![connection_id],
        )?;
        let removed = conn.execute(
            "DELETE FROM slack_connections WHERE connection_id = ?1",
            params![connection_id],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(removed > 0)
    }

    /// Saves the name of a room of a saved connection, and keeps the newest `limit` of all. A removed
    /// connection keeps none.
    pub(super) fn keep_room_name(
        &self,
        connection_id: &str,
        channel_id: &str,
        name: &str,
        learned_at_ms: u64,
        limit: usize,
    ) -> Result<(), SlackConfigStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "INSERT INTO slack_room_names (connection_id, channel_id, name, learned_at_ms)
             SELECT ?1, ?2, ?3, ?4
             WHERE EXISTS (SELECT 1 FROM slack_connections WHERE connection_id = ?1)
             ON CONFLICT(connection_id, channel_id) DO UPDATE SET
                name = excluded.name, learned_at_ms = excluded.learned_at_ms",
            params![connection_id, channel_id, name, learned_at_ms as i64],
        )?;
        // A host that never restarts keeps no more than one that does.
        conn.execute(
            "DELETE FROM slack_room_names WHERE rowid IN
                (SELECT rowid FROM slack_room_names ORDER BY learned_at_ms DESC LIMIT -1 OFFSET ?1)",
            params![limit as i64],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    /// The newest saved room names as (connection, channel, name, learned at). Drops those from
    /// before `since_ms`.
    pub(super) fn room_names(
        &self,
        since_ms: u64,
        limit: usize,
    ) -> Result<Vec<(String, String, String, u64)>, SlackConfigStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "DELETE FROM slack_room_names WHERE learned_at_ms < ?1",
            params![since_ms as i64],
        )?;
        let mut stmt = conn.prepare(
            "SELECT connection_id, channel_id, name, learned_at_ms FROM slack_room_names
             ORDER BY learned_at_ms DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let at: i64 = row.get(3)?;
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, at.max(0) as u64))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_connections (
            connection_id TEXT PRIMARY KEY,
            enabled INTEGER NOT NULL,
            team_id TEXT,
            team_name TEXT,
            bot_user_id TEXT,
            auth_mode TEXT NOT NULL,
            unlinked_runtime_mode_ceiling TEXT NOT NULL,
            channel_scope TEXT NOT NULL,
            allowed_channel_ids_json TEXT NOT NULL,
            bot_bindings_json TEXT NOT NULL,
            last_error TEXT,
            last_delivery_error_json TEXT
        );
        CREATE TABLE IF NOT EXISTS slack_room_names (
            connection_id TEXT NOT NULL,
            channel_id TEXT NOT NULL,
            name TEXT NOT NULL,
            learned_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, channel_id)
        );",
    )?;
    if !conn
        .prepare("SELECT 1 FROM pragma_table_info('slack_connections') WHERE name = 'team_name'")?
        .exists([])?
    {
        conn.execute_batch("ALTER TABLE slack_connections ADD COLUMN team_name TEXT;")?;
    }
    // Added with the Slack tool opt-ins; an older table gets the column, its rows read all off.
    let has_opt_ins = conn
        .prepare(
            "SELECT 1 FROM pragma_table_info('slack_connections') WHERE name = 'tool_opt_ins_json'",
        )?
        .exists([])?;
    if !has_opt_ins {
        conn.execute_batch("ALTER TABLE slack_connections ADD COLUMN tool_opt_ins_json TEXT;")?;
    }
    Ok(())
}

fn row_to_record(row: &Row<'_>) -> Result<PersistedSlackConnection, SlackConfigStoreError> {
    let enabled_int: i64 = row.get(1)?;
    let auth_mode_raw: String = row.get(4)?;
    let ceiling_raw: String = row.get(5)?;
    let scope_raw: String = row.get(6)?;
    let allowed_raw: String = row.get(7)?;
    let bindings_raw: String = row.get(8)?;
    let delivery_error_raw: Option<String> = row.get(10)?;
    let opt_ins_raw: Option<String> = row.get(11)?;

    let auth_mode: SlackAuthMode = serde_json::from_str(&auth_mode_raw)?;
    let unlinked_runtime_mode_ceiling: RuntimeMode = serde_json::from_str(&ceiling_raw)?;
    let channel_scope: SlackChannelScope = serde_json::from_str(&scope_raw)?;
    let allowed_channel_ids = canonicalize_slack_channel_ids(serde_json::from_str(&allowed_raw)?);
    let bot_bindings =
        canonicalize_persisted_slack_bot_bindings(serde_json::from_str(&bindings_raw)?);
    let last_delivery_error: Option<SlackDeliveryError> = delivery_error_raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    let tool_opt_ins: SlackToolOptIns = opt_ins_raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();

    Ok(PersistedSlackConnection {
        connection_id: row.get(0)?,
        enabled: enabled_int != 0,
        team_id: row.get(2)?,
        team_name: row.get(12)?,
        bot_user_id: row.get(3)?,
        auth_mode,
        unlinked_runtime_mode_ceiling,
        channel_scope,
        allowed_channel_ids,
        bot_bindings,
        last_error: row.get(9)?,
        last_delivery_error,
        tool_opt_ins,
    })
}
