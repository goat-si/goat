//! Read-only staging readers for legacy RN databases (`goat-hot-shell.db`, `goat-client.db`),
//! file-based outbox (`thread-outbox/*.json`), and App Group entries.
//!
//! Legacy databases are opened strictly read-only (`immutable=1` when no non-empty `-wal` sidecar
//! exists on the canonical path; standard `SQLITE_OPEN_READ_ONLY` when a non-empty `-wal` exists).
//! Any overflow, wrong-schema DB, destination alias, symlink source, duplicate key, or malformed
//! durable entry FAILS CLOSED so incomplete cutovers never authorize cleanup.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, types::ValueRef};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::error::CacheError;
use crate::kv::external::{ExternalOpGuard, TrackedExternalConn};
use crate::kv::{KvDurability, KvWrite, MAX_KV_VALUE_BYTES, is_protected_durable};
use crate::legacy_import::CleanupManifest;
use crate::legacy_import::snapshot::{
    decode_hot_shell_snapshot, encode_composite_key, open_standalone_readonly,
    stage_thread_outbox_dir,
};
use crate::legacy_import::validate::{
    list_user_tables, validate_note_outbox_payload, verify_table_columns,
};
use crate::shell_cards::{MAX_SHELL_CARD_JSON_BYTES, ShellCardUpsert};
use crate::sibling_store::SHELL_STORE_FILENAME;

/// Maximum legacy SQLite rows read per table before failing closed on overflow.
pub const MAX_LEGACY_ROWS: usize = 10_000;
/// Maximum legacy outbox JSON files allowed in `thread-outbox/` before failing closed.
pub const MAX_LEGACY_FILES: usize = 1_000;
/// Maximum single legacy outbox JSON file size (1 MiB).
pub const MAX_LEGACY_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum aggregate UTF-8 bytes staged in memory during one cutover (16 MiB, bounded for mobile RAM).
pub const MAX_STAGED_IMPORT_BYTES: usize = 16 * 1024 * 1024;

const RETIRED_PART12_KEY: &str = "goat.mobile.part12.v1";
const LEGACY_HOT_SHELL_SNAPSHOT_KEY: &str = "hot-shell:v1";
const LEGACY_CATALOG_METADATA_KEY: &str = "goat.catalog.metadata.v2";
/// Marker stamped into `goat-hot-shell.db` by RN #6443 once its data was migrated to
/// `conversations.sqlite`; when present, stale rows in `goat-hot-shell.db` must not be resurrected.
pub const LEGACY_DB_MIGRATED_MARKER_KEY: &str = "goat2:legacy-migrated-to-rust:v1";
/// Authoritative completion sentinel committed into `conversations.sqlite` by RN #6443; when
/// present, `goat-hot-shell.db` is superseded even if its best-effort marker was never written.
pub const RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY: &str = "goat2:legacy-hot-shell-migrated:v1";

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
    #[serde(default)]
    pub conversations_db_path: Option<PathBuf>,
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
    seen_kv_keys: HashSet<(String, String)>,
    seen_card_keys: HashSet<(String, String)>,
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
        if !self
            .seen_kv_keys
            .insert((write.namespace.clone(), write.key.clone()))
        {
            return Err(CacheError::InvalidInput(format!(
                "duplicate staged legacy KV identity ({:?}, {:?}); refusing cutover to prevent overwrite",
                write.namespace, write.key
            )));
        }
        self.account_bytes(write.namespace.len() + write.key.len() + write.value.len())?;
        self.kv_writes.push(write);
        Ok(())
    }

    /// Inserts a KV entry only if `(namespace, key)` was not already staged from a higher-priority
    /// source (such as post-#6443 `conversations.sqlite`). Returns `true` when inserted.
    pub(crate) fn push_kv_if_absent(&mut self, write: KvWrite) -> Result<bool, CacheError> {
        if self
            .seen_kv_keys
            .contains(&(write.namespace.clone(), write.key.clone()))
        {
            return Ok(false);
        }
        self.push_kv(write)?;
        Ok(true)
    }

    /// Inserts a shell card unless `(environment_id, thread_id)` was already staged from a
    /// higher-priority source. Returns `true` when inserted.
    pub(crate) fn push_card(&mut self, card: ShellCardUpsert) -> Result<bool, CacheError> {
        let key = (card.environment_id.clone(), card.thread_id.clone());
        if !self.seen_card_keys.insert(key) {
            return Ok(false);
        }
        self.account_bytes(
            card.environment_id.len()
                + card.thread_id.len()
                + card.title.len()
                + card.subtitle.len()
                + card.json_blob.len(),
        )?;
        self.shell_cards.push(card);
        Ok(true)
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
    stage_inner(sources, now_ms, None, None)
}

