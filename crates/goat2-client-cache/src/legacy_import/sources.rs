//! Read-only staging readers for legacy RN databases (`goat-hot-shell.db`, `goat-client.db`),
//! file-based outbox (`thread-outbox/*.json`), and App Group entries.
//!
//! Legacy databases are opened strictly with `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON`
//! and are NEVER mutated or deleted during import.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::error::CacheError;
use crate::kv::{KvDurability, KvWrite, MAX_KV_VALUE_BYTES, is_protected_durable};
use crate::legacy_import::CleanupManifest;
use crate::shell_cards::{MAX_SHELL_CARD_JSON_BYTES, ShellCardUpsert};

/// Maximum legacy SQLite rows read per table to bound memory during one-time cutover.
pub const MAX_LEGACY_ROWS: usize = 10_000;
/// Maximum legacy outbox JSON files read from `thread-outbox/`.
pub const MAX_LEGACY_FILES: usize = 1_000;
/// Maximum single legacy outbox JSON file size (1 MiB).
pub const MAX_LEGACY_FILE_BYTES: u64 = 1024 * 1024;

const RETIRED_PART12_KEY: &str = "goat.mobile.part12.v1";
const LEGACY_HOT_SHELL_SNAPSHOT_KEY: &str = "hot-shell:v1";
const LEGACY_CATALOG_METADATA_KEY: &str = "goat.catalog.metadata.v2";

/// One App Group key-value item supplied by the native host for one-time cutover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppGroupEntry {
    pub key: String,
    pub value: String,
}

/// Optional filesystem locations and host-supplied App Group entries for legacy cutover.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyImportSources {
    pub hot_shell_db_path: Option<PathBuf>,
    pub client_db_path: Option<PathBuf>,
    pub thread_outbox_dir: Option<PathBuf>,
    pub app_group_entries: Vec<AppGroupEntry>,
}

/// In-memory staged legacy payload produced strictly by read-only reads before taking any write
/// lock on `shell-store.sqlite`.
#[derive(Clone, Debug, Default)]
pub struct StagedLegacyImport {
    pub kv_writes: Vec<KvWrite>,
    pub shell_cards: Vec<ShellCardUpsert>,
    pub imported_kv_entries: u64,
    pub imported_shell_cards: u64,
    pub imported_outbox_entries: u64,
    pub imported_drafts: u64,
    pub cleanup_manifest: CleanupManifest,
}

/// Stages all available legacy RN sources into memory using strictly read-only file/DB opens.
pub fn stage_legacy_sources(
    sources: &LegacyImportSources,
    now_ms: i64,
) -> Result<StagedLegacyImport, CacheError> {
    let mut staged = StagedLegacyImport::default();

    if let Some(hot_shell_path) = &sources.hot_shell_db_path
        && hot_shell_path.is_file()
    {
        stage_hot_shell_db(hot_shell_path, now_ms, &mut staged)?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(hot_shell_path.to_string_lossy().into_owned());
    }

    if let Some(client_db_path) = &sources.client_db_path
        && client_db_path.is_file()
    {
        stage_client_db(client_db_path, now_ms, &mut staged)?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(client_db_path.to_string_lossy().into_owned());
    }

    if let Some(outbox_dir) = &sources.thread_outbox_dir
        && outbox_dir.is_dir()
    {
        stage_thread_outbox_dir(outbox_dir, now_ms, &mut staged)?;
    }

    for entry in &sources.app_group_entries {
        if entry.key.is_empty() || entry.value.len() > MAX_KV_VALUE_BYTES {
            continue;
        }
        staged.kv_writes.push(KvWrite {
            namespace: "app_group".to_owned(),
            key: entry.key.clone(),
            value: entry.value.clone(),
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: now_ms,
        });
        staged
            .cleanup_manifest
            .app_group_keys
            .push(entry.key.clone());
        staged.imported_kv_entries += 1;
    }

    Ok(staged)
}

fn open_legacy_readonly(path: &Path) -> Result<Connection, CacheError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(50))?;
    conn.pragma_update(None, "query_only", true)?;
    Ok(conn)
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, CacheError> {
    let found: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    Ok(found > 0)
}

fn stage_hot_shell_db(
    path: &Path,
    now_ms: i64,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let conn = open_legacy_readonly(path)?;
    if !table_exists(&conn, "hot_shell_kv")? {
        return Ok(());
    }
    let mut stmt =
        conn.prepare("SELECT key, value, updated_at FROM hot_shell_kv ORDER BY key ASC LIMIT ?1")?;
    let rows = stmt.query_map(
        [i64::try_from(MAX_LEGACY_ROWS).unwrap_or(i64::MAX)],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )?;
    for row in rows {
        let (key, value, updated_at) = row?;
        if key.is_empty() || key == RETIRED_PART12_KEY || value.len() > MAX_KV_VALUE_BYTES {
            continue;
        }
        if key == LEGACY_HOT_SHELL_SNAPSHOT_KEY {
            decode_hot_shell_snapshot(&value, updated_at.max(now_ms), staged);
        }
        let (namespace, durability) = if key == LEGACY_CATALOG_METADATA_KEY {
            ("catalog", KvDurability::Durable)
        } else if is_protected_durable("legacy_kv", &key) {
            ("legacy_kv", KvDurability::Durable)
        } else {
            ("legacy_kv", KvDurability::Volatile)
        };
        staged.kv_writes.push(KvWrite {
            namespace: namespace.to_owned(),
            key,
            value,
            durability,
            expires_at_ms: None,
            updated_at_ms: updated_at,
        });
        staged.imported_kv_entries += 1;
    }
    Ok(())
}

