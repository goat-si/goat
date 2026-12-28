//! Durable multi-row SQLite WAL store for Discord connections, 24h inbound dedup, and pinned
//! conversations (`<data_dir>/channels/discord/state.sqlite`).
//!
//! User links & 5-attempt lockout link codes live in `auth_store.rs`; the fenced outbox ledger
//! lives in `outbox_store.rs` and both are re-exported here.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{
    BotId, ChannelAuthMode, ChannelBotBinding, ChannelConnectionMode, ChannelScope, RuntimeMode,
};
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

pub use super::auth_store::{
    DISCORD_LINK_CODE_TTL_MS, DISCORD_LINK_LOCKOUT_MS, DISCORD_LINK_MAX_ATTEMPTS,
    IssuedDiscordLinkCode, LinkedDiscordUser, RedeemLinkOutcome,
};
pub use super::outbox_store::{
    DISCORD_OUTBOX_BASE_BACKOFF_MS, DISCORD_OUTBOX_DEFAULT_MAX_ATTEMPTS,
    DISCORD_OUTBOX_MAX_BACKOFF_MS, DISCORD_OUTBOX_TERMINAL_RETENTION_MS,
    DiscordOutboxEnqueueOutcome, DiscordOutboxEnqueueRequest, DiscordOutboxEntry,
    DiscordOutboxStatus,
};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1_000;
const SQLITE_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const MAINTENANCE_WRITE_INTERVAL: u64 = 128;
/// Most expired dedup keys one clean-up deletes: it runs while an inbound message holds the store. More than the writes between
/// two clean-ups, so a backlog still shrinks.
pub(super) const DEDUP_PRUNE_LIMIT: i64 = 1_000;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;

/// Inbound deduplication retention window: 24 hours.
pub const DISCORD_DEDUP_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// Non-secret persisted row in `discord_connections`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedDiscordConnection {
    pub connection_id: String,
    pub mode: ChannelConnectionMode,
    pub enabled: bool,
    pub guild_id: Option<String>,
    pub guild_name: Option<String>,
    pub bot_user_id: Option<String>,
    pub bot_handle: Option<String>,
    pub auth_mode: ChannelAuthMode,
    pub unlinked_runtime_mode_ceiling: RuntimeMode,
    pub channel_scope: ChannelScope,
    pub allowed_scope_ids: Vec<String>,
    pub bot_bindings: Vec<ChannelBotBinding>,
    pub last_error: Option<String>,
    pub remote_revoke_warning: Option<String>,
}

/// Kind of key recorded in `discord_dedup_keys`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscordDedupKeyKind {
    MessageId,
    InteractionId,
}

impl DiscordDedupKeyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MessageId => "message_id",
            Self::InteractionId => "interaction_id",
        }
    }
}

