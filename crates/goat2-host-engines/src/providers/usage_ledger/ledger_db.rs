//! SQLite store for the usage ledger's cursors and parsed events (PERF-P1-02).
//!
//! The parsed history used to live in one JSON cursor file that was loaded whole into host memory
//! and rewritten after every changed scan. Here it lives in `<cursor file stem>.sqlite3`: the host keeps
//! only per-file cursor metadata, a scan loads the events of the files it changes and writes them back
//! one file at a time inside a single transaction, and snapshots stream from SQL
//! ([`super::ledger_db_query`]). Any legacy JSON file is imported once and unlinked after verified
//! SQLite migration; legacy checkpoint re-export is disabled by default and gated behind
//! `GOAT2_USAGE_LEDGER_LEGACY_EXPORT=1` ([`super::ledger_db_import`]).

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, TimeZone, Utc};
use goat2_contracts::UsageLedgerSnapshot as WireSnapshot;
use goat2_host_kit::sqlite_journal::Journal;
use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};

use super::aggregate::{SnapshotAccumulator, WindowAccumulator};
use super::archive::ScanHooks;
use super::cursor::{CURSOR_SCHEMA_VERSION, CursorStore, FileCursor};
use super::ledger_db_import::{
    ImportOutcome, export_checkpoint, import_legacy, legacy_fingerprint,
};
use super::ledger_db_query::{EVENT_COLUMNS, Grouping, read_event, visit_deduped};
use super::ledger_db_rollup::{
    PRUNE_BATCH_EVENTS, PRUNE_COOLDOWN_SECS, SCHEMA_V2, apply_cursor_delta,
    clear_cached_wire_snapshot, clear_frozen_rollups, cursor_dedup_keys,
    ensure_frozen_rollup_table, fold_frozen_into_bucket, fold_frozen_into_snapshot,
    invalidate_rollups, is_rollup_valid, load_dir_mtimes, prune_old_raw_events,
    query_bucket_from_rollups, query_snapshot_from_rollups, read_cached_wire_snapshot,
    rebuild_rollups, save_dir_mtimes, write_cached_wire_snapshot,
};
use super::pricing_catalog::PricingCatalog;
use super::scanner::{
    DirScanCache, NEVER_CANCELLED, ScanCancelled, is_cancelled,
    scan_all_with_hooks_dir_cache_and_cancel,
};
use super::types::{
    ScanStats, UsageBucketReport, UsageEvent, UsageLedgerConfig, UsageLedgerSnapshot, UsageWindow,
};

/// Failure mode of a database-backed scan pass.
#[derive(Debug)]
pub(crate) enum DbScanError {
    /// Cooperatively interrupted via the caller's cancellation flag; the transaction was cleanly
    /// rolled back and persisted state remains untouched.
    Cancelled,
    /// Unexpected storage or I/O failure.
    Failed(String),
}

/// Schema version stored in `PRAGMA user_version`.
const DB_SCHEMA_VERSION: i64 = 2;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const META_GENERATION: &str = "generation";
const META_CHECKPOINT: &str = "checkpoint_fingerprint";
/// `meta` bookkeeping that lets a clean reopen skip `PRAGMA quick_check`: "1" after the last open
/// connection closed, "0" while the database is in use or after a crash.
const META_CLEAN_CLOSE: &str = "clean_close";
/// Opens not yet matched by a clean close; a crashed connection never takes itself off.
const META_OPEN_HOLDERS: &str = "open_holders";
/// When `PRAGMA quick_check` last passed (Unix seconds).
const META_QUICK_CHECK_AT: &str = "quick_check_at";
/// A clean database is still checked once its last check is this old (slow disk damage).
const QUICK_CHECK_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
/// How long an open waits for the shared lock while a close or a quarantine holds it exclusively.
const LOCK_WAIT: Duration = Duration::from_secs(1);
/// Fingerprint value meaning "no legacy file".
pub(super) const FINGERPRINT_ABSENT: &str = "absent";
/// Set when the one VACUUM that turns an older `auto_vacuum = NONE` file into an incremental one
/// failed for a reason other than a busy lock (a full disk, say), so later scans do not repeat it.
const META_AUTO_VACUUM_CONVERSION: &str = "auto_vacuum_conversion";
/// Opt-in environment flag for writing the legacy `usage-ledger-cursor.json` rollback checkpoint
/// on archive changes (disabled by default to avoid synchronously rewriting 100+ MB JSON inside
/// the SQLite write transaction).
const LEGACY_EXPORT_ENV: &str = "GOAT2_USAGE_LEDGER_LEGACY_EXPORT";

fn legacy_export_enabled_from_env() -> bool {
    std::env::var(LEGACY_EXPORT_ENV).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Bounded incremental vacuum steps after a bulk retention prune (16 * 256 = up to 4096 pages = 16 MiB).
const POST_PRUNE_RECLAIM_STEPS: usize = 16;

/// Files above this size keep `auto_vacuum = NONE`: the conversion rewrites the whole file through
/// the WAL while it holds the write lock.
const AUTO_VACUUM_CONVERSION_MAX_BYTES: u64 = 512 * 1024 * 1024;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS cursors (
    id INTEGER PRIMARY KEY,
    active INTEGER NOT NULL,
    file_key TEXT,
    archived_ord INTEGER,
    state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS events (
    cursor_id INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    session_id TEXT NOT NULL,
    dedup_key TEXT,
    ts_secs INTEGER,
    ts_nanos INTEGER,
    input_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    cache_write_5m_tokens INTEGER,
    cache_write_1h_tokens INTEGER,
    output_tokens INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    reported_cost_usd REAL,
    PRIMARY KEY (cursor_id, seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS events_dedup ON events (dedup_key, provider) WHERE dedup_key IS NOT NULL;
";

/// Database path for a ledger whose legacy cursor file is `cursor_path`.
pub(crate) fn db_path_for(cursor_path: &Path) -> PathBuf {
    cursor_path.with_extension("sqlite3")
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Where a cursor sits in the [`CursorStore`].
#[derive(Debug, Clone, Copy)]
pub(super) enum Placement<'a> {
    Active(&'a str),
    Archived(usize),
}

impl Placement<'_> {
    fn is_archived(self) -> bool {
        matches!(self, Placement::Archived(_))
    }
}

fn row_hash(placement: Placement<'_>, state: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    match placement {
        Placement::Active(key) => {
            0u8.hash(&mut hasher);
            key.hash(&mut hasher);
        }
        Placement::Archived(ord) => {
            1u8.hash(&mut hasher);
            (ord as u64).hash(&mut hasher);
        }
    }
    state.hash(&mut hasher);
    hasher.finish()
}

/// The cursor's serialized metadata (its events are stored as rows, never in `state`).
fn state_json(cursor: &mut FileCursor) -> rusqlite::Result<String> {
    let events = std::mem::take(&mut cursor.events);
    let state = serde_json::to_string(&*cursor);
    cursor.events = events;
    state.map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))
}

fn to_i64(v: u64) -> i64 {
    i64::from_ne_bytes(v.to_ne_bytes())
}

fn insert_events_from(
    conn: &Connection,
    id: i64,
    start_seq: usize,
    events: &[UsageEvent],
) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare_cached(&format!(
        "INSERT INTO events (cursor_id, seq, {EVENT_COLUMNS}) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"
    ))?;
    for (offset, ev) in events.iter().enumerate() {
        let seq = start_seq + offset;
        if seq > u32::MAX as usize {
            return Err(rusqlite::Error::ToSqlConversionFailure(
                "more than 2^32 events in one usage log".into(),
            ));
        }
        let t = &ev.tokens;
        stmt.execute(params![
            id,
            seq as i64,
            ev.provider.as_str(),
            ev.model,
            ev.session_id,
            ev.dedup_key,
            ev.timestamp.map(|ts| ts.timestamp()),
            ev.timestamp
                .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
            to_i64(t.input_tokens),
            to_i64(t.cache_read_tokens),
            to_i64(t.cache_write_tokens),
            t.cache_write_5m_tokens.map(to_i64),
            t.cache_write_1h_tokens.map(to_i64),
            to_i64(t.output_tokens),
            to_i64(t.reasoning_tokens),
            ev.reported_cost_usd,
            ev.credential_header_id,
        ])?;
    }
    Ok(())
}

