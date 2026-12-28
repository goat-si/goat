//! Multi-row SQLite WAL persistence for Telegram connections, linked users, single-use link
//! codes with 5-attempt lockout, 24h dedup, forum-topic conversations, and fenced outbox
//! (`<data_dir>/channels/telegram/state.sqlite`).

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    BotId, ChannelAuthMode, ChannelBotBinding, ChannelConnectionMode, ChannelScope, RuntimeMode,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::format::normalize_message_thread_id;

/// Single-use link code validity window (15 minutes).
pub const TELEGRAM_LINK_CODE_TTL_MS: u64 = crate::link_revocation::MAX_LINK_CODE_TTL_MS;
/// Maximum consecutive failed link-code redemption attempts before lockout.
pub const TELEGRAM_LINK_MAX_ATTEMPTS: u32 = 5;
/// Lockout duration after reaching [`TELEGRAM_LINK_MAX_ATTEMPTS`] failed attempts (15 minutes).
pub const TELEGRAM_LINK_LOCKOUT_MS: u64 = 15 * 60 * 1000;
/// Deduplication retention window for `update_id` and `callback_query_id` (24 hours).
pub const TELEGRAM_DEDUP_TTL_MS: u64 = 24 * 60 * 60 * 1000;
/// Most expired dedup keys one clean-up deletes: it runs while an inbound message holds the store. More than the writes between
/// two clean-ups, so a backlog still shrinks.
pub(super) const DEDUP_PRUNE_LIMIT: i64 = 1_000;
/// Default maximum outbox delivery attempts before `dead_letter`.
pub const TELEGRAM_OUTBOX_DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Retention window for terminal outbox entries (7 days).
pub const TELEGRAM_OUTBOX_TERMINAL_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

const DEDUP_KIND_UPDATE_ID: &str = "update_id";
const DEDUP_KIND_CALLBACK_QUERY_ID: &str = "callback_query_id";

/// Non-secret persisted Telegram connection metadata in `telegram_connections`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedTelegramConnection {
    pub connection_id: String,
    pub mode: ChannelConnectionMode,
    pub enabled: bool,
    pub bot_id: Option<String>,
    pub bot_username: Option<String>,
    pub chat_id: Option<String>,
    pub chat_title: Option<String>,
    pub auth_mode: ChannelAuthMode,
    pub unlinked_runtime_mode_ceiling: RuntimeMode,
    pub channel_scope: ChannelScope,
    pub allowed_scope_ids: Vec<String>,
    pub bot_bindings: Vec<ChannelBotBinding>,
    pub polling_offset: i64,
    pub last_error: Option<String>,
    pub remote_revoke_warning: Option<String>,
}

/// Persisted link between a Telegram user and a GOAT account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramUserLink {
    pub connection_id: String,
    pub external_user_id: String,
    pub account_id: String,
    pub runtime_mode_ceiling: RuntimeMode,
    pub display_name: Option<String>,
    pub linked_at_ms: u64,
}

/// One-time link code issued for `/start <CODE>` or `link <CODE>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedTelegramLinkCode {
    pub code: String,
    pub expires_at_ms: u64,
}

/// Outcome of atomically redeeming a Telegram link code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedeemTelegramLinkOutcome {
    Linked { account_id: String },
    InvalidOrExpired { attempts_remaining: u32 },
    LockedOut { retry_after_ms: u64 },
}

/// Persisted Telegram conversation (chat or forum topic) mapped to a GOAT thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramConversation {
    pub connection_id: String,
    pub conversation_key: String,
    pub thread_id: String,
    pub pinned_bot_id: Option<BotId>,
    pub chat_id: String,
    pub message_thread_id: Option<i64>,
    pub notified_seq: u64,
    pub created_at_ms: u64,
}

/// Lifecycle state of an entry in `telegram_outbox`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelegramOutboxStatus {
    Pending,
    InFlight,
    Delivered,
    Ambiguous,
    DeadLetter,
    Failed,
}

/// Retry/backoff configuration for `telegram_outbox`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelegramOutboxConfig {
    pub max_attempts: u32,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
}

impl Default for TelegramOutboxConfig {
    fn default() -> Self {
        Self {
            max_attempts: TELEGRAM_OUTBOX_DEFAULT_MAX_ATTEMPTS,
            base_backoff_ms: 1_000,
            max_backoff_ms: 60_000,
        }
    }
}