/// Persisted conversation binding in `discord_conversations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordConversation {
    pub connection_id: String,
    pub conversation_key: String,
    pub thread_id: String,
    pub pinned_bot_id: Option<BotId>,
    pub guild_id: Option<String>,
    pub channel_id: String,
    pub discord_thread_id: Option<String>,
    pub notified_seq: u64,
    pub created_at_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum DiscordStoreError {
    #[error("stale lease fence {provided} (highest observed: {highest})")]
    StaleLeaseFence { provided: u64, highest: u64 },
    #[error("outbox entry not found: {0}")]
    OutboxNotFound(String),
    #[error("outbox entry {outbox_id} is in terminal status {status}")]
    OutboxTerminal { outbox_id: String, status: String },
    #[error("invalid store input: {0}")]
    InvalidInput(String),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// Unified durable SQLite WAL store backing `<data_dir>/channels/discord/state.sqlite`.
pub struct DiscordStateStore {
    conn: Mutex<Connection>,
    writes_since_maintenance: AtomicU64,
    dedup_writes_since_prune: AtomicU64,
}

impl DiscordStateStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DiscordStoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        configure_sqlite_connection(&conn, true)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            writes_since_maintenance: AtomicU64::new(0),
            dedup_writes_since_prune: AtomicU64::new(0),
        })
    }

    pub fn open_in_memory() -> Result<Self, DiscordStoreError> {
        let conn = Connection::open_in_memory()?;
        configure_sqlite_connection(&conn, false)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            writes_since_maintenance: AtomicU64::new(0),
            dedup_writes_since_prune: AtomicU64::new(0),
        })
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn maintain(&self, truncate: bool) {
        let conn = self.lock();
        maintain_sqlite(&conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    pub(super) fn maybe_maintain_locked(&self, conn: &Connection) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= MAINTENANCE_WRITE_INTERVAL {
            maintain_sqlite(conn, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    // -------------------------------------------------------------------------
    // discord_connections
    // -------------------------------------------------------------------------

    pub fn upsert_connection(
        &self,
        rec: &PersistedDiscordConnection,
    ) -> Result<(), DiscordStoreError> {
        let allowed_json = serde_json::to_string(&rec.allowed_scope_ids)?;
        let bindings_json = serde_json::to_string(&rec.bot_bindings)?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO discord_connections (
                connection_id, mode, enabled, guild_id, guild_name, bot_user_id, bot_handle,
                auth_mode, unlinked_runtime_mode_ceiling, channel_scope,
                allowed_scope_ids_json, bot_bindings_json, last_error, remote_revoke_warning
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(connection_id) DO UPDATE SET
                mode = excluded.mode,
                enabled = excluded.enabled,
                guild_id = excluded.guild_id,
                guild_name = excluded.guild_name,
                bot_user_id = excluded.bot_user_id,
                bot_handle = excluded.bot_handle,
                auth_mode = excluded.auth_mode,
                unlinked_runtime_mode_ceiling = excluded.unlinked_runtime_mode_ceiling,
                channel_scope = excluded.channel_scope,
                allowed_scope_ids_json = excluded.allowed_scope_ids_json,
                bot_bindings_json = excluded.bot_bindings_json,
                last_error = excluded.last_error,
                remote_revoke_warning = excluded.remote_revoke_warning",
            params![
                rec.connection_id,
                mode_to_str(rec.mode),
                i64::from(rec.enabled),
                rec.guild_id,
                rec.guild_name,
                rec.bot_user_id,
                rec.bot_handle,
                auth_mode_to_str(rec.auth_mode),
                runtime_mode_to_storage(&rec.unlinked_runtime_mode_ceiling),
                channel_scope_to_str(rec.channel_scope),
                allowed_json,
                bindings_json,
                rec.last_error,
                rec.remote_revoke_warning,
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    pub fn get_connection(
        &self,
        connection_id: &str,
    ) -> Result<Option<PersistedDiscordConnection>, DiscordStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, mode, enabled, guild_id, guild_name, bot_user_id, bot_handle,
                    auth_mode, unlinked_runtime_mode_ceiling, channel_scope,
                    allowed_scope_ids_json, bot_bindings_json, last_error, remote_revoke_warning
             FROM discord_connections
             WHERE connection_id = ?1",
            params![connection_id],
            |row| Ok(row_to_connection(row)),
        )
        .optional()?
        .transpose()
    }

    pub fn list_connections(&self) -> Result<Vec<PersistedDiscordConnection>, DiscordStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT connection_id, mode, enabled, guild_id, guild_name, bot_user_id, bot_handle,
                    auth_mode, unlinked_runtime_mode_ceiling, channel_scope,
                    allowed_scope_ids_json, bot_bindings_json, last_error, remote_revoke_warning
             FROM discord_connections
             ORDER BY connection_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_connection(row)?);
        }
        Ok(out)
    }

    /// Atomically deletes a connection and purges its local links, link codes, attempts, dedup
    /// keys, conversations, and outbox rows.
    pub fn purge_connection(&self, connection_id: &str) -> Result<bool, DiscordStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for sql in [
            "DELETE FROM discord_user_links WHERE connection_id = ?1",
            "DELETE FROM discord_link_codes WHERE connection_id = ?1",
            "DELETE FROM discord_link_attempts WHERE connection_id = ?1",
            "DELETE FROM discord_dedup_keys WHERE connection_id = ?1",
            "DELETE FROM discord_conversations WHERE connection_id = ?1",
            "DELETE FROM discord_outbox WHERE connection_id = ?1",
        ] {
            tx.execute(sql, params![connection_id])?;
        }
        crate::link_revocation::forget_connection(&tx, connection_id)?;
        let removed = tx.execute(
            "DELETE FROM discord_connections WHERE connection_id = ?1",
            params![connection_id],
        )?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok(removed > 0)
    }

    // -------------------------------------------------------------------------
    // discord_dedup_keys (24h TTL)
    // -------------------------------------------------------------------------

    pub fn is_duplicate_key(
        &self,
        connection_id: &str,
        kind: DiscordDedupKeyKind,
        value: &str,
        now_ms: u64,
    ) -> Result<bool, DiscordStoreError> {
        let value = value.trim();
        if value.is_empty() {
            return Ok(false);
        }
        let conn = self.lock();
        let exists = conn
            .query_row(
                "SELECT 1 FROM discord_dedup_keys
                 WHERE connection_id = ?1 AND key_kind = ?2 AND key_value = ?3
                   AND expires_at_ms > ?4
                 LIMIT 1",
                params![
                    connection_id.trim(),
                    kind.as_str(),
                    value,
                    u64_to_i64(now_ms)
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        Ok(exists)
    }

    pub fn record_dedup_key(
        &self,
        connection_id: &str,
        kind: DiscordDedupKeyKind,
        value: &str,
        now_ms: u64,
    ) -> Result<(), DiscordStoreError> {
        let value = value.trim();
        if value.is_empty() {
            return Ok(());
        }
        let expires_at = now_ms.saturating_add(DISCORD_DEDUP_TTL_MS);
        let conn = self.lock();
        conn.execute(
            "INSERT OR REPLACE INTO discord_dedup_keys (
                connection_id, key_kind, key_value, seen_at_ms, expires_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                connection_id.trim(),
                kind.as_str(),
                value,
                u64_to_i64(now_ms),
                u64_to_i64(expires_at),
            ],
        )?;
        self.maybe_prune_expired_dedup_keys_locked(&conn, now_ms);
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    /// Removes expired dedup keys once per [`MAINTENANCE_WRITE_INTERVAL`] dedup writes, as Slack does. Counted apart from
    /// the other writes, so they cannot use up its turn. Best effort: a failure never blocks an inbound message.
    fn maybe_prune_expired_dedup_keys_locked(&self, conn: &Connection, now_ms: u64) {
        let prev = self
            .dedup_writes_since_prune
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= MAINTENANCE_WRITE_INTERVAL {
            let _ = conn.execute(
                "DELETE FROM discord_dedup_keys WHERE rowid IN (
                    SELECT rowid FROM discord_dedup_keys WHERE expires_at_ms <= ?1 LIMIT ?2
                 )",
                params![u64_to_i64(now_ms), DEDUP_PRUNE_LIMIT],
            );
            self.dedup_writes_since_prune.store(0, Ordering::Relaxed);
        }
    }

    // -------------------------------------------------------------------------
    // discord_conversations
    // -------------------------------------------------------------------------

    pub fn insert_or_get_conversation(
        &self,
        conv: &DiscordConversation,
    ) -> Result<DiscordConversation, DiscordStoreError> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR IGNORE INTO discord_conversations (
                connection_id, conversation_key, thread_id, pinned_bot_id,
                guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                conv.connection_id,
                conv.conversation_key,
                conv.thread_id,
                conv.pinned_bot_id.as_ref().map(BotId::as_str),
                conv.guild_id,
                conv.channel_id,
                conv.discord_thread_id,
                u64_to_i64(conv.notified_seq),
                u64_to_i64(conv.created_at_ms),
            ],
        )?;
        let stored = conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms
             FROM discord_conversations
             WHERE connection_id = ?1 AND conversation_key = ?2",
            params![conv.connection_id, conv.conversation_key],
            row_to_conversation,
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(stored)
    }

    /// Replaces or inserts a conversation binding for `(connection_id, conversation_key)`,
    /// resetting `notified_seq`, `pinned_bot_id`, and `created_at_ms` (used by `/new`).
    pub fn upsert_conversation(
        &self,
        conv: &DiscordConversation,
    ) -> Result<DiscordConversation, DiscordStoreError> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR REPLACE INTO discord_conversations (
                connection_id, conversation_key, thread_id, pinned_bot_id,
                guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                conv.connection_id,
                conv.conversation_key,
                conv.thread_id,
                conv.pinned_bot_id.as_ref().map(BotId::as_str),
                conv.guild_id,
                conv.channel_id,
                conv.discord_thread_id,
                u64_to_i64(conv.notified_seq),
                u64_to_i64(conv.created_at_ms),
            ],
        )?;
        let stored = conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms
             FROM discord_conversations
             WHERE connection_id = ?1 AND conversation_key = ?2",
            params![conv.connection_id, conv.conversation_key],
            row_to_conversation,
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(stored)
    }

    /// Removes a conversation row by `thread_id` (used to roll back pre-registered turns on failure).
    pub fn delete_conversation_by_thread(
        &self,
        thread_id: &str,
    ) -> Result<bool, DiscordStoreError> {
        let conn = self.lock();
        let removed = conn.execute(
            "DELETE FROM discord_conversations WHERE thread_id = ?1",
            params![thread_id],
        )?;
        Ok(removed > 0)
    }

    /// Bounded list of direct-message conversations for a connection.
    pub fn list_dm_conversations(
        &self,
        connection_id: &str,
        limit: usize,
    ) -> Result<Vec<DiscordConversation>, DiscordStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT connection_id, conversation_key, thread_id, pinned_bot_id, guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms FROM discord_conversations WHERE connection_id = ?1 AND guild_id IS NULL ORDER BY created_at_ms DESC LIMIT ?2")?;
        let rows = stmt.query_map(
            params![connection_id, limit.min(1000) as i64],
            row_to_conversation,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_conversation_by_key(
        &self,
        connection_id: &str,
        conversation_key: &str,
    ) -> Result<Option<DiscordConversation>, DiscordStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms
             FROM discord_conversations
             WHERE connection_id = ?1 AND conversation_key = ?2",
            params![connection_id, conversation_key],
            row_to_conversation,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn get_conversation_by_thread(
        &self,
        thread_id: &str,
    ) -> Result<Option<DiscordConversation>, DiscordStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    guild_id, channel_id, discord_thread_id, notified_seq, created_at_ms
             FROM discord_conversations
             WHERE thread_id = ?1",
            params![thread_id],
            row_to_conversation,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn advance_notified_seq(&self, thread_id: &str, seq: u64) -> Result<(), DiscordStoreError> {
        let conn = self.lock();
        conn.execute(
            "UPDATE discord_conversations SET notified_seq = ?2
             WHERE thread_id = ?1 AND notified_seq < ?2",
            params![thread_id, u64_to_i64(seq)],
        )?;
        Ok(())
    }
}

