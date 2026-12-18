//! Read-only staging readers for legacy RN databases (`goat-hot-shell.db`, `goat-client.db`),
//! file-based outbox (`thread-outbox/*.json`), and App Group entries.
//!
//! Legacy databases are opened strictly read-only (`immutable=1` when no non-empty `-wal` sidecar
//! exists so clean WAL DBs acquire zero new sidecars; standard `SQLITE_OPEN_READ_ONLY` when a
//! non-empty `-wal` exists so committed WAL frames are read). Any overflow, corrupt durable
//! entry, or budget overrun FAILS CLOSED so incomplete cutovers never authorize cleanup.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::error::CacheError;
use crate::kv::external::{ExternalOpGuard, TrackedExternalConn};
use crate::kv::{KvDurability, KvWrite, MAX_KV_VALUE_BYTES, is_protected_durable};
use crate::legacy_import::CleanupManifest;
use crate::legacy_import::snapshot::{decode_hot_shell_snapshot, open_standalone_readonly};
use crate::shell_cards::ShellCardUpsert;

/// Maximum legacy SQLite rows read per table before failing closed on overflow.
pub const MAX_LEGACY_ROWS: usize = 10_000;
/// Maximum legacy outbox JSON files allowed in `thread-outbox/` before failing closed.
pub const MAX_LEGACY_FILES: usize = 1_000;
/// Maximum single legacy outbox JSON file size (1 MiB).
pub const MAX_LEGACY_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum aggregate UTF-8 bytes staged in memory during one cutover (64 MiB).
pub const MAX_STAGED_IMPORT_BYTES: usize = 64 * 1024 * 1024;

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
    staged_bytes: usize,
}

impl StagedLegacyImport {
    fn account_bytes(&mut self, bytes: usize) -> Result<(), CacheError> {
        self.staged_bytes = self.staged_bytes.saturating_add(bytes);
        if self.staged_bytes > MAX_STAGED_IMPORT_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "staged legacy import exceeds MAX_STAGED_IMPORT_BYTES ({MAX_STAGED_IMPORT_BYTES}); refusing incomplete cutover"
            )));
        }
        Ok(())
    }

    pub(crate) fn push_kv(&mut self, write: KvWrite) -> Result<(), CacheError> {
        self.account_bytes(write.namespace.len() + write.key.len() + write.value.len())?;
        self.kv_writes.push(write);
        Ok(())
    }

    pub(crate) fn push_card(&mut self, card: ShellCardUpsert) -> Result<(), CacheError> {
        self.account_bytes(
            card.environment_id.len()
                + card.thread_id.len()
                + card.title.len()
                + card.subtitle.len()
                + card.json_blob.len(),
        )?;
        self.shell_cards.push(card);
        Ok(())
    }
}

enum ReadonlyHandle {
    Tracked(TrackedExternalConn),
    Standalone(Connection),
}

impl ReadonlyHandle {
    fn conn(&self) -> &Connection {
        match self {
            ReadonlyHandle::Tracked(c) => c.conn(),
            ReadonlyHandle::Standalone(c) => c,
        }
    }
}

/// Stages all available legacy RN sources into memory using strictly read-only file/DB opens.
pub fn stage_legacy_sources(
    sources: &LegacyImportSources,
    now_ms: i64,
) -> Result<StagedLegacyImport, CacheError> {
    stage_inner(sources, now_ms, None)
}

/// Suspension-tracked staging used by `SiblingShellStore::legacy_import_run`.
pub(crate) fn stage_legacy_sources_tracked(
    sources: &LegacyImportSources,
    now_ms: i64,
    guard: &ExternalOpGuard,
) -> Result<StagedLegacyImport, CacheError> {
    stage_inner(sources, now_ms, Some(guard))
}

fn check_cancel(guard: Option<&ExternalOpGuard>) -> Result<(), CacheError> {
    if let Some(g) = guard {
        g.check_cancelled()?;
    }
    Ok(())
}

fn open_legacy(path: &Path, guard: Option<&ExternalOpGuard>) -> Result<ReadonlyHandle, CacheError> {
    if let Some(g) = guard {
        return Ok(ReadonlyHandle::Tracked(g.open_readonly_sqlite(path)?));
    }
    Ok(ReadonlyHandle::Standalone(open_standalone_readonly(path)?))
}