/// Request to idempotently enqueue an outbound Telegram reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramOutboxEnqueueRequest {
    pub connection_id: String,
    pub idempotency_key: String,
    pub lease_seq: u64,
    pub chat_id: String,
    pub message_thread_id: Option<i64>,
    pub reply_to_message_id: Option<i64>,
    pub target_external_user_id: Option<String>,
    pub text: String,
    pub parse_mode: Option<String>,
    pub max_attempts: Option<u32>,
}

/// Persisted row in `telegram_outbox`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramOutboxEntry {
    pub outbox_id: String,
    pub connection_id: String,
    pub idempotency_key: String,
    pub lease_seq: u64,
    pub chat_id: String,
    pub message_thread_id: Option<i64>,
    pub reply_to_message_id: Option<i64>,
    pub target_external_user_id: Option<String>,
    pub text: String,
    pub parse_mode: Option<String>,
    pub status: TelegramOutboxStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    pub next_attempt_at_ms: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub last_error: Option<String>,
    pub telegram_message_id: Option<i64>,
}

/// Result of idempotent enqueue into `telegram_outbox`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramOutboxEnqueueOutcome {
    pub entry: TelegramOutboxEntry,
    pub created: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum TelegramConfigStoreError {
    #[error("stale lease fence {provided} (highest observed: {highest})")]
    StaleLeaseFence { provided: u64, highest: u64 },
    #[error("outbox entry not found: {0}")]
    OutboxNotFound(String),
    #[error("invalid telegram store input: {0}")]
    InvalidInput(String),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// Unified durable SQLite WAL store for the Telegram channel adapter.
pub struct TelegramConfigStore {
    pub(super) conn: Mutex<Connection>,
    pub(super) outbox_config: TelegramOutboxConfig,
    writes_since_maintenance: AtomicU64,
    dedup_writes_since_prune: AtomicU64,
}

impl TelegramConfigStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, TelegramConfigStoreError> {
        Self::open_with_outbox_config(path, TelegramOutboxConfig::default())
    }

    pub fn open_with_outbox_config(
        path: impl AsRef<Path>,
        outbox_config: TelegramOutboxConfig,
    ) -> Result<Self, TelegramConfigStoreError> {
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
            outbox_config: sanitize_outbox_config(outbox_config),
            writes_since_maintenance: AtomicU64::new(0),
            dedup_writes_since_prune: AtomicU64::new(0),
        })
    }

    pub fn open_in_memory() -> Result<Self, TelegramConfigStoreError> {
        Self::open_in_memory_with_outbox_config(TelegramOutboxConfig::default())
    }

    pub fn open_in_memory_with_outbox_config(
        outbox_config: TelegramOutboxConfig,
    ) -> Result<Self, TelegramConfigStoreError> {
        let conn = Connection::open_in_memory()?;
        super::configure_sqlite_connection(&conn, false)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            outbox_config: sanitize_outbox_config(outbox_config),
            writes_since_maintenance: AtomicU64::new(0),
            dedup_writes_since_prune: AtomicU64::new(0),
        })
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn maintain(&self, truncate: bool) {
        let conn = self.lock();
        super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    pub(super) fn maybe_maintain_locked(&self, conn: &Connection) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= super::TELEGRAM_MAINTENANCE_WRITE_INTERVAL {
            super::maintain_sqlite(conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    pub fn upsert_connection(
        &self,
        record: &PersistedTelegramConnection,
    ) -> Result<(), TelegramConfigStoreError> {
        let allowed_json = serde_json::to_string(&record.allowed_scope_ids)?;
        let bindings_json = serde_json::to_string(&record.bot_bindings)?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO telegram_connections (
                connection_id, mode, enabled, bot_id, bot_username, chat_id, chat_title,
                auth_mode, unlinked_runtime_mode_ceiling, channel_scope,
                allowed_scope_ids_json, bot_bindings_json, polling_offset,
                last_error, remote_revoke_warning
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(connection_id) DO UPDATE SET
                mode = excluded.mode, enabled = excluded.enabled, bot_id = excluded.bot_id,
                bot_username = excluded.bot_username, chat_id = excluded.chat_id,
                chat_title = excluded.chat_title, auth_mode = excluded.auth_mode,
                unlinked_runtime_mode_ceiling = excluded.unlinked_runtime_mode_ceiling,
                channel_scope = excluded.channel_scope,
                allowed_scope_ids_json = excluded.allowed_scope_ids_json,
                bot_bindings_json = excluded.bot_bindings_json,
                polling_offset = MAX(telegram_connections.polling_offset, excluded.polling_offset),
                last_error = excluded.last_error,
                remote_revoke_warning = excluded.remote_revoke_warning",
            params![
                record.connection_id,
                mode_to_str(record.mode),
                i64::from(record.enabled),
                record.bot_id,
                record.bot_username,
                record.chat_id,
                record.chat_title,
                auth_mode_to_str(record.auth_mode),
                runtime_mode_to_str(&record.unlinked_runtime_mode_ceiling),
                scope_to_str(record.channel_scope),
                allowed_json,
                bindings_json,
                record.polling_offset.max(0),
                record.last_error,
                record.remote_revoke_warning,
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    pub fn get_connection(
        &self,
        connection_id: &str,
    ) -> Result<Option<PersistedTelegramConnection>, TelegramConfigStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, mode, enabled, bot_id, bot_username, chat_id, chat_title,
                    auth_mode, unlinked_runtime_mode_ceiling, channel_scope,
                    allowed_scope_ids_json, bot_bindings_json, polling_offset,
                    last_error, remote_revoke_warning
             FROM telegram_connections WHERE connection_id = ?1",
            params![connection_id],
            row_to_connection,
        )
        .optional()?
        .transpose()
    }

    pub fn load_all_connections(
        &self,
    ) -> Result<Vec<PersistedTelegramConnection>, TelegramConfigStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT connection_id, mode, enabled, bot_id, bot_username, chat_id, chat_title,
                    auth_mode, unlinked_runtime_mode_ceiling, channel_scope,
                    allowed_scope_ids_json, bot_bindings_json, polling_offset,
                    last_error, remote_revoke_warning
             FROM telegram_connections ORDER BY connection_id ASC",
        )?;
        let rows = stmt.query_map([], row_to_connection)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Monotonically advances `polling_offset` for `connection_id` after durable update ingestion.
    pub fn commit_polling_offset(
        &self,
        connection_id: &str,
        next_offset: i64,
    ) -> Result<i64, TelegramConfigStoreError> {
        let conn = self.lock();
        conn.execute(
            "UPDATE telegram_connections SET polling_offset = MAX(polling_offset, ?2) WHERE connection_id = ?1",
            params![connection_id, next_offset.max(0)],
        )?;
        let current: Option<i64> = conn
            .query_row(
                "SELECT polling_offset FROM telegram_connections WHERE connection_id = ?1",
                params![connection_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(current.unwrap_or(0))
    }

    /// Deletes a connection and all associated local rows (links, codes, attempts, dedup,
    /// conversations, and pending outbox rows) atomically.
    pub fn delete_connection_cascade(
        &self,
        connection_id: &str,
    ) -> Result<bool, TelegramConfigStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM telegram_outbox WHERE connection_id = ?1 AND status = 'pending'",
            params![connection_id],
        )?;
        for table in [
            "telegram_user_links",
            "telegram_link_codes",
            "telegram_link_attempts",
            "telegram_dedup_keys",
            "telegram_conversations",
            "channel_link_revocations",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE connection_id = ?1"),
                params![connection_id],
            )?;
        }
        let removed = tx.execute(
            "DELETE FROM telegram_connections WHERE connection_id = ?1",
            params![connection_id],
        )?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok(removed > 0)
    }

    // -------------------------------------------------------------------------
    // telegram_dedup_keys (24h TTL on update_id and callback_query_id)
    // -------------------------------------------------------------------------

    pub fn is_duplicate_event(
        &self,
        connection_id: &str,
        update_id: Option<i64>,
        callback_query_id: Option<&str>,
        now_ms: u64,
    ) -> Result<bool, TelegramConfigStoreError> {
        let conn = self.lock();
        let now_i64 = u64_to_i64(now_ms);
        if let Some(uid) = update_id
            && dedup_key_is_live(
                &conn,
                connection_id,
                DEDUP_KIND_UPDATE_ID,
                &uid.to_string(),
                now_i64,
            )?
        {
            return Ok(true);
        }
        if let Some(cb_id) = callback_query_id.map(str::trim).filter(|s| !s.is_empty())
            && dedup_key_is_live(
                &conn,
                connection_id,
                DEDUP_KIND_CALLBACK_QUERY_ID,
                cb_id,
                now_i64,
            )?
        {
            return Ok(true);
        }
        Ok(false)
    }

    pub fn record_dedup_keys(
        &self,
        connection_id: &str,
        update_ids: impl IntoIterator<Item = i64>,
        callback_query_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), TelegramConfigStoreError> {
        let now_i64 = u64_to_i64(now_ms);
        let expires_i64 = u64_to_i64(now_ms.saturating_add(TELEGRAM_DEDUP_TTL_MS));
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for uid in update_ids {
            tx.execute(
                "INSERT OR REPLACE INTO telegram_dedup_keys
                 (connection_id, key_kind, key_value, seen_at_ms, expires_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    connection_id,
                    DEDUP_KIND_UPDATE_ID,
                    uid.to_string(),
                    now_i64,
                    expires_i64
                ],
            )?;
        }
        if let Some(cb_id) = callback_query_id.map(str::trim).filter(|s| !s.is_empty()) {
            tx.execute(
                "INSERT OR REPLACE INTO telegram_dedup_keys
                 (connection_id, key_kind, key_value, seen_at_ms, expires_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    connection_id,
                    DEDUP_KIND_CALLBACK_QUERY_ID,
                    cb_id,
                    now_i64,
                    expires_i64
                ],
            )?;
        }
        tx.commit()?;
        self.maybe_prune_expired_dedup_locked(&conn, now_ms);
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    /// Removes expired dedup keys once per [`super::TELEGRAM_MAINTENANCE_WRITE_INTERVAL`] dedup writes, as Slack does. Counted
    /// apart from the other writes, so they cannot use up its turn. Best effort: a failure never blocks an update.
    fn maybe_prune_expired_dedup_locked(&self, conn: &Connection, now_ms: u64) {
        let prev = self
            .dedup_writes_since_prune
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= super::TELEGRAM_MAINTENANCE_WRITE_INTERVAL {
            let _ = conn.execute(
                "DELETE FROM telegram_dedup_keys WHERE rowid IN (
                    SELECT rowid FROM telegram_dedup_keys WHERE expires_at_ms <= ?1 LIMIT ?2
                 )",
                params![u64_to_i64(now_ms), DEDUP_PRUNE_LIMIT],
            );
            self.dedup_writes_since_prune.store(0, Ordering::Relaxed);
        }
    }

    // -------------------------------------------------------------------------
    // telegram_conversations (forum topic (chat_id, message_thread_id) binding)
    // -------------------------------------------------------------------------

    pub fn insert_or_get_conversation(
        &self,
        conversation: &TelegramConversation,
    ) -> Result<TelegramConversation, TelegramConfigStoreError> {
        let normalized_tid = normalize_message_thread_id(conversation.message_thread_id);
        let conn = self.lock();
        conn.execute(
            "INSERT OR IGNORE INTO telegram_conversations (
                connection_id, conversation_key, thread_id, pinned_bot_id,
                chat_id, message_thread_id, notified_seq, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                conversation.connection_id,
                conversation.conversation_key,
                conversation.thread_id,
                conversation.pinned_bot_id.as_ref().map(|b| b.as_str()),
                conversation.chat_id,
                normalized_tid,
                u64_to_i64(conversation.notified_seq),
                u64_to_i64(conversation.created_at_ms),
            ],
        )?;
        conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    chat_id, message_thread_id, notified_seq, created_at_ms
             FROM telegram_conversations WHERE connection_id = ?1 AND conversation_key = ?2",
            params![conversation.connection_id, conversation.conversation_key],
            row_to_conversation,
        )
        .map_err(Into::into)
    }

    pub fn get_conversation_by_key(
        &self,
        connection_id: &str,
        conversation_key: &str,
    ) -> Result<Option<TelegramConversation>, TelegramConfigStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    chat_id, message_thread_id, notified_seq, created_at_ms
             FROM telegram_conversations WHERE connection_id = ?1 AND conversation_key = ?2",
            params![connection_id, conversation_key],
            row_to_conversation,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn get_conversation_by_thread(
        &self,
        thread_id: &str,
    ) -> Result<Option<TelegramConversation>, TelegramConfigStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    chat_id, message_thread_id, notified_seq, created_at_ms
             FROM telegram_conversations WHERE thread_id = ?1",
            params![thread_id],
            row_to_conversation,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_conversations(
        &self,
        connection_id: &str,
    ) -> Result<Vec<TelegramConversation>, TelegramConfigStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT connection_id, conversation_key, thread_id, pinned_bot_id,
                    chat_id, message_thread_id, notified_seq, created_at_ms
             FROM telegram_conversations WHERE connection_id = ?1 ORDER BY created_at_ms ASC",
        )?;
        let rows = stmt.query_map(params![connection_id], row_to_conversation)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn advance_conversation_notified_seq(
        &self,
        thread_id: &str,
        seq: u64,
    ) -> Result<(), TelegramConfigStoreError> {
        let conn = self.lock();
        conn.execute(
            "UPDATE telegram_conversations SET notified_seq = ?2 WHERE thread_id = ?1 AND notified_seq < ?2",
            params![thread_id, u64_to_i64(seq)],
        )?;
        Ok(())
    }

    pub fn delete_conversation_by_key(
        &self,
        connection_id: &str,
        conversation_key: &str,
    ) -> Result<bool, TelegramConfigStoreError> {
        let conn = self.lock();
        let removed = conn.execute(
            "DELETE FROM telegram_conversations WHERE connection_id = ?1 AND conversation_key = ?2",
            params![connection_id, conversation_key],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(removed > 0)
    }
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    crate::link_revocation::init_schema(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS telegram_connections (
            connection_id TEXT PRIMARY KEY,
            mode TEXT NOT NULL,
            enabled INTEGER NOT NULL,
            bot_id TEXT,
            bot_username TEXT,
            chat_id TEXT,
            chat_title TEXT,
            auth_mode TEXT NOT NULL,
            unlinked_runtime_mode_ceiling TEXT NOT NULL,
            channel_scope TEXT NOT NULL,
            allowed_scope_ids_json TEXT NOT NULL,
            bot_bindings_json TEXT NOT NULL,
            polling_offset INTEGER NOT NULL DEFAULT 0,
            last_error TEXT,
            remote_revoke_warning TEXT
        );
        CREATE TABLE IF NOT EXISTS telegram_user_links (
            connection_id TEXT NOT NULL,
            external_user_id TEXT NOT NULL,
            account_id TEXT NOT NULL,
            runtime_mode_ceiling TEXT NOT NULL DEFAULT 'full-access',
            display_name TEXT,
            linked_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, external_user_id)
        );
        CREATE TABLE IF NOT EXISTS telegram_link_codes (
            code_hash TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            account_id TEXT NOT NULL,
            runtime_mode_ceiling TEXT NOT NULL DEFAULT 'full-access',
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            consumed_at_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_telegram_link_codes_conn
            ON telegram_link_codes (connection_id, expires_at_ms);
        CREATE TABLE IF NOT EXISTS telegram_link_attempts (
            connection_id TEXT NOT NULL,
            external_user_id TEXT NOT NULL,
            failed_attempts INTEGER NOT NULL DEFAULT 0,
            locked_until_ms INTEGER NOT NULL DEFAULT 0,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, external_user_id)
        );
        CREATE TABLE IF NOT EXISTS telegram_dedup_keys (
            connection_id TEXT NOT NULL,
            key_kind TEXT NOT NULL,
            key_value TEXT NOT NULL,
            seen_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, key_kind, key_value)
        );
        CREATE INDEX IF NOT EXISTS idx_telegram_dedup_expires
            ON telegram_dedup_keys (expires_at_ms);
        CREATE TABLE IF NOT EXISTS telegram_conversations (
            connection_id TEXT NOT NULL,
            conversation_key TEXT NOT NULL,
            thread_id TEXT NOT NULL UNIQUE,
            pinned_bot_id TEXT,
            chat_id TEXT NOT NULL,
            message_thread_id INTEGER,
            notified_seq INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, conversation_key)
        );
        CREATE TABLE IF NOT EXISTS telegram_outbox (
            outbox_id TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            lease_seq INTEGER NOT NULL,
            chat_id TEXT NOT NULL,
            message_thread_id INTEGER,
            reply_to_message_id INTEGER,
            target_external_user_id TEXT,
            text TEXT NOT NULL,
            parse_mode TEXT,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL,
            max_attempts INTEGER NOT NULL,
            next_attempt_at_ms INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            last_error TEXT,
            telegram_message_id INTEGER,
            UNIQUE (connection_id, idempotency_key)
        );
        CREATE INDEX IF NOT EXISTS idx_telegram_outbox_due
            ON telegram_outbox (connection_id, status, next_attempt_at_ms);
        CREATE TABLE IF NOT EXISTS telegram_outbox_fences (
            connection_id TEXT PRIMARY KEY,
            highest_lease_seq INTEGER NOT NULL
        );",
    )
}