fn row_to_connection(row: &Row<'_>) -> Result<PersistedDiscordConnection, DiscordStoreError> {
    let mode_raw: String = row.get(1)?;
    let enabled_int: i64 = row.get(2)?;
    let auth_raw: String = row.get(7)?;
    let ceiling_raw: String = row.get(8)?;
    let scope_raw: String = row.get(9)?;
    let allowed_raw: String = row.get(10)?;
    let bindings_raw: String = row.get(11)?;

    Ok(PersistedDiscordConnection {
        connection_id: row.get(0)?,
        mode: str_to_mode(&mode_raw),
        enabled: enabled_int != 0,
        guild_id: row.get(3)?,
        guild_name: row.get(4)?,
        bot_user_id: row.get(5)?,
        bot_handle: row.get(6)?,
        auth_mode: str_to_auth_mode(&auth_raw),
        unlinked_runtime_mode_ceiling: runtime_mode_from_storage(&ceiling_raw),
        channel_scope: str_to_channel_scope(&scope_raw),
        allowed_scope_ids: serde_json::from_str(&allowed_raw)?,
        bot_bindings: serde_json::from_str(&bindings_raw)?,
        last_error: row.get(12)?,
        remote_revoke_warning: row.get(13)?,
    })
}

fn row_to_conversation(row: &Row<'_>) -> rusqlite::Result<DiscordConversation> {
    let pinned: Option<String> = row.get(3)?;
    let notified: i64 = row.get(7)?;
    let created: i64 = row.get(8)?;
    Ok(DiscordConversation {
        connection_id: row.get(0)?,
        conversation_key: row.get(1)?,
        thread_id: row.get(2)?,
        pinned_bot_id: pinned.filter(|s| !s.is_empty()).map(BotId::new),
        guild_id: row.get(4)?,
        channel_id: row.get(5)?,
        discord_thread_id: row.get(6)?,
        notified_seq: i64_to_u64(notified),
        created_at_ms: i64_to_u64(created),
    })
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    crate::link_revocation::init_schema(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS discord_connections (
            connection_id TEXT PRIMARY KEY,
            mode TEXT NOT NULL,
            enabled INTEGER NOT NULL,
            guild_id TEXT,
            guild_name TEXT,
            bot_user_id TEXT,
            bot_handle TEXT,
            auth_mode TEXT NOT NULL,
            unlinked_runtime_mode_ceiling TEXT NOT NULL,
            channel_scope TEXT NOT NULL,
            allowed_scope_ids_json TEXT NOT NULL,
            bot_bindings_json TEXT NOT NULL,
            last_error TEXT,
            remote_revoke_warning TEXT
        );
        CREATE TABLE IF NOT EXISTS discord_user_links (
            connection_id TEXT NOT NULL,
            external_user_id TEXT NOT NULL,
            account_id TEXT NOT NULL,
            runtime_mode_ceiling TEXT NOT NULL DEFAULT 'full-access',
            display_name TEXT,
            linked_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, external_user_id)
        );
        CREATE TABLE IF NOT EXISTS discord_link_codes (
            code_hash TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            account_id TEXT NOT NULL,
            runtime_mode_ceiling TEXT NOT NULL DEFAULT 'full-access',
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            consumed_at_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_discord_link_codes_conn
            ON discord_link_codes (connection_id, expires_at_ms);
        CREATE TABLE IF NOT EXISTS discord_link_attempts (
            connection_id TEXT NOT NULL,
            external_user_id TEXT NOT NULL,
            failed_attempts INTEGER NOT NULL,
            locked_until_ms INTEGER,
            last_attempt_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, external_user_id)
        );
        CREATE TABLE IF NOT EXISTS discord_dedup_keys (
            connection_id TEXT NOT NULL,
            key_kind TEXT NOT NULL,
            key_value TEXT NOT NULL,
            seen_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, key_kind, key_value)
        );
        CREATE INDEX IF NOT EXISTS idx_discord_dedup_expires
            ON discord_dedup_keys (expires_at_ms);
        CREATE TABLE IF NOT EXISTS discord_conversations (
            connection_id TEXT NOT NULL,
            conversation_key TEXT NOT NULL,
            thread_id TEXT NOT NULL UNIQUE,
            pinned_bot_id TEXT,
            guild_id TEXT,
            channel_id TEXT NOT NULL,
            discord_thread_id TEXT,
            notified_seq INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, conversation_key)
        );
        CREATE TABLE IF NOT EXISTS discord_outbox (
            outbox_id TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            lease_seq INTEGER NOT NULL,
            channel_id TEXT NOT NULL,
            discord_thread_id TEXT,
            reply_to_message_id TEXT,
            target_external_user_id TEXT,
            text TEXT NOT NULL,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL,
            max_attempts INTEGER NOT NULL,
            next_attempt_at_ms INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            last_error TEXT,
            discord_message_id TEXT,
            UNIQUE (connection_id, idempotency_key)
        );
        CREATE INDEX IF NOT EXISTS idx_discord_outbox_due
            ON discord_outbox (connection_id, status, next_attempt_at_ms);
        CREATE TABLE IF NOT EXISTS discord_outbox_fences (
            connection_id TEXT PRIMARY KEY,
            highest_lease_seq INTEGER NOT NULL
        );",
    )
}

