//! Native Rust Telegram channel adapter: Bot API long-polling (`getUpdates`), 1-Click Deep-Link
//! managed bridge mode, multi-row SQLite WAL persistence, rate limiting, HTML/MarkdownV2
//! formatting, forum-topic routing, and single-leader lease fencing (`telegram.conn/<id>`).

pub mod bot_api;
mod bot_api_types;
pub mod config_store;
mod config_store_auth;
mod config_store_outbox;
pub mod format;
pub mod lease;
pub mod manager;
mod manager_inbound;
pub mod rate_limit;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_http;
pub mod turn_control;
/// A poller belongs to one credential installation, even when the ID is reused.
/// Routing-only edits replace the history window but keep the active poller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InboundOrigin {
    Managed,
    Poll(uuid::Uuid),
}

pub mod tools;
mod tools_scope;
#[cfg(test)]
mod tools_tests;
mod tools_transport;

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

pub use self::bot_api::{
    DEFAULT_TELEGRAM_API_BASE_URL, EditMessageTextRequest, InlineKeyboardButton,
    InlineKeyboardMarkup, KeyboardButton, KeyboardButtonRequestManagedBot, ManagedBotCreated,
    ManagedBotUpdated, ReplyKeyboardMarkup, SendMediaRequest, SendMessageOutcome,
    SendMessageRequest, TelegramApiError, TelegramBotApiClient, TelegramBotIdentity,
    TelegramCallbackQuery, TelegramChat, TelegramDocument, TelegramMessage, TelegramPhotoSize,
    TelegramResolvedFile, TelegramUpdate, TelegramUser,
};
pub use self::config_store::{
    PersistedTelegramConnection, RedeemTelegramLinkOutcome, TELEGRAM_DEDUP_TTL_MS,
    TELEGRAM_LINK_CODE_TTL_MS, TELEGRAM_LINK_LOCKOUT_MS, TELEGRAM_LINK_MAX_ATTEMPTS,
    TELEGRAM_OUTBOX_DEFAULT_MAX_ATTEMPTS, TELEGRAM_OUTBOX_TERMINAL_RETENTION_MS,
    TelegramConfigStore, TelegramConfigStoreError, TelegramConversation, TelegramOutboxConfig,
    TelegramOutboxEnqueueOutcome, TelegramOutboxEnqueueRequest, TelegramOutboxEntry,
    TelegramOutboxStatus, TelegramUserLink,
};
pub use self::format::{
    MARKDOWN_V2_SPECIAL_CHARS, TELEGRAM_CHUNK_CODE_POINTS, TELEGRAM_HARD_MESSAGE_LIMIT,
    TELEGRAM_START_PAYLOAD_MAX_LEN, TelegramFormatError, build_conversation_key,
    chunk_telegram_text, chunk_telegram_text_with_limit, convert_markdown_tables_to_bullets,
    escape_html, escape_markdown_v2, markdown_to_telegram_html, normalize_message_thread_id,
    parse_chat_id, parse_link_command, parse_reply_to_message_id, parse_start_payload,
    strip_telegram_html_to_plain_text, validate_reply_to_message_id,
};
pub use self::manager::{
    AcceptedTelegramInput, MANAGED_ATTACHMENT_CAPABILITY_NOTE, MANAGED_ATTACHMENT_INBOUND_NOTICE,
    TelegramAuthDenyReason, TelegramChannelManager, TelegramCompleteDeeplinkRequest,
    TelegramConfigureByobRequest, TelegramDedupKeys, TelegramInboundAttachmentMeta,
    TelegramInboundEvent, TelegramIngestOutcome, TelegramLeaseCoordinator, TelegramLeaseState,
    TelegramManagedAttachmentNotice, TelegramManagerError, TelegramOutboxFlushReport,
    TelegramRemovedConnection, TelegramUnlinkResult, TelegramUpdateRoutingRequest,
    telegram_connection_lease_key,
};
pub use self::rate_limit::{
    DEFAULT_GLOBAL_MAX_PER_SEC, DEFAULT_PER_CHAT_MIN_INTERVAL_MS, DEFAULT_PER_GROUP_MAX_PER_MIN,
    MAX_RETRY_AFTER_MS, TelegramRateLimitConfig, TelegramRateLimitError, TelegramRateLimiter,
    is_group_chat_id,
};
pub use self::turn_control::{
    DEFAULT_STOP_BUTTON_DELAY, DEFAULT_TYPING_INTERVAL, MAX_ACTIVE_TELEGRAM_TURNS,
    MAX_TYPING_DURATION, StartTelegramTurnRequest, StopCallbackOutcome, StopCallbackRequest,
    StopPrecheckOutcome, TELEGRAM_STOP_CALLBACK_PREFIX, TelegramTurnConfig, TelegramTurnTracker,
    TelegramTurnTransport, TypingSendResult, build_stop_reply_markup, empty_reply_markup,
    is_stop_callback_data,
};

pub(super) const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
pub(super) const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
pub(super) const SQLITE_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
pub(super) const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
pub(super) const TELEGRAM_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;

/// Secret store key for a Telegram BYOB connection's `@BotFather` bot token.
pub fn telegram_bot_token_secret_name(connection_id: &str) -> String {
    format!("telegram-{connection_id}-bot-token")
}

/// Matches Telegram Bot API tokens (`<digits>:<secret>`), including URL-embedded `/bot<id>:<tok>`.
static TELEGRAM_BOT_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:bot)?\d{5,16}:(?:[A-Za-z0-9_-]*[A-Za-z][A-Za-z0-9_-]{2,}|[A-Za-z0-9_-]{15,})\b",
    )
    .ok()
});

/// Redacts Telegram `<digits>:<token>` credentials, explicit connection secrets, and generic
/// secret patterns via `goat2-secret-redaction` so tokens never persist in errors or SQLite rows.
pub fn redact_telegram_error(raw: &str, extra_secrets: &[&str]) -> String {
    let replacement = goat2_secret_redaction::replacement();
    let without_exact =
        goat2_secret_redaction::redact_exact_needles(raw, extra_secrets, replacement);
    let without_tokens = match TELEGRAM_BOT_TOKEN_RE.as_ref() {
        Some(re) => re.replace_all(&without_exact, replacement),
        None => std::borrow::Cow::Borrowed(without_exact.as_str()),
    };
    goat2_secret_redaction::redact_text(&without_tokens)
}

fn configure_auto_vacuum(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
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
    if page_count.saturating_mul(page_size) <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        let _ = conn.execute_batch("VACUUM;");
    }
    Ok(())
}

pub(super) fn configure_sqlite_connection(
    conn: &rusqlite::Connection,
    wal: bool,
) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    configure_auto_vacuum(conn)?;
    if wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        conn.pragma_update(None, "journal_size_limit", SQLITE_JOURNAL_SIZE_LIMIT_BYTES)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    Ok(())
}

pub(super) fn maintain_sqlite(conn: &rusqlite::Connection, vacuum_pages: u32, truncate: bool) {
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
