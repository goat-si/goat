//! Legacy `hot-shell:v1` JSON snapshot decoder and standalone sidecar-preserving readonly DB opener.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value as JsonValue;

use crate::error::CacheError;
use crate::kv::{KvDurability, KvWrite, MAX_KV_VALUE_BYTES};
use crate::legacy_import::sources::StagedLegacyImport;
use crate::shell_cards::{MAX_SHELL_CARD_JSON_BYTES, ShellCardUpsert};

pub(crate) fn open_standalone_readonly(path: &Path) -> Result<Connection, CacheError> {
    let mut wal = path.as_os_str().to_os_string();
    wal.push(OsStr::new("-wal"));
    let has_wal = fs::metadata(PathBuf::from(wal))
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    let conn = if !has_wal && let Some(utf8) = path.to_str() {
        let mut uri = String::with_capacity(utf8.len() + 32);
        uri.push_str("file:");
        for ch in utf8.chars() {
            match ch {
                '?' => uri.push_str("%3F"),
                '#' => uri.push_str("%23"),
                '%' => uri.push_str("%25"),
                '\\' => uri.push('/'),
                other => uri.push(other),
            }
        }
        uri.push_str("?mode=ro&immutable=1");
        Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )?
    } else {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?
    };
    conn.busy_timeout(Duration::from_millis(50))?;
    conn.pragma_update(None, "query_only", true)?;
    conn.pragma_update(None, "mmap_size", 0)?;
    Ok(conn)
}

pub(crate) fn decode_hot_shell_snapshot(
    raw: &str,
    fallback_ts: i64,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let Ok(JsonValue::Object(root)) = serde_json::from_str::<JsonValue>(raw) else {
        return Ok(());
    };
    let saved_at = root
        .get("savedAt")
        .and_then(JsonValue::as_i64)
        .unwrap_or(fallback_ts);

    if let Some(JsonValue::Array(cards)) = root.get("cards") {
        for card in cards {
            let Some(obj) = card.as_object() else {
                continue;
            };
            let env_id = obj
                .get("environmentId")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            let thread_id = obj
                .get("threadId")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            if env_id.is_empty() || thread_id.is_empty() {
                continue;
            }
            let Ok(json_blob) = serde_json::to_string(card) else {
                continue;
            };
            if json_blob.len() > MAX_SHELL_CARD_JSON_BYTES {
                continue;
            }
            staged.push_card(ShellCardUpsert {
                environment_id: env_id.to_owned(),
                thread_id: thread_id.to_owned(),
                kind: "thread".to_owned(),
                title: obj
                    .get("title")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_owned(),
                subtitle: obj
                    .get("preview")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_owned(),
                project_id: obj
                    .get("projectId")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_owned(),
                status: obj
                    .get("status")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("idle")
                    .to_owned(),
                owned: true,
                unread_count: 0,
                sort_ts_ms: obj
                    .get("updatedAtMs")
                    .and_then(JsonValue::as_i64)
                    .unwrap_or(saved_at),
                json_blob,
            })?;
            staged.imported_shell_cards += 1;
        }
    }

    if let Some(JsonValue::Array(bots)) = root.get("pinnedBots") {
        for bot in bots {
            let Some(obj) = bot.as_object() else {
                continue;
            };
            let env_id = obj
                .get("environmentId")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            let bot_id = obj.get("botId").and_then(JsonValue::as_str).unwrap_or("");
            if env_id.is_empty() || bot_id.is_empty() {
                continue;
            }
            let Ok(json_blob) = serde_json::to_string(bot) else {
                continue;
            };
            if json_blob.len() > MAX_SHELL_CARD_JSON_BYTES {
                continue;
            }
            let pinned = obj
                .get("pinned")
                .and_then(JsonValue::as_bool)
                .unwrap_or(true);
            let unread = obj
                .get("unreadCount")
                .and_then(JsonValue::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0);
            staged.push_card(ShellCardUpsert {
                environment_id: env_id.to_owned(),
                thread_id: format!("bot:{bot_id}"),
                kind: "bot".to_owned(),
                title: obj
                    .get("name")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(bot_id)
                    .to_owned(),
                subtitle: String::new(),
                project_id: String::new(),
                status: if pinned { "pinned" } else { "idle" }.to_owned(),
                owned: true,
                unread_count: unread,
                sort_ts_ms: saved_at,
                json_blob,
            })?;
            staged.imported_shell_cards += 1;
        }
    }

    if let Some(JsonValue::Object(drafts)) = root.get("composerDrafts") {
        for (draft_key, draft_val) in drafts {
            let Some(text) = draft_val.as_str() else {
                return Err(CacheError::InvalidInput(format!(
                    "legacy composer draft {draft_key:?} is not a string; refusing incomplete cutover"
                )));
            };
            if draft_key.is_empty() || text.is_empty() {
                continue;
            }
            if text.len() > MAX_KV_VALUE_BYTES {
                return Err(CacheError::InvalidInput(format!(
                    "legacy composer draft {draft_key:?} exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover"
                )));
            }
            staged.push_kv(KvWrite {
                namespace: "composer_drafts".to_owned(),
                key: draft_key.clone(),
                value: text.to_owned(),
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: saved_at,
            })?;
            staged.imported_drafts += 1;
        }
    }
    Ok(())
}