/// Suspension-tracked staging used by `SiblingShellStore::legacy_import_run`.
pub(crate) fn stage_legacy_sources_tracked(
    sources: &LegacyImportSources,
    now_ms: i64,
    destination_path: &Path,
    guard: &ExternalOpGuard,
) -> Result<StagedLegacyImport, CacheError> {
    stage_inner(sources, now_ms, Some(destination_path), Some(guard))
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

/// Validates a supplied legacy DB path: returns `Ok(None)` ONLY on `NotFound`; rejects symlinks,
/// directories, destination aliases (`shell-store.sqlite` or same canonical path), and I/O errors.
fn inspect_legacy_db_path(
    label: &str,
    path: &Path,
    canonical_dest: Option<&Path>,
) -> Result<Option<PathBuf>, CacheError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(CacheError::Io(err)),
    };
    if !meta.file_type().is_file() {
        return Err(CacheError::InvalidInput(format!(
            "{label} ({}) must be a regular file (symlinks and directories are rejected)",
            path.display()
        )));
    }
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(SHELL_STORE_FILENAME))
    {
        return Err(CacheError::InvalidInput(format!(
            "{label} must not alias destination {SHELL_STORE_FILENAME}"
        )));
    }
    let canonical = fs::canonicalize(path)?;
    if let Some(dest) = canonical_dest
        && canonical == dest
    {
        return Err(CacheError::InvalidInput(format!(
            "{label} aliases destination sibling store {}; refusing cutover",
            dest.display()
        )));
    }
    Ok(Some(canonical))
}

fn inspect_legacy_outbox_dir(path: &Path) -> Result<Option<PathBuf>, CacheError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(CacheError::Io(err)),
    };
    if !meta.file_type().is_dir() {
        return Err(CacheError::InvalidInput(format!(
            "thread_outbox_dir ({}) must be a regular directory (symlinks and files are rejected)",
            path.display()
        )));
    }
    Ok(Some(fs::canonicalize(path)?))
}