/// Reads one cursor's events in their recorded order.
pub(super) fn load_events(conn: &Connection, id: i64) -> rusqlite::Result<Vec<UsageEvent>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {EVENT_COLUMNS} FROM events WHERE cursor_id = ?1 ORDER BY seq"
    ))?;
    let rows = stmt.query_map([id], |row| read_event(row, 0))?;
    rows.collect()
}

/// Reads one cursor's `(seq, UsageEvent)` pairs in recorded order so partial prefix pruning
/// never causes `seq` collisions on subsequent appends or tail rewrites.
fn load_events_with_seq(conn: &Connection, id: i64) -> rusqlite::Result<Vec<(i64, UsageEvent)>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT seq, {EVENT_COLUMNS} FROM events WHERE cursor_id = ?1 ORDER BY seq"
    ))?;
    let rows = stmt.query_map([id], |row| Ok((row.get(0)?, read_event(row, 1)?)))?;
    rows.collect()
}

fn delete_cursor(
    conn: &Connection,
    id: i64,
    rollup_catalog: Option<&PricingCatalog>,
) -> rusqlite::Result<()> {
    let old_events = match rollup_catalog {
        Some(_) => load_events(conn, id)?,
        None => Vec::new(),
    };
    conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1")?
        .execute([id])?;
    conn.prepare_cached("DELETE FROM cursors WHERE id = ?1")?
        .execute([id])?;
    if let Some(catalog) = rollup_catalog {
        apply_cursor_delta(conn, &old_events, &[], &[], catalog)?;
    }
    Ok(())
}

/// Writes `cursor` at `placement`: inserts it when new, rewrites its row when it changed and, with
/// `with_events` (loaded or new cursors), replaces its stored events and drops them from memory.
/// Returns true when the row or its events were written.
pub(super) fn write_cursor(
    conn: &Connection,
    placement: Placement<'_>,
    cursor: &mut FileCursor,
    with_events: bool,
) -> rusqlite::Result<bool> {
    write_cursor_with_rollup(conn, placement, cursor, with_events, None)
}

fn write_cursor_with_rollup(
    conn: &Connection,
    placement: Placement<'_>,
    cursor: &mut FileCursor,
    with_events: bool,
    rollup_catalog: Option<&PricingCatalog>,
) -> rusqlite::Result<bool> {
    let state = state_json(cursor)?;
    let hash = row_hash(placement, &state);
    let (active, file_key, ord) = match placement {
        Placement::Active(key) => (1i64, Some(key), None),
        Placement::Archived(ord) => (0i64, None, Some(ord as i64)),
    };
    let mut wrote = false;
    let mut rank_changed = false;
    let had_existing_id = cursor.slot.id.is_some();
    let id = match cursor.slot.id {
        None => {
            conn.prepare_cached(
                "INSERT INTO cursors (active, file_key, archived_ord, state) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![active, file_key, ord, state])?;
            wrote = true;
            conn.last_insert_rowid()
        }
        Some(id) => {
            if hash != cursor.slot.row_hash {
                if rollup_catalog.is_some() {
                    let prev: Option<(i64, Option<String>, Option<i64>)> = conn
                        .prepare_cached(
                            "SELECT active, file_key, archived_ord FROM cursors WHERE id = ?1",
                        )?
                        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                        .optional()?;
                    if let Some((old_active, old_key, old_ord)) = prev {
                        rank_changed = old_active != active
                            || old_key.as_deref() != file_key
                            || old_ord != ord;
                    }
                }
                conn.prepare_cached(
                    "UPDATE cursors SET active = ?2, file_key = ?3, archived_ord = ?4, state = ?5 WHERE id = ?1",
                )?
                .execute(params![id, active, file_key, ord, state])?;
                wrote = true;
            }
            id
        }
    };
    let with_events = with_events || !had_existing_id;
    if with_events {
        let old_pairs = if had_existing_id {
            load_events_with_seq(conn, id)?
        } else {
            Vec::new()
        };
        let prefix = old_pairs
            .iter()
            .zip(cursor.events.iter())
            .take_while(|((_, a), b)| a == *b)
            .count();
        if had_existing_id && prefix < old_pairs.len() {
            let delete_from_seq = old_pairs[prefix].0;
            conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1 AND seq >= ?2")?
                .execute(params![id, delete_from_seq])?;
        }
        if prefix < cursor.events.len() {
            let start_seq = if prefix == 0 {
                0usize
            } else {
                usize::try_from(old_pairs[prefix - 1].0)
                    .map_err(|_| {
                        rusqlite::Error::ToSqlConversionFailure("invalid stored event seq".into())
                    })?
                    .saturating_add(1)
            };
            insert_events_from(conn, id, start_seq, &cursor.events[prefix..])?;
        }
        if let Some(catalog) = rollup_catalog {
            let rank_keys = if rank_changed {
                cursor_dedup_keys(conn, id)?
            } else {
                Vec::new()
            };
            let removed: Vec<UsageEvent> = old_pairs
                .into_iter()
                .skip(prefix)
                .map(|(_, ev)| ev)
                .collect();
            apply_cursor_delta(
                conn,
                &removed,
                &cursor.events[prefix..],
                &rank_keys,
                catalog,
            )?;
        }
        cursor.slot.stored_events = cursor.events.len() as u64;
        cursor.events = Vec::new();
        cursor.slot.loaded = false;
        wrote = true;
    } else if rank_changed && let Some(catalog) = rollup_catalog {
        let rank_keys = cursor_dedup_keys(conn, id)?;
        apply_cursor_delta(conn, &[], &[], &rank_keys, catalog)?;
    }
    cursor.slot.id = Some(id);
    cursor.slot.row_hash = hash;
    cursor.slot.stored_archived = placement.is_archived();
    Ok(wrote)
}

fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn read_generation(conn: &Connection) -> rusqlite::Result<i64> {
    Ok(meta_get(conn, META_GENERATION)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0))
}

/// Deletes every file cursor and its events (preserving `active = -1` persisted direct events)
/// inside the caller's transaction, before a rebuild from the legacy checkpoint file.
pub(super) fn clear_all(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM events WHERE cursor_id IN (SELECT id FROM cursors WHERE active >= 0);
         DELETE FROM cursors WHERE active >= 0;
         DELETE FROM dir_mtimes;",
    )?;
    clear_frozen_rollups(conn)?;
    invalidate_rollups(conn)
}

