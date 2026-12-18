//! Legacy `hot-shell:v1` JSON snapshot decoder and strict durable payload schema validators
//! (`NoteOutboxRow` and `QueuedThreadMessageSchema`).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::Value as JsonValue;

use crate::error::CacheError;
use crate::kv::external::{ExternalOpGuard, open_readonly_preserving_sidecars};
use crate::kv::{KvDurability, KvWrite, MAX_KV_VALUE_BYTES};
use crate::legacy_import::sources::{MAX_LEGACY_FILE_BYTES, MAX_LEGACY_FILES, StagedLegacyImport};
use crate::shell_cards::{MAX_SHELL_CARD_JSON_BYTES, ShellCardUpsert};

pub(crate) fn open_standalone_readonly(path: &Path) -> Result<Connection, CacheError> {
    let conn = open_readonly_preserving_sidecars(path)?;
    conn.busy_timeout(Duration::from_millis(50))?;
    conn.pragma_update(None, "query_only", true)?;
    conn.pragma_update(None, "mmap_size", 0)?;
    Ok(conn)
}

/// Encodes a composite `(environment_id, sub_key)` identity unambiguously as a JSON 2-tuple
/// matching `packages/goat2-client/runtime/notes/outbox.ts:noteOutboxKey`.
pub(crate) fn encode_composite_key(
    environment_id: &str,
    sub_key: &str,
) -> Result<String, CacheError> {
    serde_json::to_string(&[environment_id, sub_key])
        .map_err(|err| CacheError::InvalidInput(format!("failed to encode composite key: {err}")))
}

/// Lists all non-internal SQLite user tables (`type = 'table' AND name NOT LIKE 'sqlite_%'`).
pub(crate) fn list_user_tables(conn: &Connection) -> Result<HashSet<String>, CacheError> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(row?);
    }
    Ok(out)
}

/// Verifies that `table` (a trusted static legacy table name) contains every column in `required`.
pub(crate) fn verify_table_columns(
    conn: &Connection,
    table: &str,
    required: &[&str],
) -> Result<(), CacheError> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut cols = HashSet::new();
    for row in rows {
        cols.insert(row?);
    }
    for &col in required {
        if !cols.contains(col) {
            return Err(CacheError::InvalidInput(format!(
                "legacy table {table:?} is missing required column {col:?}; refusing cutover"
            )));
        }
    }
    Ok(())
}

fn validate_sent_edit_fields(
    obj: &serde_json::Map<String, JsonValue>,
    context: &str,
) -> Result<(), CacheError> {
    if !matches!(obj.get("body"), Some(JsonValue::String(_))) {
        return Err(CacheError::InvalidInput(format!(
            "{context} missing/invalid string \"body\"; refusing incomplete cutover"
        )));
    }
    if !matches!(obj.get("localUpdatedAt"), Some(JsonValue::Number(_))) {
        return Err(CacheError::InvalidInput(format!(
            "{context} missing/invalid number \"localUpdatedAt\"; refusing incomplete cutover"
        )));
    }
    match obj.get("baseRevision") {
        Some(JsonValue::Null) => {}
        Some(JsonValue::String(s)) if !s.is_empty() => {}
        _ => {
            return Err(CacheError::InvalidInput(format!(
                "{context} missing/invalid \"baseRevision\" (expected null or non-empty string); refusing incomplete cutover"
            )));
        }
    }
    if let Some(status) = obj.get("status")
        && !matches!(status, JsonValue::String(s) if !s.is_empty())
    {
        return Err(CacheError::InvalidInput(format!(
            "{context} has invalid optional \"status\"; refusing incomplete cutover"
        )));
    }
    Ok(())
}