fn stage_inner(
    sources: &LegacyImportSources,
    now_ms: i64,
    destination_path: Option<&Path>,
    guard: Option<&ExternalOpGuard>,
) -> Result<StagedLegacyImport, CacheError> {
    let mut staged = StagedLegacyImport::default();
    let canonical_dest = destination_path.and_then(|p| fs::canonicalize(p).ok());

    let hot_canonical = match &sources.hot_shell_db_path {
        Some(p) => inspect_legacy_db_path("hot_shell_db_path", p, canonical_dest.as_deref())?,
        None => None,
    };
    let client_canonical = match &sources.client_db_path {
        Some(p) => inspect_legacy_db_path("client_db_path", p, canonical_dest.as_deref())?,
        None => None,
    };
    let conv_canonical = match &sources.conversations_db_path {
        Some(p) => inspect_legacy_db_path("conversations_db_path", p, canonical_dest.as_deref())?,
        None => None,
    };
    if let (Some(h), Some(c)) = (&hot_canonical, &client_canonical)
        && h == c
    {
        return Err(CacheError::InvalidInput(
            "hot_shell_db_path and client_db_path alias the same file".into(),
        ));
    }
    if let (Some(conv), Some(h)) = (&conv_canonical, &hot_canonical)
        && conv == h
    {
        return Err(CacheError::InvalidInput(
            "conversations_db_path and hot_shell_db_path alias the same file".into(),
        ));
    }
    if let (Some(conv), Some(c)) = (&conv_canonical, &client_canonical)
        && conv == c
    {
        return Err(CacheError::InvalidInput(
            "conversations_db_path and client_db_path alias the same file".into(),
        ));
    }

    // Stage post-#6443 conversations.sqlite (kv_entries + shell_cards) FIRST because it is newer
    // than goat-hot-shell.db. NEVER add conversations.sqlite to cleanup_manifest.legacy_file_paths
    // since it remains the active conversation baselines database.
    let mut has_conversations_stage = false;
    let mut conversations_superseded_hot_shell = false;
    if let (Some(raw_path), Some(_)) = (&sources.conversations_db_path, &conv_canonical) {
        check_cancel(guard)?;
        conversations_superseded_hot_shell =
            stage_conversations_db(raw_path, now_ms, guard, &mut staged)?;
        has_conversations_stage = true;
    }

    if let (Some(raw_path), Some(_)) = (&sources.hot_shell_db_path, &hot_canonical) {
        check_cancel(guard)?;
        stage_hot_shell_db(
            raw_path,
            now_ms,
            has_conversations_stage,
            conversations_superseded_hot_shell,
            guard,
            &mut staged,
        )?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(raw_path.to_string_lossy().into_owned());
    }

    if let (Some(raw_path), Some(_)) = (&sources.client_db_path, &client_canonical) {
        check_cancel(guard)?;
        stage_client_db(raw_path, now_ms, guard, &mut staged)?;
        staged
            .cleanup_manifest
            .legacy_file_paths
            .push(raw_path.to_string_lossy().into_owned());
    }

    if let Some(outbox_dir) = &sources.thread_outbox_dir
        && inspect_legacy_outbox_dir(outbox_dir)?.is_some()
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

fn row_cap_plus_one() -> i64 {
    i64::try_from(MAX_LEGACY_ROWS.saturating_add(1)).unwrap_or(i64::MAX)
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, CacheError> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for row in rows {
        if row? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn decode_sql_text_or_blob(val: ValueRef<'_>, context: &str) -> Result<String, rusqlite::Error> {
    match val {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8(bytes.to_vec()).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Blob,
                    Box::new(std::io::Error::new(
                        ErrorKind::InvalidData,
                        format!("{context}: invalid UTF-8 ({err})"),
                    )),
                )
            })
        }
        other => Err(rusqlite::Error::InvalidColumnType(
            0,
            context.to_owned(),
            other.data_type(),
        )),
    }
}

/// Opens an actively writable WAL SQLite database (`conversations.sqlite`) strictly read-only
/// WITHOUT `immutable=1` so concurrent WAL writers never cause torn reads or `SQLITE_CORRUPT`.
fn open_live_readonly_sqlite(path: &Path) -> Result<Connection, CacheError> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(CacheError::InvalidInput(format!(
            "conversations_db_path ({}) must be a regular file (symlinks and directories are rejected)",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err(CacheError::InvalidInput(format!(
                "conversations_db_path ({}) has multiple hard links (nlink={}); refusing ambiguous WAL identity",
                path.display(),
                meta.nlink()
            )));
        }
    }
    let canonical = fs::canonicalize(path)?;
    let conn = Connection::open_with_flags(
        &canonical,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(50))?;
    conn.pragma_update(None, "query_only", true)?;
    conn.pragma_update(None, "mmap_size", 0)?;
    Ok(conn)
}

