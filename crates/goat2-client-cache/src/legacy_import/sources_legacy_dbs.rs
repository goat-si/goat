//! Read-only staging readers for legacy `goat-hot-shell.db` and `goat-client.db`.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::OptionalExtension;
use serde_json::Value as JsonValue;

use crate::error::CacheError;
use crate::kv::external::ExternalOpGuard;
use crate::kv::{KvDurability, KvWrite, MAX_KV_VALUE_BYTES, is_protected_durable};
use crate::legacy_import::snapshot::{decode_hot_shell_snapshot, encode_composite_key};
use crate::legacy_import::sources::{
    LEGACY_CATALOG_METADATA_KEY, LEGACY_DB_MIGRATED_MARKER_KEY, LEGACY_HOT_SHELL_SNAPSHOT_KEY,
    MAX_LEGACY_ROWS, RETIRED_PART12_KEY, StagedLegacyImport, check_cancel, open_legacy,
    row_cap_plus_one,
};
use crate::legacy_import::validate::{
    list_user_tables, validate_note_outbox_payload, verify_table_columns,
};

pub(super) fn stage_hot_shell_db(
    path: &Path,
    now_ms: i64,
    prefer_existing_conversations: bool,
    superseded_by_conversations_sentinel: bool,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let handle = open_legacy(path, guard)?;
    let conn = handle.conn();
    let tables = list_user_tables(conn)?;
    if !tables.contains("hot_shell_kv") {
        return Err(CacheError::InvalidInput(
            "hot_shell_db_path does not contain required legacy hot_shell_kv table; refusing cutover".into(),
        ));
    }
    if tables.len() != 1 {
        return Err(CacheError::InvalidInput(
            "hot_shell_db_path contains unexpected tables outside legacy hot_shell_kv schema; refusing cutover".into(),
        ));
    }
    verify_table_columns(conn, "hot_shell_kv", &["key", "value", "updated_at"])?;

    // If `conversations.sqlite` already holds RN #6443's authoritative migration completion
    // sentinel (`goat2:legacy-hot-shell-migrated:v1`), `goat-hot-shell.db` is superseded even if
    // its best-effort `goat2:legacy-migrated-to-rust:v1` marker was never stamped.
    if superseded_by_conversations_sentinel {
        return Ok(());
    }

    // Honor RN #6443's `goat2:legacy-migrated-to-rust:v1` marker: when present and non-empty,
    // `goat-hot-shell.db` has already been migrated into `conversations.sqlite` and its stale
    // rows must never be resurrected.
    let migrated_marker: Option<String> = conn
        .prepare("SELECT value FROM hot_shell_kv WHERE key = ?1 LIMIT 1")?
        .query_row([LEGACY_DB_MIGRATED_MARKER_KEY], |row| row.get(0))
        .optional()?;
    if migrated_marker.is_some_and(|v| !v.trim().is_empty()) {
        return Ok(());
    }

    let mut stmt =
        conn.prepare("SELECT key, value, updated_at FROM hot_shell_kv ORDER BY key ASC LIMIT ?1")?;
    let rows = stmt.query_map([row_cap_plus_one()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut seen_rows = 0usize;
    let mut local_seen = HashSet::new();
    for row in rows {
        check_cancel(guard)?;
        let (key, value, updated_at) = row?;
        seen_rows += 1;
        if seen_rows > MAX_LEGACY_ROWS {
            return Err(CacheError::InvalidInput(format!(
                "legacy hot_shell_kv exceeds MAX_LEGACY_ROWS ({MAX_LEGACY_ROWS}); refusing incomplete cutover"
            )));
        }
        if key == RETIRED_PART12_KEY {
            continue;
        }
        if key.is_empty() {
            return Err(CacheError::InvalidInput(
                "legacy hot_shell_kv contains empty key; refusing incomplete cutover".into(),
            ));
        }
        if value.len() > MAX_KV_VALUE_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "legacy hot_shell_kv key {key:?} exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover"
            )));
        }
        if key == LEGACY_HOT_SHELL_SNAPSHOT_KEY {
            decode_hot_shell_snapshot(
                &value,
                updated_at.max(now_ms),
                prefer_existing_conversations,
                staged,
            )?;
        }
        let (namespace, durability) = if key == LEGACY_CATALOG_METADATA_KEY {
            ("catalog", KvDurability::Durable)
        } else if is_protected_durable("legacy_kv", &key) {
            ("legacy_kv", KvDurability::Durable)
        } else {
            ("legacy_kv", KvDurability::Volatile)
        };
        if !local_seen.insert((namespace, key.clone())) {
            return Err(CacheError::InvalidInput(format!(
                "duplicate legacy hot_shell_kv identity ({namespace:?}, {key:?}); refusing cutover"
            )));
        }
        let write = KvWrite {
            namespace: namespace.to_owned(),
            key,
            value,
            durability,
            expires_at_ms: None,
            updated_at_ms: updated_at,
        };
        if prefer_existing_conversations {
            if staged.push_kv_if_absent(write)? {
                staged.imported_kv_entries += 1;
            }
        } else {
            staged.push_kv(write)?;
            staged.imported_kv_entries += 1;
        }
    }
    Ok(())
}