fn sanitize_outbox_config(cfg: TelegramOutboxConfig) -> TelegramOutboxConfig {
    let base = cfg.base_backoff_ms.max(1);
    TelegramOutboxConfig {
        max_attempts: cfg.max_attempts.max(1),
        base_backoff_ms: base,
        max_backoff_ms: cfg.max_backoff_ms.max(base),
    }
}

fn dedup_key_is_live(
    conn: &Connection,
    connection_id: &str,
    key_kind: &str,
    key_value: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT 1 FROM telegram_dedup_keys
         WHERE connection_id = ?1 AND key_kind = ?2 AND key_value = ?3 AND expires_at_ms > ?4 LIMIT 1",
    )?;
    let mut rows = stmt.query(params![connection_id, key_kind, key_value, now_ms])?;
    Ok(rows.next()?.is_some())
}

fn row_to_connection(
    row: &Row<'_>,
) -> rusqlite::Result<Result<PersistedTelegramConnection, TelegramConfigStoreError>> {
    let mode_raw: String = row.get(1)?;
    let enabled_int: i64 = row.get(2)?;
    let auth_raw: String = row.get(7)?;
    let ceiling_raw: String = row.get(8)?;
    let scope_raw: String = row.get(9)?;
    let allowed_raw: String = row.get(10)?;
    let bindings_raw: String = row.get(11)?;
    let record = (|| -> Result<PersistedTelegramConnection, TelegramConfigStoreError> {
        Ok(PersistedTelegramConnection {
            connection_id: row.get(0)?,
            mode: mode_from_str(&mode_raw),
            enabled: enabled_int != 0,
            bot_id: row.get(3)?,
            bot_username: row.get(4)?,
            chat_id: row.get(5)?,
            chat_title: row.get(6)?,
            auth_mode: auth_mode_from_str(&auth_raw),
            unlinked_runtime_mode_ceiling: runtime_mode_from_str(&ceiling_raw),
            channel_scope: scope_from_str(&scope_raw),
            allowed_scope_ids: serde_json::from_str(&allowed_raw)?,
            bot_bindings: serde_json::from_str(&bindings_raw)?,
            polling_offset: row.get(12)?,
            last_error: row.get(13)?,
            remote_revoke_warning: row.get(14)?,
        })
    })();
    Ok(record)
}

