//! Strict legacy SQLite schema inspection and durable payload validators matching
//! `packages/contracts/src/notes.ts`, `packages/goat2-client/runtime/notes/outbox.ts`,
//! `apps/mobile/src/state/thread-outbox-model.ts`, and `apps/mobile/src/lib/composer-image-schema.ts`.

use std::collections::HashSet;

use rusqlite::Connection;
use serde_json::Value as JsonValue;

use crate::error::CacheError;

/// Lists all non-internal SQLite user tables using literal `GLOB` (`sqlite_*`) so user tables
/// like `SQLiteDocuments` are NEVER hidden by SQL `LIKE`'s `_` wildcard.
pub(crate) fn list_user_tables(conn: &Connection) -> Result<HashSet<String>, CacheError> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND lower(name) NOT GLOB 'sqlite_*'",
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

/// Matches `NoteRevision` (`^[0-9a-f]{64}$` SHA-256 lowercase hex).
fn is_note_revision(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Matches `NoteStatus` (`"idea" | "doing" | "done"`).
fn is_note_status(value: &str) -> bool {
    matches!(value, "idea" | "doing" | "done")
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
    if !matches!(obj.get("localUpdatedAt").and_then(JsonValue::as_f64), Some(n) if n.is_finite()) {
        return Err(CacheError::InvalidInput(format!(
            "{context} missing/invalid finite number \"localUpdatedAt\"; refusing incomplete cutover"
        )));
    }
    match obj.get("baseRevision") {
        Some(JsonValue::Null) => {}
        Some(JsonValue::String(s)) if is_note_revision(s) => {}
        _ => {
            return Err(CacheError::InvalidInput(format!(
                "{context} missing/invalid \"baseRevision\" (expected null or 64-char hex NoteRevision); refusing incomplete cutover"
            )));
        }
    }
    if let Some(status) = obj.get("status")
        && !matches!(status.as_str(), Some(s) if is_note_status(s))
    {
        return Err(CacheError::InvalidInput(format!(
            "{context} has invalid optional \"status\" (expected \"idea\"|\"doing\"|\"done\"); refusing incomplete cutover"
        )));
    }
    Ok(())
}

fn validate_note_document(
    cur: &serde_json::Map<String, JsonValue>,
    context: &str,
) -> Result<(), CacheError> {
    let valid_path =
        matches!(cur.get("path").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
    let valid_folder = matches!(cur.get("folder"), Some(JsonValue::Null))
        || matches!(cur.get("folder").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
    let valid_title = matches!(cur.get("title"), Some(JsonValue::String(_)));
    let valid_body = matches!(cur.get("body"), Some(JsonValue::String(_)));
    let valid_status =
        matches!(cur.get("status").and_then(JsonValue::as_str), Some(s) if is_note_status(s));
    let valid_updated_by = matches!(cur.get("updatedBy"), Some(JsonValue::Null))
        || matches!(
            cur.get("updatedBy").and_then(JsonValue::as_str),
            Some("user" | "agent")
        );
    let valid_revision =
        matches!(cur.get("revision").and_then(JsonValue::as_str), Some(s) if is_note_revision(s));
    let valid_updated_at =
        matches!(cur.get("updatedAt").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
    let valid_size = cur.get("size").and_then(JsonValue::as_u64).is_some();
    let valid_pinned = cur
        .get("pinned")
        .is_none_or(|v| matches!(v, JsonValue::Bool(_)));
    let valid_preview = cur
        .get("preview")
        .is_none_or(|v| matches!(v, JsonValue::String(_)));

    if !(valid_path
        && valid_folder
        && valid_title
        && valid_body
        && valid_status
        && valid_updated_by
        && valid_revision
        && valid_updated_at
        && valid_size
        && valid_pinned
        && valid_preview)
    {
        return Err(CacheError::InvalidInput(format!(
            "{context} has malformed \"current\" NoteDocument; refusing incomplete cutover"
        )));
    }

    let Some(threads) = cur.get("threads").and_then(JsonValue::as_array) else {
        return Err(CacheError::InvalidInput(format!(
            "{context} missing/invalid array \"current.threads\"; refusing incomplete cutover"
        )));
    };
    for link in threads {
        let Some(link_obj) = link.as_object() else {
            return Err(CacheError::InvalidInput(format!(
                "{context} has non-object entry in \"current.threads\"; refusing incomplete cutover"
            )));
        };
        let ok_tid = matches!(link_obj.get("threadId").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
        let ok_host = matches!(link_obj.get("host"), Some(JsonValue::Null))
            || matches!(link_obj.get("host").and_then(JsonValue::as_str), Some(s) if !s.trim().is_empty());
        let ok_res = link_obj.contains_key("lastResult");
        if !(ok_tid && ok_host && ok_res) {
            return Err(CacheError::InvalidInput(format!(
                "{context} has malformed NoteThreadLink in \"current.threads\"; refusing incomplete cutover"
            )));
        }
    }

    if let Some(related_val) = cur.get("related") {
        let Some(related) = related_val.as_array() else {
            return Err(CacheError::InvalidInput(format!(
                "{context} has non-array \"current.related\"; refusing incomplete cutover"
            )));
        };
        for item in related {
            let Some(ref_obj) = item.as_object() else {
                return Err(CacheError::InvalidInput(format!(
                    "{context} has non-object entry in \"current.related\"; refusing incomplete cutover"
                )));
            };
            let ok_tid = matches!(ref_obj.get("threadId").and_then(JsonValue::as_str), Some(s) if !s.is_empty());
            let ok_host = matches!(ref_obj.get("host"), Some(JsonValue::Null))
                || matches!(ref_obj.get("host").and_then(JsonValue::as_str), Some(s) if !s.trim().is_empty());
            if !(ok_tid && ok_host) {
                return Err(CacheError::InvalidInput(format!(
                    "{context} has malformed NoteThreadRef in \"current.related\"; refusing incomplete cutover"
                )));
            }
        }
    }
    Ok(())
}

/// Validates a `note_outbox` JSON payload against `NoteOutboxRow` including SQLite row identity
/// consistency and nested `NoteDocument` / `SentEdit` contracts.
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
    if obj.get("environmentId").and_then(JsonValue::as_str) != Some(env_id) {
        return Err(CacheError::InvalidInput(format!(
            "{ctx} payload environmentId does not match SQLite row identity; refusing incomplete cutover"
        )));
    }
    if obj.get("path").and_then(JsonValue::as_str) != Some(note_path) {
        return Err(CacheError::InvalidInput(format!(
            "{ctx} payload path does not match SQLite row identity; refusing incomplete cutover"
        )));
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
        Some(JsonValue::Object(cur)) => validate_note_document(cur, &ctx)?,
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
    if let Some(v) = obj.get("uploadedAttachmentId")
        && !matches!(v, JsonValue::String(_))
    {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} attachment has non-string \"uploadedAttachmentId\"; refusing incomplete cutover"
        )));
    }
    if let Some(v) = obj.get("uploadEnvironmentId")
        && !matches!(v.as_str(), Some(s) if !s.is_empty())
    {
        return Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} attachment has invalid \"uploadEnvironmentId\"; refusing incomplete cutover"
        )));
    }
    match obj.get("type").and_then(JsonValue::as_str) {
        Some("image") => {
            if !matches!(obj.get("previewUri"), Some(JsonValue::String(_))) {
                return Err(CacheError::InvalidInput(format!(
                    "legacy thread-outbox file {file_name:?} image attachment missing \"previewUri\"; refusing incomplete cutover"
                )));
            }
            let has_file = match obj.get("fileUri") {
                None => false,
                Some(JsonValue::String(s)) if !s.is_empty() => true,
                _ => {
                    return Err(CacheError::InvalidInput(format!(
                        "legacy thread-outbox file {file_name:?} image attachment has invalid \"fileUri\"; refusing incomplete cutover"
                    )));
                }
            };
            let has_data = match obj.get("dataUrl") {
                None => false,
                Some(JsonValue::String(s)) if !s.is_empty() => true,
                _ => {
                    return Err(CacheError::InvalidInput(format!(
                        "legacy thread-outbox file {file_name:?} image attachment has invalid \"dataUrl\"; refusing incomplete cutover"
                    )));
                }
            };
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
            if let Some(src) = obj.get("source")
                && src
                    .as_object()
                    .and_then(|o| o.get("_tag"))
                    .and_then(JsonValue::as_str)
                    != Some("pasted-text")
            {
                return Err(CacheError::InvalidInput(format!(
                    "legacy thread-outbox file {file_name:?} file attachment has invalid \"source\"; refusing incomplete cutover"
                )));
            }
            Ok(())
        }
        _ => Err(CacheError::InvalidInput(format!(
            "legacy thread-outbox file {file_name:?} attachment has invalid \"type\"; refusing incomplete cutover"
        ))),
    }
}

/// Validates a `thread-outbox/*.json` file against `QueuedThreadMessageSchema` and `DraftComposerAttachmentSchema`.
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
    if !matches!(
        obj.get("schemaVersion").and_then(JsonValue::as_i64),
        Some(1..=4)
    ) {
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