pub(super) fn stage_client_db(
    path: &Path,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    const ALLOWED_CLIENT_TABLES: &[&str] = &[
        "note_outbox",
        "client_preferences",
        "shell_cache_rows",
        "client_cache",
    ];
    let handle = open_legacy(path, guard)?;
    let conn = handle.conn();
    let tables = list_user_tables(conn)?;
    if tables.is_empty() {
        return Err(CacheError::InvalidInput(
            "client_db_path contains no legacy mobile client DB tables; refusing cutover".into(),
        ));
    }
    for table in &tables {
        if !ALLOWED_CLIENT_TABLES.contains(&table.as_str()) {
            return Err(CacheError::InvalidInput(format!(
                "client_db_path contains unexpected table {table:?} outside legacy client DB schema; refusing cutover"
            )));
        }
    }
    let has_note_outbox = tables.contains("note_outbox");
    let has_preferences = tables.contains("client_preferences");
    let has_shell_rows = tables.contains("shell_cache_rows");
    let has_client_cache = tables.contains("client_cache");

    if has_note_outbox {
        verify_table_columns(
            conn,
            "note_outbox",
            &["environment_id", "path", "payload", "updated_at"],
        )?;
    }
    if has_preferences {
        verify_table_columns(
            conn,
            "client_preferences",
            &["singleton", "payload", "updated_at"],
        )?;
    }
    if has_shell_rows {
        verify_table_columns(
            conn,
            "shell_cache_rows",
            &["environment_id", "row_key", "payload", "updated_at"],
        )?;
    }
    if has_client_cache {
        verify_table_columns(
            conn,
            "client_cache",
            &[
                "environment_id",
                "kind",
                "cache_key",
                "schema_version",
                "payload",
                "updated_at",
            ],
        )?;
    }

    if has_note_outbox {
        let mut stmt = conn.prepare(
            "SELECT environment_id, path, payload, updated_at
             FROM note_outbox ORDER BY updated_at ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map([row_cap_plus_one()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut count = 0usize;
        for row in rows {
            check_cancel(guard)?;
            let (env_id, note_path, payload, updated_at) = row?;
            count += 1;
            if count > MAX_LEGACY_ROWS {
                return Err(CacheError::InvalidInput(format!(
                    "legacy note_outbox exceeds MAX_LEGACY_ROWS ({MAX_LEGACY_ROWS}); refusing incomplete cutover"
                )));
            }
            if env_id.is_empty() || note_path.is_empty() {
                return Err(CacheError::InvalidInput(
                    "legacy note_outbox row has empty environment_id or path; refusing incomplete cutover".into(),
                ));
            }
            if payload.len() > MAX_KV_VALUE_BYTES {
                return Err(CacheError::InvalidInput(format!(
                    "legacy note_outbox entry ({env_id:?}, {note_path:?}) exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover"
                )));
            }
            validate_note_outbox_payload(&env_id, &note_path, &payload)?;
            let key = encode_composite_key(&env_id, &note_path)?;
            staged.push_kv(KvWrite {
                namespace: "note_outbox".to_owned(),
                key: key.clone(),
                value: payload,
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: updated_at,
            })?;
            staged.cleanup_manifest.note_outbox_keys.push(key);
            staged.imported_outbox_entries += 1;
        }
    }

    if has_preferences {
        let mut stmt =
            conn.prepare("SELECT payload, updated_at FROM client_preferences LIMIT 2")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            check_cancel(guard)?;
            let (payload, updated_at) = row?;
            if payload.len() > MAX_KV_VALUE_BYTES {
                return Err(CacheError::InvalidInput(
                    "legacy client_preferences exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover".into(),
                ));
            }
            let parsed: JsonValue = serde_json::from_str(&payload).map_err(|err| {
                CacheError::InvalidInput(format!(
                    "legacy client_preferences has invalid JSON ({err}); refusing incomplete cutover"
                ))
            })?;
            if !parsed.is_object() {
                return Err(CacheError::InvalidInput(
                    "legacy client_preferences must be a JSON object; refusing incomplete cutover"
                        .into(),
                ));
            }
            staged.push_kv(KvWrite {
                namespace: "preferences".to_owned(),
                key: "client_preferences".to_owned(),
                value: payload,
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: updated_at,
            })?;
            staged.imported_kv_entries += 1;
        }
    }

    if has_shell_rows {
        let mut stmt = conn.prepare(
            "SELECT environment_id, row_key, payload, updated_at
             FROM shell_cache_rows ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([row_cap_plus_one()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut count = 0usize;
        for row in rows {
            check_cancel(guard)?;
            let (env_id, row_key, payload, updated_at) = row?;
            count += 1;
            if count > MAX_LEGACY_ROWS {
                return Err(CacheError::InvalidInput(format!(
                    "legacy shell_cache_rows exceeds MAX_LEGACY_ROWS ({MAX_LEGACY_ROWS}); refusing incomplete cutover"
                )));
            }
            if env_id.is_empty() || row_key.is_empty() || payload.len() > MAX_KV_VALUE_BYTES {
                continue;
            }
            let key = encode_composite_key(&env_id, &row_key)?;
            staged.push_kv(KvWrite {
                namespace: "legacy_shell_rows".to_owned(),
                key,
                value: payload,
                durability: KvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: updated_at.max(now_ms),
            })?;
            staged.imported_kv_entries += 1;
        }
    }

    Ok(())
}