/// An open ledger database and what this process last saw of it.
pub(crate) struct LedgerDb {
    conn: Connection,
    /// Shared lock on `<db>.lock` for the connection's lifetime (quarantine takes it exclusively).
    lock: File,
    db_path: PathBuf,
    legacy_path: PathBuf,
    generation: i64,
    known_ids: HashSet<i64>,
    /// Whether `archive_changed` exports a legacy JSON rollback checkpoint (opt-in only).
    legacy_checkpoint_export: bool,
    /// A cleanly rolled-back cancelled scan left `store` mutated in memory; reload metadata from
    /// SQLite before the next scan while keeping `poisoned = false` so drop marks clean close.
    store_needs_reload: bool,
    /// A failed scan could not reload the committed state: the in-memory store may hold row ids and
    /// offsets of a rolled-back transaction and must be reloaded before the next scan.
    poisoned: bool,
    /// Whether opening this connection ran `PRAGMA quick_check`.
    #[cfg(test)]
    checked_on_open: bool,
    /// Optional deterministic clock override for retention tests.
    #[cfg(test)]
    prune_now_override: Option<DateTime<Utc>>,
    /// Cooldown between completed prune passes (overridable in tests).
    #[cfg(test)]
    prune_cooldown_secs: i64,
    /// Per-pass prune batch limit (overridable in tests).
    #[cfg(test)]
    prune_batch_limit: usize,
}

impl std::fmt::Debug for LedgerDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LedgerDb")
            .field("db_path", &self.db_path)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// Why opening the database failed; the ledger then runs read-only from the legacy file.
pub(crate) type OpenError = String;