fn decode_hot_shell_snapshot(raw: &str, fallback_ts: i64, staged: &mut StagedLegacyImport) {
    let Ok(JsonValue::Object(root)) = serde_json::from_str::<JsonValue>(raw) else {
        return;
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
            staged.shell_cards.push(ShellCardUpsert {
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
            });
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
            staged.shell_cards.push(ShellCardUpsert {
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
            });
            staged.imported_shell_cards += 1;
        }
    }

    if let Some(JsonValue::Object(drafts)) = root.get("composerDrafts") {
        for (draft_key, draft_val) in drafts {
            let Some(text) = draft_val.as_str() else {
                continue;
            };
            if draft_key.is_empty() || text.is_empty() || text.len() > MAX_KV_VALUE_BYTES {
                continue;
            }
            staged.kv_writes.push(KvWrite {
                namespace: "composer_drafts".to_owned(),
                key: draft_key.clone(),
                value: text.to_owned(),
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: saved_at,
            });
            staged.imported_drafts += 1;
        }
    }
}

fn stage_client_db(
    path: &Path,
    now_ms: i64,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let conn = open_legacy_readonly(path)?;
    let row_cap = i64::try_from(MAX_LEGACY_ROWS).unwrap_or(i64::MAX);

    if table_exists(&conn, "note_outbox")? {
        let mut stmt = conn.prepare(
            "SELECT environment_id, path, payload, updated_at
             FROM note_outbox ORDER BY updated_at ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map([row_cap], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (env_id, note_path, payload, updated_at) = row?;
            if env_id.is_empty() || note_path.is_empty() || payload.len() > MAX_KV_VALUE_BYTES {
                continue;
            }
            let key = format!("{env_id}:{note_path}");
            staged.kv_writes.push(KvWrite {
                namespace: "note_outbox".to_owned(),
                key: key.clone(),
                value: payload,
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: updated_at,
            });
            staged.cleanup_manifest.note_outbox_keys.push(key);
            staged.imported_outbox_entries += 1;
        }
    }

    if table_exists(&conn, "client_preferences")? {
        let mut stmt =
            conn.prepare("SELECT payload, updated_at FROM client_preferences LIMIT 1")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (payload, updated_at) = row?;
            if payload.len() > MAX_KV_VALUE_BYTES {
                continue;
            }
            staged.kv_writes.push(KvWrite {
                namespace: "preferences".to_owned(),
                key: "client_preferences".to_owned(),
                value: payload,
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: updated_at,
            });
            staged.imported_kv_entries += 1;
        }
    }

    if table_exists(&conn, "shell_cache_rows")? {
        let mut stmt = conn.prepare(
            "SELECT environment_id, row_key, payload, updated_at
             FROM shell_cache_rows ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([row_cap], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (env_id, row_key, payload, updated_at) = row?;
            if env_id.is_empty() || row_key.is_empty() || payload.len() > MAX_KV_VALUE_BYTES {
                continue;
            }
            staged.kv_writes.push(KvWrite {
                namespace: "legacy_shell_rows".to_owned(),
                key: format!("{env_id}:{row_key}"),
                value: payload,
                durability: KvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: updated_at.max(now_ms),
            });
            staged.imported_kv_entries += 1;
        }
    }

    Ok(())
}

fn stage_thread_outbox_dir(
    dir: &Path,
    now_ms: i64,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        // Reject symlinks and non-regular files to prevent symlink traversal.
        let meta = fs::symlink_metadata(&path)?;
        if !meta.file_type().is_file() || meta.len() > MAX_LEGACY_FILE_BYTES {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    for path in paths.into_iter().take(MAX_LEGACY_FILES) {
        let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let raw = fs::read_to_string(&path)?;
        if raw.len() > MAX_KV_VALUE_BYTES {
            continue;
        }
        // Validate JSON syntax before accepting into durable outbox storage.
        if serde_json::from_str::<JsonValue>(&raw).is_err() {
            continue;
        }
        staged.kv_writes.push(KvWrite {
            namespace: "thread_outbox".to_owned(),
            key: file_name.to_owned(),
            value: raw,
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: now_ms,
        });
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(path.to_string_lossy().into_owned());
        staged.imported_outbox_entries += 1;
    }
    Ok(())
}