fn row_to_conversation(row: &Row<'_>) -> rusqlite::Result<TelegramConversation> {
    let pinned: Option<String> = row.get(3)?;
    Ok(TelegramConversation {
        connection_id: row.get(0)?,
        conversation_key: row.get(1)?,
        thread_id: row.get(2)?,
        pinned_bot_id: pinned.map(BotId::new),
        chat_id: row.get(4)?,
        message_thread_id: row.get(5)?,
        notified_seq: i64_to_u64(row.get(6)?),
        created_at_ms: i64_to_u64(row.get(7)?),
    })
}

fn mode_to_str(mode: ChannelConnectionMode) -> &'static str {
    match mode {
        ChannelConnectionMode::OAuthManaged => "oauthManaged",
        ChannelConnectionMode::Byob => "byob",
    }
}

fn mode_from_str(s: &str) -> ChannelConnectionMode {
    match s.trim() {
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

fn auth_mode_from_str(s: &str) -> ChannelAuthMode {
    match s.trim() {
        "workspace" => ChannelAuthMode::Workspace,
        _ => ChannelAuthMode::Linked,
    }
}

fn scope_to_str(scope: ChannelScope) -> &'static str {
    match scope {
        ChannelScope::All => "all",
        ChannelScope::Listed => "listed",
    }
}

fn scope_from_str(s: &str) -> ChannelScope {
    match s.trim() {
        "listed" => ChannelScope::Listed,
        _ => ChannelScope::All,
    }
}

pub(super) fn runtime_mode_to_str(mode: &RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
        RuntimeMode::Unknown(_) => "approval-required",
    }
}

pub(super) fn runtime_mode_from_str(s: &str) -> RuntimeMode {
    match s.trim() {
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