/// Validates a `note_outbox` JSON payload against `NoteOutboxRow` (`packages/goat2-client/runtime/notes/outbox.ts`)
/// including identity consistency against SQLite `(environment_id, path)` and nested `current`/`inFlight`.
pub(crate) fn validate_note_outbox_payload(
    env_id: &str,
    note_path: &str,
    raw: &str,
) -> Result<(), CacheError> {
    let ctx = format!("legacy note_outbox ({env_id:?}, {note_path:?})");
    let parsed: JsonValue = serde_json::from_str(raw).map_err(|err| {
        CacheError::InvalidInput(format!(
            "{ctx} has invalid JSON ({err}); refusing incomplete cutover"
        ))
    })?;
    let Some(obj) = parsed.as_object() else {
        return Err(CacheError::InvalidInput(format!(
            "{ctx} must be a JSON object; refusing incomplete cutover"
        )));
    };
    match obj.get("environmentId").and_then(JsonValue::as_str) {
        Some(s) if s == env_id => {}
        _ => {
            return Err(CacheError::InvalidInput(format!(
                "{ctx} payload environmentId does not match SQLite row identity; refusing incomplete cutover"
            )));
        }
    }
    match obj.get("path").and_then(JsonValue::as_str) {
        Some(s) if s == note_path => {}
        _ => {
            return Err(CacheError::InvalidInput(format!(
                "{ctx} payload path does not match SQLite row identity; refusing incomplete cutover"
            )));
        }
    }
    validate_sent_edit_fields(obj, &ctx)?;
    if !matches!(
        obj.get("state").and_then(JsonValue::as_str),
        Some("pending" | "conflict")
    ) {
        return Err(CacheError::InvalidInput(format!(
            "{ctx} missing/invalid \"state\" (expected \"pending\"|\"conflict\"); refusing incomplete cutover"
        )));
    }
    match obj.get("current") {
        Some(JsonValue::Null) => {}
        Some(JsonValue::Object(cur)) => {
            let valid_cur = matches!(cur.get("path").and_then(JsonValue::as_str), Some(s) if !s.is_empty())
                && matches!(cur.get("title"), Some(JsonValue::String(_)))
                && matches!(cur.get("body"), Some(JsonValue::String(_)))
                && matches!(cur.get("revision").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
            if !valid_cur {
                return Err(CacheError::InvalidInput(format!(
                    "{ctx} has malformed \"current\" note document; refusing incomplete cutover"
                )));
            }
        }
        _ => {
            return Err(CacheError::InvalidInput(format!(
                "{ctx} missing/invalid \"current\"; refusing incomplete cutover"
            )));
        }
    }
    match obj.get("inFlight") {
        Some(JsonValue::Null) => {}
        Some(JsonValue::Object(inflight)) => {
            validate_sent_edit_fields(inflight, &format!("{ctx}.inFlight"))?;
        }
        _ => {
            return Err(CacheError::InvalidInput(format!(
                "{ctx} missing/invalid \"inFlight\"; refusing incomplete cutover"
            )));
        }
    }
    Ok(())
}

fn validate_composer_attachment(att: &JsonValue, file_name: &str) -> Result<(), CacheError> {
    let Some(obj) = att.as_object() else {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} contains non-object attachment; refusing incomplete cutover"
        )));
    };
    for field in ["id", "name", "mimeType"] {
        if !matches!(obj.get(field), Some(JsonValue::String(_))) {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox file {file_name:?} attachment missing string {field:?}; refusing incomplete cutover"
            )));
        }
    }
    if !matches!(obj.get("sizeBytes").and_then(JsonValue::as_f64), Some(n) if n.is_finite() && n >= 0.0)
    {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} attachment missing valid \"sizeBytes\"; refusing incomplete cutover"
        )));
    }
    match obj.get("type").and_then(JsonValue::as_str) {
        Some("image") => {
            if !matches!(obj.get("previewUri"), Some(JsonValue::String(_))) {
                return Err(CacheError::InvalidInput(format!(
                    "legacy thread-outbox file {file_name:?} image attachment missing \"previewUri\"; refusing incomplete cutover"
                )));
            }
            let has_file =
                matches!(obj.get("fileUri").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
            let has_data =
                matches!(obj.get("dataUrl").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
            if !has_file && !has_data {
                return Err(CacheError::InvalidInput(format!(
                    "legacy thread-outbox file {file_name:?} image attachment lacks fileUri/dataUrl; refusing incomplete cutover"
                )));
            }
            Ok(())
        }
        Some("file") => {
            if !matches!(obj.get("fileUri"), Some(JsonValue::String(_))) {
                return Err(CacheError::InvalidInput(format!(
                    "legacy thread-outbox file {file_name:?} file attachment missing \"fileUri\"; refusing incomplete cutover"
                )));
            }
            Ok(())
        }
        _ => Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} attachment has invalid \"type\"; refusing incomplete cutover"
        ))),
    }
}