impl LedgerDb {
    /// Opens (creating, importing or rebuilding as needed) the database for `legacy_path` and returns
    /// it with the cursor metadata it holds.
    pub(crate) fn open(legacy_path: &Path) -> Result<(Self, CursorStore), OpenError> {
        let db_path = db_path_for(legacy_path);
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| format!("create data dir: {e}"))?;
        }
        // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, and ordinary data dirs sit
        // below one (macOS `/var -> /private/var`, every temp dir there): resolve the folder once,
        // as the gateway store and the artifact store do. The database, its sidecars and the lock
        // file stay under the no-symlink checks below.
        let db_path = match (db_path.parent(), db_path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                std::fs::canonicalize(parent)
                    .map_err(|e| format!("resolve data dir: {e}"))?
                    .join(name)
            }
            _ => db_path,
        };
        for path in [
            db_path.clone(),
            sidecar(&db_path, "-wal"),
            sidecar(&db_path, "-shm"),
            sidecar(&db_path, ".lock"),
        ] {
            if is_symlink(&path) {
                return Err(format!(
                    "refusing symlinked usage ledger file {}",
                    path.display()
                ));
            }
        }
        let lock = open_private(&sidecar(&db_path, ".lock"), false)
            .map_err(|e| format!("open lock file: {e}"))?;
        lock_shared_waiting(&lock).map_err(|e| format!("usage ledger database is locked: {e}"))?;

        let opened = match open_checked(&db_path) {
            Ok(opened) => opened,
            Err(OpenFailure::Corrupt(reason)) => {
                quarantine(&lock, &db_path, &reason)?;
                open_checked(&db_path).map_err(|e| e.to_string())?
            }
            Err(other) => return Err(other.to_string()),
        };
        tracing::debug!(
            integrity_checked = opened.checked,
            "usage ledger database opened"
        );
        let mut db = Self {
            conn: opened.conn,
            lock,
            db_path,
            legacy_path: legacy_path.to_path_buf(),
            generation: 0,
            known_ids: HashSet::new(),
            legacy_checkpoint_export: legacy_export_enabled_from_env(),
            store_needs_reload: false,
            poisoned: false,
            #[cfg(test)]
            checked_on_open: opened.checked,
            #[cfg(test)]
            prune_now_override: None,
            #[cfg(test)]
            prune_cooldown_secs: PRUNE_COOLDOWN_SECS,
            #[cfg(test)]
            prune_batch_limit: PRUNE_BATCH_EVENTS,
        };
        db.reconcile_legacy()
            .map_err(|e| format!("legacy import: {e}"))?;
        let store = db.load_store().map_err(|e| format!("load cursors: {e}"))?;
        Ok((db, store))
    }

    /// Imports the legacy file when the database has never seen this version of it: the first open,
    /// or after an older build rewrote it. Once SQLite holds the verified migration and legacy
    /// checkpoint export is disabled (the default), any stale `usage-ledger-cursor.json` regular
    /// file is unlinked after commit so 100+ MB legacy JSON does not remain on disk.
    fn reconcile_legacy(&mut self) -> Result<(), String> {
        let conn = &self.conn;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<Option<String>, String> {
            let current = legacy_fingerprint(&self.legacy_path).map_err(|e| e.to_string())?;
            let recorded = meta_get(conn, META_CHECKPOINT).map_err(|e| e.to_string())?;
            let current_value = current
                .clone()
                .unwrap_or_else(|| FINGERPRINT_ABSENT.to_owned());
            if current.is_none() || recorded.as_deref() == Some(current_value.as_str()) {
                if recorded.is_none() {
                    meta_set(conn, META_CHECKPOINT, &current_value).map_err(|e| e.to_string())?;
                }
                return Ok(current);
            }
            conn.execute_batch("SAVEPOINT legacy_import")
                .map_err(|e| e.to_string())?;
            clear_all(conn).map_err(|e| e.to_string())?;
            match import_legacy(conn, &self.legacy_path)? {
                ImportOutcome::Imported { files, events } => {
                    conn.execute_batch("RELEASE legacy_import")
                        .map_err(|e| e.to_string())?;
                    meta_set(conn, META_CHECKPOINT, &current_value).map_err(|e| e.to_string())?;
                    tracing::info!(files, events, "usage ledger history imported into SQLite");
                    Ok(Some(current_value))
                }
                ImportOutcome::Invalid(reason) => {
                    conn.execute_batch("ROLLBACK TO legacy_import; RELEASE legacy_import")
                        .map_err(|e| e.to_string())?;
                    let kept = sidecar(&self.legacy_path, &format!(".invalid-{}", now_secs()));
                    std::fs::rename(&self.legacy_path, &kept).map_err(|e| e.to_string())?;
                    meta_set(conn, META_CHECKPOINT, FINGERPRINT_ABSENT)
                        .map_err(|e| e.to_string())?;
                    tracing::warn!(%reason, kept = %kept.display(), "invalid usage ledger cursor file set aside");
                    Ok(None)
                }
            }
        })();
        let unlink_candidate = finish_txn(conn, result)?;
        if !self.legacy_checkpoint_export
            && let Some(expected_fp) = unlink_candidate
        {
            self.unlink_stale_legacy_checkpoint(&expected_fp);
        }
        Ok(())
    }

    /// Best-effort removal of a stale `usage-ledger-cursor.json` after SQLite holds its verified
    /// migration. Re-checks the file fingerprint and non-symlink regular-file status before unlink
    /// so a concurrent older build rewriting the file cannot have its newer checkpoint deleted.
    fn unlink_stale_legacy_checkpoint(&self, expected_fp: &str) {
        let Ok(meta) = std::fs::symlink_metadata(&self.legacy_path) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return;
        }
        let Ok(Some(current_fp)) = legacy_fingerprint(&self.legacy_path) else {
            return;
        };
        if current_fp != expected_fp {
            return;
        }
        match std::fs::remove_file(&self.legacy_path) {
            Ok(()) => {
                let _ = in_immediate(&self.conn, |conn| {
                    if meta_get(conn, META_CHECKPOINT)?.as_deref() == Some(expected_fp) {
                        meta_set(conn, META_CHECKPOINT, FINGERPRINT_ABSENT)?;
                    }
                    Ok(())
                });
                tracing::info!(
                    bytes = meta.len(),
                    "removed migrated legacy usage-ledger-cursor.json"
                );
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(
                    %err,
                    "could not remove migrated legacy usage-ledger-cursor.json"
                );
            }
        }
    }

    /// Cursor metadata of every stored cursor (events stay in the database).
    fn load_store(&mut self) -> rusqlite::Result<CursorStore> {
        let mut store = CursorStore {
            version: CURSOR_SCHEMA_VERSION,
            ..CursorStore::default()
        };
        let mut known = HashSet::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT c.id, c.active, c.file_key, c.archived_ord, c.state, \
                 (SELECT COUNT(*) FROM events e WHERE e.cursor_id = c.id) \
                 FROM cursors c WHERE c.active >= 0 \
                 ORDER BY c.active DESC, c.file_key, c.archived_ord, c.id",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let active: i64 = row.get(1)?;
                let key: Option<String> = row.get(2)?;
                let ord: Option<i64> = row.get(3)?;
                let state: String = row.get(4)?;
                let count: i64 = row.get(5)?;
                let mut cursor: FileCursor = serde_json::from_str(&state).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(err),
                    )
                })?;
                cursor.events = Vec::new();
                cursor.slot.id = Some(id);
                cursor.slot.stored_events = u64::try_from(count).unwrap_or(0);
                known.insert(id);
                match (active, key) {
                    (1, Some(key)) => {
                        cursor.slot.row_hash = row_hash(Placement::Active(&key), &state);
                        store.files.insert(key, cursor);
                    }
                    _ => {
                        let stored = usize::try_from(ord.unwrap_or(-1)).unwrap_or(usize::MAX);
                        cursor.slot.row_hash = row_hash(Placement::Archived(stored), &state);
                        cursor.slot.stored_archived = true;
                        store.archived_files.push(cursor);
                    }
                }
            }
        }
        self.generation = read_generation(&self.conn)?;
        self.known_ids = known;
        Ok(store)
    }

    /// Re-reads the committed metadata after a failed scan; reopens the connection if needed.
    /// Until it succeeds the ledger is poisoned: no scan runs on the possibly stale store.
    fn recover(&mut self, store: &mut CursorStore) -> Result<(), String> {
        let _ = self.conn.execute_batch("ROLLBACK");
        self.poisoned = true;
        let fresh = match self.load_store() {
            Ok(fresh) => fresh,
            Err(_) => {
                let opened = open_checked(&self.db_path).map_err(|e| e.to_string())?;
                self.conn = opened.conn;
                self.load_store().map_err(|e| e.to_string())?
            }
        };
        *store = fresh;
        self.store_needs_reload = false;
        self.poisoned = false;
        Ok(())
    }

    /// Fast read-only probe for the persisted wire snapshot on cold startup (0ms first paint).
    /// Reads only the `meta` table without loading cursor rows or scanning the filesystem.
    pub(crate) fn read_cached_wire_snapshot_fast(
        legacy_path: &Path,
        catalog: &PricingCatalog,
    ) -> Option<WireSnapshot> {
        let db_path = db_path_for(legacy_path);
        let db_path = match (db_path.parent(), db_path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                std::fs::canonicalize(parent).ok()?.join(name)
            }
            _ => db_path,
        };
        if !db_path.is_file() {
            return None;
        }
        for path in [
            db_path.clone(),
            sidecar(&db_path, "-wal"),
            sidecar(&db_path, "-shm"),
            sidecar(&db_path, ".lock"),
        ] {
            if is_symlink(&path) {
                return None;
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(&db_path, flags).ok()?;
        let _ = conn.busy_timeout(Duration::from_millis(250));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .ok()?;
        if version != DB_SCHEMA_VERSION {
            return None;
        }
        read_cached_wire_snapshot(&conn, catalog).ok().flatten()
    }

    /// Scan with explicit `full_sweep` control and cooperative cancellation: when `false`,
    /// unchanged historical `YYYY/MM/DD` directories whose mtimes match `dir_mtimes` are skipped
    /// without reading their entries. On cancellation, any active transaction is rolled back
    /// cleanly so persisted SQLite state stays intact and `Drop` still records a clean close.
    pub(crate) fn scan_with_mode(
        &mut self,
        store: &mut CursorStore,
        config: &UsageLedgerConfig,
        pricing: Option<&PricingCatalog>,
        full_sweep: bool,
        cancel: &AtomicBool,
    ) -> Result<(ScanStats, bool), DbScanError> {
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if self.poisoned {
            self.recover(store).map_err(|e| {
                DbScanError::Failed(format!("usage ledger state not reloaded yet: {e}"))
            })?;
        } else if self.store_needs_reload {
            match self.load_store() {
                Ok(fresh) => {
                    *store = fresh;
                    self.store_needs_reload = false;
                }
                Err(_) => {
                    self.recover(store).map_err(|e| {
                        DbScanError::Failed(format!("usage ledger state not reloaded yet: {e}"))
                    })?;
                }
            }
        }
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let result = self.scan_in_txn(store, config, pricing, full_sweep, cancel);
        match result {
            Ok((stats, dirty, pruned_any)) => {
                if !is_cancelled(cancel) {
                    self.after_scan_hygiene(pruned_any, cancel);
                }
                Ok((stats, dirty))
            }
            Err(DbScanError::Cancelled) => {
                if !self.conn.is_autocommit() {
                    let rolled_back =
                        self.conn.execute_batch("ROLLBACK").is_ok() && self.conn.is_autocommit();
                    if rolled_back {
                        self.store_needs_reload = true;
                    } else {
                        self.poisoned = true;
                    }
                }
                Err(DbScanError::Cancelled)
            }
            Err(DbScanError::Failed(err)) => {
                if let Err(reload) = self.recover(store) {
                    return Err(DbScanError::Failed(format!(
                        "{err}; reload failed: {reload}"
                    )));
                }
                Err(DbScanError::Failed(err))
            }
        }
    }

    /// Space and WAL hygiene after a committed scan, on the scan's blocking worker: an older
    /// `auto_vacuum = NONE` file gets its one VACUUM to INCREMENTAL, then freelist pages above the
    /// shared budget go back to the file system (a bounded batch) and the WAL is truncated when no
    /// other connection holds it. Scans delete and rewrite event rows and rebuild rollups, so without
    /// this the file and its WAL stay at their high-water mark. Failures only skip the work.
    fn after_scan_hygiene(&self, reclaimed_bulk: bool, cancel: &AtomicBool) {
        if !self.conn.is_autocommit() {
            return;
        }
        if let Err(err) = self.convert_legacy_auto_vacuum() {
            tracing::debug!(%err, "usage ledger auto_vacuum conversion skipped");
        }
        if reclaimed_bulk {
            for _ in 0..POST_PRUNE_RECLAIM_STEPS {
                if is_cancelled(cancel) {
                    return;
                }
                match sqlite_space::reclaim_after_commit(&self.conn) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(err) => {
                        tracing::debug!(%err, "usage ledger bulk space reclaim deferred");
                        break;
                    }
                }
            }
            if !is_cancelled(cancel)
                && let Err(err) = sqlite_space::truncate_wal_if_idle(&self.conn)
            {
                tracing::debug!(%err, "usage ledger WAL truncation deferred");
            }
        } else if let Err(err) = sqlite_space::maintain(&self.conn) {
            tracing::debug!(%err, "usage ledger space reclaim deferred");
        }
    }

    fn convert_legacy_auto_vacuum(&self) -> rusqlite::Result<()> {
        if sqlite_space::read_free_space(&self.conn)?.incremental
            || meta_get(&self.conn, META_AUTO_VACUUM_CONVERSION)?.is_some()
        {
            return Ok(());
        }
        match sqlite_space::convert_to_incremental(&self.conn, AUTO_VACUUM_CONVERSION_MAX_BYTES) {
            Ok(converted) => {
                if converted {
                    tracing::info!("usage ledger database converted to incremental auto_vacuum");
                }
                Ok(())
            }
            // Another connection's transaction: a later scan tries again.
            Err(err)
                if matches!(
                    err.sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(err)
            }
            Err(err) => {
                meta_set(
                    &self.conn,
                    META_AUTO_VACUUM_CONVERSION,
                    &format!("failed at {}", now_secs()),
                )?;
                Err(err)
            }
        }
    }

    fn scan_in_txn(
        &mut self,
        store: &mut CursorStore,
        config: &UsageLedgerConfig,
        pricing: Option<&PricingCatalog>,
        full_sweep: bool,
        cancel: &AtomicBool,
    ) -> Result<(ScanStats, bool, bool), DbScanError> {
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| DbScanError::Failed(format!("begin: {e}")))?;
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if read_generation(&self.conn).map_err(|e| DbScanError::Failed(e.to_string()))?
            != self.generation
        {
            *store = self
                .load_store()
                .map_err(|e| DbScanError::Failed(format!("reload: {e}")))?;
        }
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let incremental_rollup = match pricing {
            Some(cat) => {
                is_rollup_valid(&self.conn, cat).map_err(|e| DbScanError::Failed(e.to_string()))?
            }
            None => false,
        };
        let rollup_pricing = if incremental_rollup { pricing } else { None };
        let known_dir_mtimes =
            load_dir_mtimes(&self.conn).map_err(|e| DbScanError::Failed(e.to_string()))?;
        let mut next_dir_mtimes: HashMap<String, (i64, u32)> = HashMap::new();
        let mut skipped_prefixes: Vec<PathBuf> = Vec::new();
        let mut dir_cache = DirScanCache {
            known: &known_dir_mtimes,
            next: &mut next_dir_mtimes,
            skipped_prefixes: &mut skipped_prefixes,
            full_sweep: full_sweep || known_dir_mtimes.is_empty(),
            today_utc: Utc::now().date_naive(),
        };
        let mut hooks = DbHooks {
            conn: &self.conn,
            rollup_pricing,
            error: None,
        };
        let (stats, dirty) = match scan_all_with_hooks_dir_cache_and_cancel(
            config,
            store,
            pricing,
            &mut hooks,
            Some(&mut dir_cache),
            cancel,
        ) {
            Ok(done) => done,
            Err(ScanCancelled) => return Err(DbScanError::Cancelled),
        };
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if let Some(err) = hooks.error {
            return Err(DbScanError::Failed(err));
        }
        let archive_changed = self.finalize(store, rollup_pricing, cancel)?;
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if let Some(cat) = pricing
            && !incremental_rollup
        {
            rebuild_rollups(&self.conn, cat, cancel).map_err(|e| {
                if e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
                    || is_cancelled(cancel)
                {
                    DbScanError::Cancelled
                } else {
                    DbScanError::Failed(format!("rollup rebuild: {e}"))
                }
            })?;
        }
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if next_dir_mtimes != known_dir_mtimes {
            save_dir_mtimes(&self.conn, &next_dir_mtimes)
                .map_err(|e| DbScanError::Failed(format!("save dir mtimes: {e}")))?;
        }
        let mut pruned_any = false;
        if !self.legacy_checkpoint_export
            && let (Some(cat), Some(retention_days)) = (pricing, config.raw_event_retention_days)
            && is_rollup_valid(&self.conn, cat).map_err(|e| DbScanError::Failed(e.to_string()))?
        {
            #[cfg(test)]
            let (prune_now, cooldown, batch_limit) = (
                self.prune_now_override.unwrap_or_else(Utc::now),
                self.prune_cooldown_secs,
                self.prune_batch_limit,
            );
            #[cfg(not(test))]
            let (prune_now, cooldown, batch_limit) =
                (Utc::now(), PRUNE_COOLDOWN_SECS, PRUNE_BATCH_EVENTS);
            let outcome = prune_old_raw_events(
                &self.conn,
                prune_now,
                retention_days,
                cooldown,
                batch_limit,
                cat,
                cancel,
            )
            .map_err(|e| {
                if e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
                    || is_cancelled(cancel)
                {
                    DbScanError::Cancelled
                } else {
                    DbScanError::Failed(format!("retention prune: {e}"))
                }
            })?;
            if outcome.deleted_raw_events > 0 {
                pruned_any = true;
                self.sync_pruned_cursors(store, &outcome.touched_cursors)
                    .map_err(|e| DbScanError::Failed(format!("sync pruned cursors: {e}")))?;
                tracing::info!(
                    deleted_raw_events = outcome.deleted_raw_events,
                    deleted_resolved_keys = outcome.deleted_resolved_keys,
                    touched_cursors = outcome.touched_cursors.len(),
                    "collapsed >{retention_days}d usage ledger events into frozen rollups"
                );
            }
        }
        if archive_changed && self.legacy_checkpoint_export {
            // Opt-in legacy rollback checkpoint (GOAT2_USAGE_LEDGER_LEGACY_EXPORT=1): written
            // before COMMIT and recorded in the same transaction.
            let fingerprint =
                export_checkpoint(&self.conn, &self.legacy_path, cancel).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::Interrupted || is_cancelled(cancel) {
                        DbScanError::Cancelled
                    } else {
                        DbScanError::Failed(format!("checkpoint export: {e}"))
                    }
                })?;
            meta_set(&self.conn, META_CHECKPOINT, &fingerprint)
                .map_err(|e| DbScanError::Failed(e.to_string()))?;
        }
        if !(archive_changed && self.legacy_checkpoint_export) && is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let generation = self.generation + 1;
        meta_set(&self.conn, META_GENERATION, &generation.to_string())
            .map_err(|e| DbScanError::Failed(e.to_string()))?;
        self.conn
            .execute_batch("COMMIT")
            .map_err(|e| DbScanError::Failed(format!("commit: {e}")))?;
        self.generation = generation;
        Ok((stats, dirty, pruned_any))
    }

    /// Updates `cursors.state` and in-memory [`CursorStore`] metadata (`stored_events`,
    /// `pruned_before_secs`, `row_hash`) for cursors whose `>90d` events were pruned.
    fn sync_pruned_cursors(
        &self,
        store: &mut CursorStore,
        touched: &HashMap<i64, (u64, Option<i64>)>,
    ) -> rusqlite::Result<()> {
        let mut update_stmt = self
            .conn
            .prepare_cached("UPDATE cursors SET state = ?2 WHERE id = ?1")?;
        let mut apply_one =
            |placement: Placement<'_>, cursor: &mut FileCursor| -> rusqlite::Result<()> {
                let Some(id) = cursor.slot.id else {
                    return Ok(());
                };
                let Some(&(stored_events, new_watermark)) = touched.get(&id) else {
                    return Ok(());
                };
                cursor.slot.stored_events = stored_events;
                if let Some(wm) = new_watermark {
                    let merged = cursor.pruned_before_secs.map_or(wm, |prev| prev.max(wm));
                    if cursor.pruned_before_secs != Some(merged) {
                        cursor.pruned_before_secs = Some(merged);
                        let state = state_json(cursor)?;
                        update_stmt.execute(params![id, state])?;
                        cursor.slot.row_hash = row_hash(placement, &state);
                    }
                }
                Ok(())
            };
        for (key, cursor) in store.files.iter_mut() {
            apply_one(Placement::Active(key), cursor)?;
        }
        for (ord, cursor) in store.archived_files.iter_mut().enumerate() {
            apply_one(Placement::Archived(ord), cursor)?;
        }
        Ok(())
    }

    /// Writes every cursor's final placement and state, deletes cursors that left the store, and
    /// reports whether archived history changed.
    fn finalize(
        &mut self,
        store: &mut CursorStore,
        rollup_pricing: Option<&PricingCatalog>,
        cancel: &AtomicBool,
    ) -> Result<bool, DbScanError> {
        let mut present = HashSet::with_capacity(store.files.len() + store.archived_files.len());
        let mut archive_changed = false;
        let conn = &self.conn;
        let mut write =
            |placement: Placement<'_>, cursor: &mut FileCursor| -> rusqlite::Result<()> {
                if cursor.slot.id.is_some() && !cursor.slot.loaded && !cursor.events.is_empty() {
                    return Err(rusqlite::Error::ToSqlConversionFailure(
                        "usage ledger cursor changed without its events loaded".into(),
                    ));
                }
                let was_archived = cursor.slot.id.is_some() && cursor.slot.stored_archived;
                let with_events = cursor.slot.loaded;
                if write_cursor_with_rollup(conn, placement, cursor, with_events, rollup_pricing)?
                    && (was_archived || placement.is_archived())
                {
                    archive_changed = true;
                }
                if let Some(id) = cursor.slot.id {
                    present.insert(id);
                }
                Ok(())
            };
        for (key, cursor) in store.files.iter_mut() {
            if is_cancelled(cancel) {
                return Err(DbScanError::Cancelled);
            }
            write(Placement::Active(key), cursor)
                .map_err(|e| DbScanError::Failed(format!("write: {e}")))?;
        }
        for (ord, cursor) in store.archived_files.iter_mut().enumerate() {
            if is_cancelled(cancel) {
                return Err(DbScanError::Cancelled);
            }
            write(Placement::Archived(ord), cursor)
                .map_err(|e| DbScanError::Failed(format!("write: {e}")))?;
        }
        let gone: Vec<i64> = self.known_ids.difference(&present).copied().collect();
        for id in gone {
            if is_cancelled(cancel) {
                return Err(DbScanError::Cancelled);
            }
            delete_cursor(conn, id, rollup_pricing)
                .map_err(|e| DbScanError::Failed(format!("write: {e}")))?;
            archive_changed = true;
        }
        self.known_ids = present;
        Ok(archive_changed)
    }

    /// Builds a multi-window snapshot using pre-aggregated SQLite rollups (rebuilding them once
    /// if missing or if the pricing catalog changed). Falls back to streaming `visit_deduped` +
    /// `rollup_frozen_buckets` inside one read transaction only when keyed in-memory `direct`
    /// events are present.
    pub(crate) fn snapshot_from_rollups<Tz: TimeZone>(
        &self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &Tz,
        catalog: &PricingCatalog,
        direct: &[UsageEvent],
        cancel: &AtomicBool,
    ) -> Result<UsageLedgerSnapshot, String> {
        if is_cancelled(cancel) {
            return Err("usage ledger scan cancelled".to_owned());
        }
        if direct.iter().any(|ev| ev.dedup_key.is_some()) {
            let mut acc = SnapshotAccumulator::new(now, today_start, tz, Some(catalog));
            self.conn
                .execute_batch("BEGIN")
                .map_err(|e| e.to_string())?;
            let result = (|| -> Result<UsageLedgerSnapshot, String> {
                visit_deduped(
                    &self.conn,
                    None,
                    direct,
                    Grouping::ProviderAndKey,
                    false,
                    &mut |ev| acc.add(ev),
                )
                .map_err(|e| e.to_string())?;
                fold_frozen_into_snapshot(&self.conn, &mut acc).map_err(|e| e.to_string())?;
                Ok(acc.finish())
            })();
            return finish_txn(&self.conn, result);
        }
        self.conn
            .execute_batch("BEGIN")
            .map_err(|e| e.to_string())?;
        let valid = match is_rollup_valid(&self.conn, catalog) {
            Ok(v) => v,
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(err.to_string());
            }
        };
        if valid {
            let result =
                query_snapshot_from_rollups(&self.conn, now, today_start, tz, catalog, direct)
                    .map_err(|e| e.to_string());
            return finish_txn(&self.conn, result);
        }
        let _ = self.conn.execute_batch("COMMIT");
        if is_cancelled(cancel) {
            return Err("usage ledger scan cancelled".to_owned());
        }

        // Rollups are missing or pricing changed: rebuild atomically once, then serve.
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<UsageLedgerSnapshot, String> {
            if !is_rollup_valid(&self.conn, catalog).map_err(|e| e.to_string())? {
                rebuild_rollups(&self.conn, catalog, cancel).map_err(|e| e.to_string())?;
            }
            if is_cancelled(cancel) {
                return Err("usage ledger scan cancelled".to_owned());
            }
            query_snapshot_from_rollups(&self.conn, now, today_start, tz, catalog, direct)
                .map_err(|e| e.to_string())
        })();
        finish_txn(&self.conn, result)
    }

    /// Builds a single-window report using pre-aggregated SQLite rollups.
    pub(crate) fn bucket_from_rollups<Tz: TimeZone>(
        &self,
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &Tz,
        catalog: &PricingCatalog,
        direct: &[UsageEvent],
    ) -> Result<UsageBucketReport, String> {
        if direct.iter().any(|ev| ev.dedup_key.is_some()) {
            let mut acc = WindowAccumulator::new(window, now, today_start, tz, Some(catalog));
            let cutoff: Option<DateTime<Utc>> = match window {
                UsageWindow::All => None,
                UsageWindow::Today => Some(today_start),
                UsageWindow::Week7d => Some(now - chrono::Duration::days(7)),
                UsageWindow::Month30d => Some(now - chrono::Duration::days(30)),
                UsageWindow::Quarter90d => Some(now - chrono::Duration::days(90)),
            };
            self.conn
                .execute_batch("BEGIN")
                .map_err(|e| e.to_string())?;
            let result = (|| -> Result<UsageBucketReport, String> {
                visit_deduped(
                    &self.conn,
                    None,
                    direct,
                    Grouping::ProviderAndKey,
                    false,
                    &mut |ev| acc.add(ev),
                )
                .map_err(|e| e.to_string())?;
                fold_frozen_into_bucket(&self.conn, cutoff, &mut acc).map_err(|e| e.to_string())?;
                Ok(acc.finish())
            })();
            return finish_txn(&self.conn, result);
        }
        self.conn
            .execute_batch("BEGIN")
            .map_err(|e| e.to_string())?;
        let valid = match is_rollup_valid(&self.conn, catalog) {
            Ok(v) => v,
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(err.to_string());
            }
        };
        if valid {
            let result = query_bucket_from_rollups(
                &self.conn,
                window,
                now,
                today_start,
                tz,
                catalog,
                direct,
            )
            .map_err(|e| e.to_string());
            return finish_txn(&self.conn, result);
        }
        let _ = self.conn.execute_batch("COMMIT");

        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<UsageBucketReport, String> {
            if !is_rollup_valid(&self.conn, catalog).map_err(|e| e.to_string())? {
                rebuild_rollups(&self.conn, catalog, &NEVER_CANCELLED)
                    .map_err(|e| e.to_string())?;
            }
            query_bucket_from_rollups(&self.conn, window, now, today_start, tz, catalog, direct)
                .map_err(|e| e.to_string())
        })();
        finish_txn(&self.conn, result)
    }

    /// Appends one host-emitted direct usage event into SQLite under the dedicated `active = -1`
    /// cursor slot so direct events survive restarts and idle releases and flow through materialized
    /// rollups in O(1).
    pub(crate) fn append_direct_event(
        &mut self,
        event: &UsageEvent,
        catalog: &PricingCatalog,
    ) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| format!("begin: {e}"))?;
        let result = (|| -> Result<i64, String> {
            let cursor_id: i64 = match self
                .conn
                .query_row(
                    "SELECT id FROM cursors WHERE active = -1 ORDER BY id LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
            {
                Some(id) => id,
                None => {
                    self.conn
                        .execute(
                            "INSERT INTO cursors (active, file_key, archived_ord, state) \
                             VALUES (-1, NULL, NULL, '{}')",
                            [],
                        )
                        .map_err(|e| e.to_string())?;
                    self.conn.last_insert_rowid()
                }
            };
            let next_seq: i64 = self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(seq) + 1, 0) FROM events WHERE cursor_id = ?1",
                    [cursor_id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let start_seq = usize::try_from(next_seq)
                .map_err(|_| "direct usage event sequence overflow".to_owned())?;
            insert_events_from(
                &self.conn,
                cursor_id,
                start_seq,
                std::slice::from_ref(event),
            )
            .map_err(|e| e.to_string())?;
            if is_rollup_valid(&self.conn, catalog).map_err(|e| e.to_string())? {
                apply_cursor_delta(&self.conn, &[], std::slice::from_ref(event), &[], catalog)
                    .map_err(|e| e.to_string())?;
            }
            let _ = clear_cached_wire_snapshot(&self.conn);
            let generation = read_generation(&self.conn).map_err(|e| e.to_string())? + 1;
            meta_set(&self.conn, META_GENERATION, &generation.to_string())
                .map_err(|e| e.to_string())?;
            Ok(generation)
        })();
        match finish_txn(&self.conn, result) {
            Ok(next_gen) => {
                self.generation = next_gen;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists the wire snapshot into `meta` for 0ms first paint on restart.
    pub(crate) fn save_cached_wire_snapshot(
        &self,
        wire: &WireSnapshot,
        catalog: &PricingCatalog,
    ) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result =
            write_cached_wire_snapshot(&self.conn, wire, catalog).map_err(|e| e.to_string());
        finish_txn(&self.conn, result)
    }

    /// Clears the persisted wire snapshot cache (e.g. after pricing catalog overrides change).
    pub(crate) fn invalidate_cached_wire_snapshot(&self) {
        if self.conn.execute_batch("BEGIN IMMEDIATE").is_ok() {
            let res = clear_cached_wire_snapshot(&self.conn).map_err(|e| e.to_string());
            let _ = finish_txn(&self.conn, res);
        }
    }

    /// Every stored event in legacy raw order (cursor rank, then sequence); tests and diagnostics.
    pub(crate) fn all_raw_events(&self) -> Result<Vec<UsageEvent>, String> {
        let result = (|| -> rusqlite::Result<Vec<UsageEvent>> {
            let mut out = Vec::new();
            let mut ids = Vec::new();
            {
                let mut stmt = self.conn.prepare(
                    "SELECT id FROM cursors ORDER BY active DESC, file_key, archived_ord, id",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
                for id in rows {
                    ids.push(id?);
                }
            }
            for id in ids {
                out.extend(load_events(&self.conn, id)?);
            }
            Ok(out)
        })();
        result.map_err(|e| e.to_string())
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    #[cfg(test)]
    pub(crate) fn set_legacy_checkpoint_export(&mut self, enabled: bool) {
        self.legacy_checkpoint_export = enabled;
    }

    #[cfg(test)]
    pub(crate) fn set_prune_controls(
        &mut self,
        now_override: Option<DateTime<Utc>>,
        cooldown_secs: i64,
        batch_limit: usize,
    ) {
        self.prune_now_override = now_override;
        self.prune_cooldown_secs = cooldown_secs;
        self.prune_batch_limit = batch_limit;
    }

    /// Whether opening this connection ran `PRAGMA quick_check`.
    #[cfg(test)]
    pub(crate) fn integrity_checked_on_open(&self) -> bool {
        self.checked_on_open
    }

    /// Ends this connection the way a crash would: the OS drops the file lock, nothing else runs.
    #[cfg(test)]
    pub(crate) fn simulate_crash(self) {
        let _ = self.lock.unlock();
        std::mem::forget(self);
    }
}

impl Drop for LedgerDb {
    fn drop(&mut self) {
        // A poisoned connection or one inside a transaction leaves like a crash: it stays counted.
        let left_cleanly = !self.poisoned
            && self.conn.is_autocommit()
            && in_immediate(&self.conn, |conn| {
                let holders = (read_holders(conn)? - 1).max(0);
                meta_set(conn, META_OPEN_HOLDERS, &holders.to_string())
            })
            .is_ok();
        let _ = self.lock.unlock();
        // The last connection out (the exclusive lock proves no other holder is alive; a crashed one
        // lost its lock with its process) marks a clean close when every open since the last clean
        // state also closed cleanly, so the next open can skip `PRAGMA quick_check`. Holders left by
        // a crash keep it dirty and are reset. Opens meanwhile wait for their shared lock (`LOCK_WAIT`).
        if left_cleanly && self.lock.try_lock().is_ok() {
            let _ = in_immediate(&self.conn, |conn| {
                if read_holders(conn)? == 0 {
                    meta_set(conn, META_CLEAN_CLOSE, "1")
                } else {
                    meta_set(conn, META_OPEN_HOLDERS, "0")
                }
            });
            let _ = self.lock.unlock();
        }
    }
}

/// Commits (or rolls back on error) the caller's transaction.
fn finish_txn<T>(conn: &Connection, result: Result<T, String>) -> Result<T, String> {
    match result {
        Ok(value) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| format!("commit: {e}"))?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/// Scan callbacks that keep events in SQLite: load on demand, write each file when the scanner is done
/// with it, and fold evicted archives straight from the database.
struct DbHooks<'c, 'p> {
    conn: &'c Connection,
    rollup_pricing: Option<&'p PricingCatalog>,
    error: Option<String>,
}

impl DbHooks<'_, '_> {
    fn fail(&mut self, err: impl std::fmt::Display) {
        if self.error.is_none() {
            self.error = Some(err.to_string());
        }
    }
}

impl ScanHooks for DbHooks<'_, '_> {
    fn load(&mut self, cursor: &mut FileCursor) {
        if cursor.slot.loaded || self.error.is_some() {
            return;
        }
        if let Some(id) = cursor.slot.id {
            match load_events(self.conn, id) {
                Ok(events) => cursor.events = events,
                Err(err) => return self.fail(format!("load events: {err}")),
            }
        }
        cursor.slot.loaded = true;
    }

    fn flush(&mut self, key: &str, cursor: &mut FileCursor) {
        if self.error.is_some() || !(cursor.slot.loaded || cursor.slot.id.is_none()) {
            return;
        }
        if let Err(err) = write_cursor_with_rollup(
            self.conn,
            Placement::Active(key),
            cursor,
            true,
            self.rollup_pricing,
        ) {
            self.fail(format!("write {key}: {err}"));
        }
    }

    fn evicted_events(
        &mut self,
        evicted: Vec<FileCursor>,
        active: &std::collections::BTreeMap<String, FileCursor>,
        kept: &[FileCursor],
        sink: &mut dyn FnMut(UsageEvent),
    ) {
        if self.error.is_some() {
            return;
        }
        let mut scope = Vec::with_capacity(evicted.len());
        for cursor in &evicted {
            match cursor.slot.id {
                Some(id) if !cursor.slot.loaded => scope.push(id),
                _ => return self.fail("evicted usage archive is not stored"),
            }
        }
        let survivors: Vec<i64> = active
            .values()
            .chain(kept.iter())
            .filter_map(|c| c.slot.id)
            .collect();
        let result = (|| -> rusqlite::Result<()> {
            fill_id_table(self.conn, "usage_kept", &survivors)?;
            visit_deduped(
                self.conn,
                Some(&scope),
                &[],
                Grouping::KeyOnly,
                true,
                &mut |ev| sink(ev.clone()),
            )
        })();
        if let Err(err) = result {
            self.fail(format!("fold evicted archives: {err}"));
        }
    }
}

/// Replaces TEMP table `name` (one `id` column) with `ids`.
pub(super) fn fill_id_table(conn: &Connection, name: &str, ids: &[i64]) -> rusqlite::Result<()> {
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE IF NOT EXISTS {name} (id INTEGER PRIMARY KEY); DELETE FROM temp.{name};"
    ))?;
    let mut stmt = conn.prepare_cached(&format!(
        "INSERT OR IGNORE INTO temp.{name} (id) VALUES (?1)"
    ))?;
    for id in ids {
        stmt.execute([id])?;
    }
    Ok(())
}

/// Creates `path` with `0600` on Unix when missing; `create_new` only creates, never opens.
fn open_private(path: &Path, create_new: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create_new {
        options.create_new(true);
    } else {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

#[derive(Debug)]
enum OpenFailure {
    Corrupt(String),
    Other(String),
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Corrupt(reason) => write!(f, "corrupt usage ledger database: {reason}"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}

fn classify(err: rusqlite::Error) -> OpenFailure {
    match err.sqlite_error_code() {
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
            OpenFailure::Corrupt(err.to_string())
        }
        _ => OpenFailure::Other(err.to_string()),
    }
}

/// A connection from [`open_checked`].
struct Opened {
    conn: Connection,
    /// `PRAGMA quick_check` ran (the last close was not clean, or the last check is a week old).
    checked: bool,
}

/// Takes the shared lock, waiting up to `LOCK_WAIT` while a closing connection or a quarantine holds
/// it exclusively for a moment.
fn lock_shared_waiting(lock: &File) -> Result<(), std::fs::TryLockError> {
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        match lock.try_lock_shared() {
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

/// Runs `f` in one `BEGIN IMMEDIATE` transaction, so a busy database waits for its busy timeout
/// instead of failing a read-to-write upgrade.
fn in_immediate<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match f(conn) {
        Ok(value) => {
            conn.execute_batch("COMMIT")?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/// Adds the account pin to a database that predates it. The schema version stays: an older host names
/// its columns, so it still reads and writes this file.
fn add_credential_column(conn: &Connection) -> rusqlite::Result<()> {
    let missing = |conn: &Connection| {
        conn.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM pragma_table_info('events') \
             WHERE name = 'credential_header_id')",
            [],
            |row| row.get::<_, bool>(0),
        )
    };
    if !missing(conn)? {
        return Ok(());
    }
    in_immediate(conn, |conn| {
        // Another host may have added it while this one waited for the lock.
        if missing(conn)? {
            conn.execute_batch("ALTER TABLE events ADD COLUMN credential_header_id TEXT")?;
        }
        Ok(())
    })
}

fn read_holders(conn: &Connection) -> rusqlite::Result<i64> {
    Ok(meta_get(conn, META_OPEN_HOLDERS)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0))
}

/// The last close was clean and the last `PRAGMA quick_check` passed less than a week ago.
fn clean_and_recently_checked(conn: &Connection) -> rusqlite::Result<bool> {
    if meta_get(conn, META_CLEAN_CLOSE)?.as_deref() != Some("1") {
        return Ok(false);
    }
    let now = now_secs();
    Ok(meta_get(conn, META_QUICK_CHECK_AT)?
        .and_then(|at| at.parse::<u64>().ok())
        .is_some_and(|at| at <= now && now - at < QUICK_CHECK_MAX_AGE_SECS))
}

/// Opens the database, checks it when the last close was not clean (or a week after the last
/// check), and creates or verifies the schema.
fn open_checked(db_path: &Path) -> Result<Opened, OpenFailure> {
    match open_private(db_path, true) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(OpenFailure::Other(format!("create database: {err}"))),
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(db_path, flags).map_err(classify)?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(classify)?;
    let journal = Journal::prepare(&conn, "usage-ledger").map_err(classify)?;
    // Before WAL writes the first page: a new (or rebuilt) file starts incremental.
    sqlite_space::prefer_incremental(&conn).map_err(classify)?;
    let mode = journal.apply(&conn, "NORMAL").map_err(classify)?;
    if !mode.eq_ignore_ascii_case(journal.mode()) {
        return Err(OpenFailure::Other(format!(
            "journal_mode is {mode}, not {}",
            journal.mode()
        )));
    }
    conn.execute_batch("PRAGMA temp_store = FILE;")
        .map_err(classify)?;
    conn.pragma_update(
        None,
        "journal_size_limit",
        sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
    )
    .map_err(classify)?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(classify)?;
    if version > DB_SCHEMA_VERSION {
        return Err(OpenFailure::Other(format!(
            "usage ledger database schema {version} is newer than {DB_SCHEMA_VERSION}"
        )));
    }
    let skip_check =
        version == DB_SCHEMA_VERSION && clean_and_recently_checked(&conn).map_err(classify)?;
    if !skip_check {
        let check: String = conn
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(classify)?;
        if check != "ok" {
            return Err(OpenFailure::Corrupt(check));
        }
    }
    if version < DB_SCHEMA_VERSION {
        conn.execute_batch(&format!(
            "BEGIN IMMEDIATE; {SCHEMA} {SCHEMA_V2} PRAGMA user_version = {DB_SCHEMA_VERSION}; COMMIT;"
        ))
        .map_err(classify)?;
    }
    add_credential_column(&conn).map_err(classify)?;
    ensure_frozen_rollup_table(&conn).map_err(classify)?;
    // In use from here on: a crash before its clean close leaves it dirty for the next open.
    in_immediate(&conn, |conn| {
        let holders = read_holders(conn)?.saturating_add(1);
        meta_set(conn, META_OPEN_HOLDERS, &holders.to_string())?;
        meta_set(conn, META_CLEAN_CLOSE, "0")?;
        if !skip_check {
            meta_set(conn, META_QUICK_CHECK_AT, &now_secs().to_string())?;
        }
        Ok(())
    })
    .map_err(classify)?;
    Ok(Opened {
        conn,
        checked: !skip_check,
    })
}

/// Sets a corrupt database aside (kept, never deleted) under `<db>.corrupt-<secs>` with its sidecars,
/// only while no other connection holds the lock file.
fn quarantine(lock: &File, db_path: &Path, reason: &str) -> Result<(), String> {
    let _ = lock.unlock();
    if let Err(err) = lock.try_lock() {
        let _ = lock.try_lock_shared();
        return Err(format!(
            "corrupt usage ledger database in use elsewhere ({reason}): {err}"
        ));
    }
    let kept = sidecar(db_path, &format!(".corrupt-{}", now_secs()));
    let result = (|| -> std::io::Result<()> {
        std::fs::rename(db_path, &kept)?;
        for suffix in ["-wal", "-shm"] {
            let side = sidecar(db_path, suffix);
            if side.exists() {
                std::fs::rename(&side, sidecar(&kept, suffix))?;
            }
        }
        Ok(())
    })();
    let _ = lock.unlock();
    lock.try_lock_shared()
        .map_err(|e| format!("re-lock usage ledger database: {e}"))?;
    result.map_err(|e| format!("set aside corrupt usage ledger database: {e}"))?;
    tracing::warn!(%reason, kept = %kept.display(), "corrupt usage ledger database set aside; rebuilding");
    Ok(())
}