pub(crate) fn configure_sqlite_connection(conn: &Connection, wal: bool) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    let journal = wal.then(|| Journal::prepare(conn, "discord")).transpose()?;
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current != 2 {
        if page_count == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        } else {
            let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
            if page_count.saturating_mul(page_size) <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
                conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
                let _ = conn.execute_batch("VACUUM;");
            }
        }
    }
    if let Some(journal) = journal {
        journal.apply(conn, "NORMAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        conn.pragma_update(None, "journal_size_limit", SQLITE_JOURNAL_SIZE_LIMIT_BYTES)?;
    }
    Ok(())
}

fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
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
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
    }
}

fn mode_to_str(mode: ChannelConnectionMode) -> &'static str {
    match mode {
        ChannelConnectionMode::OAuthManaged => "oauthManaged",
        ChannelConnectionMode::Byob => "byob",
    }
}

fn str_to_mode(raw: &str) -> ChannelConnectionMode {
    match raw.trim() {
        "oauthManaged" => ChannelConnectionMode::OAuthManaged,
        _ => ChannelConnectionMode::Byob,
    }
}

fn auth_mode_to_str(mode: ChannelAuthMode) -> &'static str {
    match mode {
        ChannelAuthMode::Linked => "linked",
        ChannelAuthMode::Workspace => "workspace",
    }
}