/// Validates a `thread-outbox/*.json` file against `QueuedThreadMessageSchema`
/// (`apps/mobile/src/state/thread-outbox-model.ts:64-87`) and `DraftComposerAttachmentSchema`.
pub(crate) fn validate_queued_thread_message_payload(
    file_name: &str,
    raw: &str,
) -> Result<(), CacheError> {
    let parsed: JsonValue = serde_json::from_str(raw).map_err(|err| {
        CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} contains invalid JSON ({err}); refusing incomplete cutover"
        ))
    })?;
    let Some(obj) = parsed.as_object() else {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} must be a JSON object; refusing incomplete cutover"
        )));
    };
    let version = obj.get("schemaVersion").and_then(JsonValue::as_i64);
    if !matches!(version, Some(1..=4)) {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} missing/invalid schemaVersion (expected 1..=4); refusing incomplete cutover"
        )));
    }
    for field in [
        "environmentId",
        "threadId",
        "messageId",
        "commandId",
        "createdAt",
    ] {
        if !matches!(obj.get(field).and_then(JsonValue::as_str), Some(s) if !s.is_empty()) {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox file {file_name:?} missing/invalid {field:?}; refusing incomplete cutover"
            )));
        }
    }
    if !matches!(obj.get("text"), Some(JsonValue::String(_))) {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} missing/invalid string \"text\"; refusing incomplete cutover"
        )));
    }
    let Some(attachments) = obj.get("attachments").and_then(JsonValue::as_array) else {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} missing/invalid array \"attachments\"; refusing incomplete cutover"
        )));
    };
    for att in attachments {
        validate_composer_attachment(att, file_name)?;
    }
    Ok(())
}

/// Decodes `hot-shell:v1` JSON snapshot. Fails closed on corrupt snapshot JSON or malformed
/// `composerDrafts` containers so user drafts cannot be lost when legacy files are cleaned up.
pub(crate) fn decode_hot_shell_snapshot(
    raw: &str,
    fallback_ts: i64,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let parsed: JsonValue = serde_json::from_str(raw).map_err(|err| {
        CacheError::InvalidInput(format!(
            "legacy hot-shell:v1 snapshot contains invalid JSON ({err}); refusing incomplete cutover"
        ))
    })?;
    let Some(root) = parsed.as_object() else {
        return Err(CacheError::InvalidInput(
            "legacy hot-shell:v1 snapshot must be a JSON object; refusing incomplete cutover"
                .into(),
        ));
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

    if let Some(drafts_val) = root.get("composerDrafts")
        && !drafts_val.is_null()
    {
        let Some(drafts) = drafts_val.as_object() else {
            return Err(CacheError::InvalidInput(
                "legacy hot-shell:v1 composerDrafts must be a JSON object; refusing incomplete cutover".into(),
            ));
        };
        for (draft_key, draft_val) in drafts {
            let Some(text) = draft_val.as_str() else {
                return Err(CacheError::InvalidInput(format!(
                    "legacy composer draft {draft_key:?} is not a string; refusing incomplete cutover"
                )));
            };
            if text.is_empty() {
                continue;
            }
            if draft_key.is_empty() {
                return Err(CacheError::InvalidInput(
                    "legacy composerDrafts contains non-empty draft under empty key; refusing incomplete cutover".into(),
                ));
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

pub(crate) fn stage_thread_outbox_dir(
    dir: &Path,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)? {
        if let Some(g) = guard {
            g.check_cancelled()?;
        }
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        if paths.len() >= MAX_LEGACY_FILES {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox directory exceeds MAX_LEGACY_FILES ({MAX_LEGACY_FILES}); refusing incomplete cutover"
            )));
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.file_type().is_file() {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox entry {} is not a regular file; refusing incomplete cutover",
                path.display()
            )));
        }
        if meta.len() > MAX_LEGACY_FILE_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox file {} ({} bytes) exceeds MAX_LEGACY_FILE_BYTES; refusing incomplete cutover",
                path.display(),
                meta.len()
            )));
        }
        paths.push(path);
    }
    paths.sort();
    for path in paths {
        if let Some(g) = guard {
            g.check_cancelled()?;
        }
        let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox filename {} is not valid UTF-8",
                path.display()
            )));
        };
        let raw = fs::read_to_string(&path)?;
        if raw.len() > MAX_KV_VALUE_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox file {file_name:?} exceeds MAX_KV_VALUE_BYTES"
            )));
        }
        validate_queued_thread_message_payload(file_name, &raw)?;
        staged.push_kv(KvWrite {
            namespace: "thread_outbox".to_owned(),
            key: file_name.to_owned(),
            value: raw,
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: now_ms,
        })?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(path.to_string_lossy().into_owned());
        staged.imported_outbox_entries += 1;
    }
    Ok(())
}