fn stage_conversations_db(
    path: &Path,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<bool, CacheError> {
    check_cancel(guard)?;
    // Open live conversations.sqlite without `immutable=1` while holding `ExternalOpGuard` so
    // concurrent ConversationCache WAL writers stay safe and connection close completes before
    // `quiesce_and_close` can finish.
    let conn = open_live_readonly_sqlite(path)?;
    let result = stage_conversations_db_on_conn(&conn, now_ms, guard, staged);
    conn.flush_prepared_statement_cache();
    let _ = conn.close();
    result
}

fn stage_conversations_db_on_conn(
    conn: &Connection,
    now_ms: i64,
    guard: Option<&ExternalOpGuard>,
    staged: &mut StagedLegacyImport,
) -> Result<bool, CacheError> {
    let tables = list_user_tables(conn)?;
    let has_kv = tables.contains("kv_entries");
    let has_cards = tables.contains("shell_cards");
    let has_scopes = tables.contains("scopes");
    if !has_kv && !has_cards && !has_scopes {
        return Err(CacheError::InvalidInput(
            "conversations_db_path does not contain conversations.sqlite tables (scopes/kv_entries/shell_cards); refusing cutover".into(),
        ));
    }

    if has_kv {
        if table_has_column(conn, "kv_entries", "namespace")? {
            return Err(CacheError::InvalidInput(
                "conversations_db_path kv_entries has sibling shell-store schema (namespace column); refusing cutover".into(),
            ));
        }
        verify_table_columns(
            conn,
            "kv_entries",
            &["key", "value", "updated_at_ms", "expires_at_ms"],
        )?;
    }

    if has_cards {
        if table_has_column(conn, "shell_cards", "environment_id")? {
            return Err(CacheError::InvalidInput(
                "conversations_db_path shell_cards has sibling shell-store schema (environment_id column); refusing cutover".into(),
            ));
        }
        verify_table_columns(
            conn,
            "shell_cards",
            &[
                "machine_id",
                "thread_id",
                "project_id",
                "title",
                "status",
                "running",
                "needs_you",
                "archived",
                "updated_at_ms",
                "payload",
            ],
        )?;
    }

    // Stage indexed post-#6443 shell_cards first so they take precedence over any older
    // `hot-shell:v1` snapshot cards inside kv_entries.
    if has_cards {
        let mut stmt = conn.prepare(
            "SELECT machine_id, thread_id, project_id, title, status, running, needs_you,
                    archived, updated_at_ms, payload
             FROM shell_cards
             ORDER BY updated_at_ms DESC, thread_id ASC, machine_id ASC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([row_cap_plus_one()], |row| {
            let payload_bytes: Vec<u8> = match row.get_ref(9)? {
                ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(),
                ValueRef::Null => Vec::new(),
                other => {
                    return Err(rusqlite::Error::InvalidColumnType(
                        9,
                        "payload".to_owned(),
                        other.data_type(),
                    ));
                }
            };
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                payload_bytes,
            ))
        })?;
        let mut seen_rows = 0usize;
        for row in rows {
            check_cancel(guard)?;
            let (
                machine_id,
                thread_id,
                project_id,
                title,
                status,
                running,
                needs_you,
                archived,
                updated_at_ms,
                payload_bytes,
            ) = row?;
            seen_rows += 1;
            if seen_rows > MAX_LEGACY_ROWS {
                return Err(CacheError::InvalidInput(format!(
                    "conversations.sqlite shell_cards exceeds MAX_LEGACY_ROWS ({MAX_LEGACY_ROWS}); refusing incomplete cutover"
                )));
            }
            if machine_id.is_empty() || thread_id.is_empty() {
                continue;
            }
            let kind = if thread_id.starts_with("bot:") {
                "bot".to_owned()
            } else {
                "thread".to_owned()
            };
            let effective_status = if archived != 0 {
                "archived".to_owned()
            } else if !status.is_empty() {
                status
            } else if needs_you != 0 {
                "needs_you".to_owned()
            } else if running != 0 {
                "running".to_owned()
            } else {
                "idle".to_owned()
            };
            let payload_str =
                if !payload_bytes.is_empty() && payload_bytes.len() <= MAX_SHELL_CARD_JSON_BYTES {
                    std::str::from_utf8(&payload_bytes).ok().map(str::to_owned)
                } else {
                    None
                };
            let parsed_payload = payload_str
                .as_deref()
                .and_then(|s| serde_json::from_str::<JsonValue>(s).ok());
            let subtitle = parsed_payload
                .as_ref()
                .and_then(JsonValue::as_object)
                .and_then(|obj| {
                    obj.get("latestAnswerExcerpt")
                        .or_else(|| obj.get("preview"))
                        .or_else(|| obj.get("subtitle"))
                        .and_then(JsonValue::as_str)
                })
                .unwrap_or("")
                .to_owned();
            let unread_count = parsed_payload
                .as_ref()
                .and_then(JsonValue::as_object)
                .and_then(|obj| {
                    obj.get("unreadCount")
                        .or_else(|| obj.get("openAsks"))
                        .and_then(JsonValue::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                })
                .unwrap_or_else(|| u32::from(needs_you != 0));
            let json_blob = payload_str.unwrap_or_else(|| {
                serde_json::json!({
                    "machineId": machine_id,
                    "threadId": thread_id,
                    "projectId": project_id,
                    "status": effective_status,
                    "running": running != 0,
                    "needsYou": needs_you != 0,
                    "archived": archived != 0,
                    "updatedAtMs": updated_at_ms,
                })
                .to_string()
            });
            if staged.push_card(ShellCardUpsert {
                environment_id: machine_id,
                thread_id,
                kind,
                title,
                subtitle,
                project_id,
                status: effective_status,
                owned: true,
                unread_count,
                sort_ts_ms: updated_at_ms,
                json_blob,
            })? {
                staged.imported_shell_cards += 1;
            }
        }
    }

    let mut has_migrated_sentinel = false;
    if has_kv {
        let mut stmt = conn.prepare(
            "SELECT key, value, updated_at_ms, expires_at_ms
             FROM kv_entries
             ORDER BY key ASC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([row_cap_plus_one()], |row| {
            let key: String = row.get(0)?;
            let value = decode_sql_text_or_blob(row.get_ref(1)?, "conversations kv_entries.value")?;
            let updated_at_ms: i64 = row.get(2)?;
            let expires_at_ms: Option<i64> = row.get(3)?;
            Ok((key, value, updated_at_ms, expires_at_ms))
        })?;
        let mut seen_rows = 0usize;
        for row in rows {
            check_cancel(guard)?;
            let (key, value, updated_at_ms, expires_at_ms) = row?;
            seen_rows += 1;
            if seen_rows > MAX_LEGACY_ROWS {
                return Err(CacheError::InvalidInput(format!(
                    "conversations.sqlite kv_entries exceeds MAX_LEGACY_ROWS ({MAX_LEGACY_ROWS}); refusing incomplete cutover"
                )));
            }
            if expires_at_ms.is_some_and(|exp| exp <= now_ms) {
                continue;
            }
            if key == RETIRED_PART12_KEY {
                continue;
            }
            if key.is_empty() {
                return Err(CacheError::InvalidInput(
                    "conversations.sqlite kv_entries contains empty key; refusing incomplete cutover"
                        .into(),
                ));
            }
            if value.len() > MAX_KV_VALUE_BYTES {
                return Err(CacheError::InvalidInput(format!(
                    "conversations.sqlite kv_entries key {key:?} exceeds MAX_KV_VALUE_BYTES; refusing incomplete cutover"
                )));
            }
            if key == RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY && !value.trim().is_empty() {
                has_migrated_sentinel = true;
            }
            if key == LEGACY_HOT_SHELL_SNAPSHOT_KEY {
                decode_hot_shell_snapshot(&value, updated_at_ms.max(now_ms), false, staged)?;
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
                expires_at_ms,
                updated_at_ms,
            })?;
            staged.imported_kv_entries += 1;
        }
    }

    Ok(has_migrated_sentinel)
}

fn stage_hot_shell_db(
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

fn stage_client_db(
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