fn str_to_auth_mode(raw: &str) -> ChannelAuthMode {
    match raw.trim() {
        "workspace" => ChannelAuthMode::Workspace,
        _ => ChannelAuthMode::Linked,
    }
}

fn channel_scope_to_str(scope: ChannelScope) -> &'static str {
    match scope {
        ChannelScope::All => "all",
        ChannelScope::Listed => "listed",
    }
}

fn str_to_channel_scope(raw: &str) -> ChannelScope {
    match raw.trim() {
        "listed" => ChannelScope::Listed,
        _ => ChannelScope::All,
    }
}

pub(crate) fn runtime_mode_to_storage(mode: &RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
        RuntimeMode::Unknown(_) => "approval-required",
    }
}

pub(crate) fn runtime_mode_from_storage(raw: &str) -> RuntimeMode {
    match raw.trim() {
        "approval-required" => RuntimeMode::ApprovalRequired,
        "auto-accept-edits" => RuntimeMode::AutoAcceptEdits,
        "auto" => RuntimeMode::Auto,
        "full-access" => RuntimeMode::FullAccess,
        _ => RuntimeMode::ApprovalRequired,
    }
}

pub(super) fn u64_to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

pub(super) fn i64_to_u64(value: i64) -> u64 {
    value.max(0) as u64
}