fn stage_inner(
    sources: &LegacyImportSources,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
) -> Result<StagedLegacyImport, CacheError> {
    let mut staged = StagedLegacyImport::default();

    if let Some(hot_shell_path) = &sources.hot_shell_db_path
        && hot_shell_path.is_file()
    {
        check_cancel(guard)?;
        stage_hot_shell_db(hot_shell_path, now_ms, guard, &mut staged)?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(hot_shell_path.to_string_lossy().into_owned());
    }

    if let Some(client_db_path) = &sources.client_db_path
        && client_db_path.is_file()
    {
        check_cancel(guard)?;
        stage_client_db(client_db_path, now_ms, guard, &mut staged)?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(client_db_path.to_string_lossy().into_owned());
    }

    if let Some(outbox_dir) = &sources.thread_outbox_dir
        && outbox_dir.is_dir()
    {
        check_cancel(guard)?;
        stage_thread_outbox_dir(outbox_dir, now_ms, guard, &mut staged)?;
    }

    for entry in &sources.app_group_entries {
        check_cancel(guard)?;
        if entry.key.is_empty() {
            return Err(CacheError::InvalidInput(
                "legacy app_group entry has empty key; refusing incomplete cutover".into(),
            ));
        }
        if entry.value.len() > MAX_KV_VALUE_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "legacy app_group entry {:?} exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover",
                entry.key
            )));
        }
        staged.push_kv(KvWrite {
            namespace: "app_group".to_owned(),
            key: entry.key.clone(),
            value: entry.value.clone(),
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: now_ms,
        })?;
        staged
            .cleanup_manifest
            .app_group_keys
            .push(entry.key.clone());
        staged.imported_kv_entries += 1;
    }

    Ok(staged)
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, CacheError> {
    let found: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    Ok(found > 0)
}

fn row_cap_plus_one() -> i64 {
    i64::try_from(MAX_LEGACY_ROWS.saturating_add(1)).unwrap_or(i64::MAX)
}

fn stage_hot_shell_db(
    path: &Path,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let handle = open_legacy(path, guard)?;
    let conn = handle.conn();
    if !table_exists(conn, "hot_shell_kv")? {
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
            decode_hot_shell_snapshot(&value, updated_at.max(now_ms), staged)?;
        }
        let (namespace, durability) = if key == LEGACY_CATALOG_METADATA_KEY {
            ("catalog", KvDurability::Durable)
        } else if is_protected_durable("legacy_kv", &key) {
            ("legacy_kv", KvDurability::Durable)
        } else {
            ("legacy_kv", KvDurability::Volatile)
        };
        staged.push_kv(KvWrite {
            namespace: namespace.to_owned(),
            key,
            value,
            durability,
            expires_at_ms: None,
            updated_at_ms: updated_at,
        })?;
        staged.imported_kv_entries += 1;
    }
    Ok(())
}

fn stage_client_db(
    path: &Path,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let handle = open_legacy(path, guard)?;
    let conn = handle.conn();

    if table_exists(conn, "note_outbox")? {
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
                    "legacy note_outbox entry {env_id}:{note_path} exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover"
                )));
            }
            let key = format!("{env_id}:{note_path}");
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

    if table_exists(conn, "client_preferences")? {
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

    if table_exists(conn, "shell_cache_rows")? {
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
            staged.push_kv(KvWrite {
                namespace: "legacy_shell_rows".to_owned(),
                key: format!("{env_id}:{row_key}"),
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

fn stage_thread_outbox_dir(
    dir: &Path,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<(), CacheError> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)? {
        check_cancel(guard)?;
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
        check_cancel(guard)?;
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
        let parsed: JsonValue = serde_json::from_str(&raw).map_err(|err| {
            CacheError::InvalidInput(format!(
                "legacy thread-outbox file {file_name:?} contains invalid JSON ({err}); refusing incomplete cutover"
            ))
        })?;
        let Some(obj) = parsed.as_object() else {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox file {file_name:?} must be a JSON object; refusing incomplete cutover"
            )));
        };
        if let Some(msg_id) = obj.get("messageId")
            && msg_id.as_str().map(str::is_empty).unwrap_or(true)
        {
            return Err(CacheError::InvalidInput(format!(
                "legacy thread-outbox file {file_name:?} has invalid messageId; refusing incomplete cutover"
            )));
        }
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
