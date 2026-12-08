//! SQLite store for the usage ledger's cursors and parsed events (PERF-P1-02).
//!
//! The parsed history used to live in one JSON cursor file that was loaded whole into host memory
//! and rewritten after every changed scan. Here it lives in `<cursor file stem>.sqlite3`: the host keeps
//! only per-file cursor metadata, a scan loads the events of the files it changes and writes them back
//! one file at a time inside a single transaction, and snapshots stream from SQL
//! ([`super::ledger_db_query`]). The legacy JSON file is the rollback checkpoint: imported once,
//! re-exported whenever archived history changes ([`super::ledger_db_import`]).

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};

use super::archive::ScanHooks;
use super::cursor::{CURSOR_SCHEMA_VERSION, CursorStore, FileCursor};
use super::ledger_db_import::{
    ImportOutcome, export_checkpoint, import_legacy, legacy_fingerprint,
};
use super::ledger_db_query::{EVENT_COLUMNS, Grouping, read_event, visit_deduped};
use super::pricing_catalog::PricingCatalog;
use super::scanner::scan_all_with_hooks;
use super::types::{ScanStats, UsageEvent, UsageLedgerConfig};

/// Schema version stored in `PRAGMA user_version`.
const DB_SCHEMA_VERSION: i64 = 1;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const META_GENERATION: &str = "generation";
const META_CHECKPOINT: &str = "checkpoint_fingerprint";
/// Fingerprint value meaning "no legacy file".
pub(super) const FINGERPRINT_ABSENT: &str = "absent";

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

fn insert_events(conn: &Connection, id: i64, events: &[UsageEvent]) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare_cached(&format!(
        "INSERT INTO events (cursor_id, seq, {EVENT_COLUMNS}) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
    ))?;
    for (seq, ev) in events.iter().enumerate() {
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

fn delete_cursor(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1")?
        .execute([id])?;
    conn.prepare_cached("DELETE FROM cursors WHERE id = ?1")?
        .execute([id])?;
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
    let state = state_json(cursor)?;
    let hash = row_hash(placement, &state);
    let (active, file_key, ord) = match placement {
        Placement::Active(key) => (1i64, Some(key), None),
        Placement::Archived(ord) => (0i64, None, Some(ord as i64)),
    };
    let mut wrote = false;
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
                conn.prepare_cached(
                    "UPDATE cursors SET active = ?2, file_key = ?3, archived_ord = ?4, state = ?5 WHERE id = ?1",
                )?
                .execute(params![id, active, file_key, ord, state])?;
                wrote = true;
            }
            id
        }
    };
    let with_events = with_events || cursor.slot.id.is_none();
    if with_events {
        if cursor.slot.id.is_some() {
            conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1")?
                .execute([id])?;
        }
        insert_events(conn, id, &cursor.events)?;
        cursor.slot.stored_events = cursor.events.len() as u64;
        cursor.events = Vec::new();
        cursor.slot.loaded = false;
        wrote = true;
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

/// Deletes every cursor and event (inside the caller's transaction), before a rebuild from the legacy file.
pub(super) fn clear_all(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DELETE FROM events; DELETE FROM cursors;")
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
    /// A failed scan could not reload the committed state: the in-memory store may hold row ids and
    /// offsets of a rolled-back transaction and must be reloaded before the next scan.
    poisoned: bool,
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
        lock.try_lock_shared()
            .map_err(|e| format!("usage ledger database is locked: {e}"))?;

        let conn = match open_checked(&db_path) {
            Ok(conn) => conn,
            Err(OpenFailure::Corrupt(reason)) => {
                quarantine(&lock, &db_path, &reason)?;
                open_checked(&db_path).map_err(|e| e.to_string())?
            }
            Err(other) => return Err(other.to_string()),
        };
        let mut db = Self {
            conn,
            lock,
            db_path,
            legacy_path: legacy_path.to_path_buf(),
            generation: 0,
            known_ids: HashSet::new(),
            poisoned: false,
        };
        db.reconcile_legacy()
            .map_err(|e| format!("legacy import: {e}"))?;
        let store = db.load_store().map_err(|e| format!("load cursors: {e}"))?;
        Ok((db, store))
    }

    /// Imports the legacy file when the database has never seen this version of it: the first open,
    /// or after an older build rewrote it (its history then covers everything the database cannot
    /// re-read from the source logs, because every archive change was exported to it).
    fn reconcile_legacy(&mut self) -> Result<(), String> {
        let conn = &self.conn;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            let current = legacy_fingerprint(&self.legacy_path).map_err(|e| e.to_string())?;
            let recorded = meta_get(conn, META_CHECKPOINT).map_err(|e| e.to_string())?;
            let current_value = current
                .clone()
                .unwrap_or_else(|| FINGERPRINT_ABSENT.to_owned());
            if current.is_none() || recorded.as_deref() == Some(current_value.as_str()) {
                if recorded.is_none() {
                    meta_set(conn, META_CHECKPOINT, &current_value).map_err(|e| e.to_string())?;
                }
                return Ok(());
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
                }
                ImportOutcome::Invalid(reason) => {
                    conn.execute_batch("ROLLBACK TO legacy_import; RELEASE legacy_import")
                        .map_err(|e| e.to_string())?;
                    let kept = sidecar(&self.legacy_path, &format!(".invalid-{}", now_secs()));
                    std::fs::rename(&self.legacy_path, &kept).map_err(|e| e.to_string())?;
                    meta_set(conn, META_CHECKPOINT, FINGERPRINT_ABSENT)
                        .map_err(|e| e.to_string())?;
                    tracing::warn!(%reason, kept = %kept.display(), "invalid usage ledger cursor file set aside");
                }
            }
            Ok(())
        })();
        finish_txn(conn, result)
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
                 FROM cursors c ORDER BY c.active DESC, c.file_key, c.archived_ord, c.id",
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
                let conn = open_checked(&self.db_path).map_err(|e| e.to_string())?;
                self.conn = conn;
                self.load_store().map_err(|e| e.to_string())?
            }
        };
        *store = fresh;
        self.poisoned = false;
        Ok(())
    }

    /// Incremental scan in one write transaction. On any failure nothing is committed and `store` is
    /// reloaded from the database, so it always mirrors committed state.
    pub(crate) fn scan(
        &mut self,
        store: &mut CursorStore,
        config: &UsageLedgerConfig,
        pricing: Option<&PricingCatalog>,
    ) -> Result<(ScanStats, bool), String> {
        if self.poisoned {
            self.recover(store)
                .map_err(|e| format!("usage ledger state not reloaded yet: {e}"))?;
        }
        let result = self.scan_in_txn(store, config, pricing);
        match result {
            Ok(done) => Ok(done),
            Err(err) => {
                if let Err(reload) = self.recover(store) {
                    return Err(format!("{err}; reload failed: {reload}"));
                }
                Err(err)
            }
        }
    }

    fn scan_in_txn(
        &mut self,
        store: &mut CursorStore,
        config: &UsageLedgerConfig,
        pricing: Option<&PricingCatalog>,
    ) -> Result<(ScanStats, bool), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| format!("begin: {e}"))?;
        if read_generation(&self.conn).map_err(|e| e.to_string())? != self.generation {
            *store = self.load_store().map_err(|e| format!("reload: {e}"))?;
        }
        let mut hooks = DbHooks {
            conn: &self.conn,
            error: None,
        };
        let (stats, dirty) = scan_all_with_hooks(config, store, pricing, &mut hooks);
        if let Some(err) = hooks.error {
            return Err(err);
        }
        let archive_changed = self.finalize(store).map_err(|e| format!("write: {e}"))?;
        if archive_changed {
            // Written before COMMIT and recorded in the same transaction: an archive change commits
            // only together with a checkpoint that holds it. If the export fails nothing commits and
            // the next scan tries again.
            let fingerprint = export_checkpoint(&self.conn, &self.legacy_path)
                .map_err(|e| format!("checkpoint export: {e}"))?;
            meta_set(&self.conn, META_CHECKPOINT, &fingerprint).map_err(|e| e.to_string())?;
        }
        let generation = self.generation + 1;
        meta_set(&self.conn, META_GENERATION, &generation.to_string())
            .map_err(|e| e.to_string())?;
        self.conn
            .execute_batch("COMMIT")
            .map_err(|e| format!("commit: {e}"))?;
        self.generation = generation;
        Ok((stats, dirty))
    }

    /// Writes every cursor's final placement and state, deletes cursors that left the store, and
    /// reports whether archived history changed.
    fn finalize(&mut self, store: &mut CursorStore) -> rusqlite::Result<bool> {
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
                if write_cursor(conn, placement, cursor, with_events)?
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
            write(Placement::Active(key), cursor)?;
        }
        for (ord, cursor) in store.archived_files.iter_mut().enumerate() {
            write(Placement::Archived(ord), cursor)?;
        }
        let gone: Vec<i64> = self.known_ids.difference(&present).copied().collect();
        for id in gone {
            delete_cursor(conn, id)?;
            archive_changed = true;
        }
        self.known_ids = present;
        Ok(archive_changed)
    }

    /// Streams the deduplicated history (plus `direct` events) in legacy order inside one read transaction.
    pub(crate) fn visit_snapshot(
        &self,
        direct: &[UsageEvent],
        f: &mut dyn FnMut(&UsageEvent),
    ) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN")
            .map_err(|e| e.to_string())?;
        let result = visit_deduped(&self.conn, None, direct, Grouping::ProviderAndKey, false, f)
            .map_err(|e| e.to_string());
        finish_txn(&self.conn, result)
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
}

impl Drop for LedgerDb {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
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
struct DbHooks<'c> {
    conn: &'c Connection,
    error: Option<String>,
}

impl DbHooks<'_> {
    fn fail(&mut self, err: impl std::fmt::Display) {
        if self.error.is_none() {
            self.error = Some(err.to_string());
        }
    }
}

impl ScanHooks for DbHooks<'_> {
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
        if let Err(err) = write_cursor(self.conn, Placement::Active(key), cursor, true) {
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

/// Opens the database, checks it, and creates or verifies the schema.
fn open_checked(db_path: &Path) -> Result<Connection, OpenFailure> {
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
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(classify)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(OpenFailure::Other(format!(
            "journal_mode is {mode}, not wal"
        )));
    }
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA temp_store = FILE;")
        .map_err(classify)?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(classify)?;
    if check != "ok" {
        return Err(OpenFailure::Corrupt(check));
    }
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(classify)?;
    if version > DB_SCHEMA_VERSION {
        return Err(OpenFailure::Other(format!(
            "usage ledger database schema {version} is newer than {DB_SCHEMA_VERSION}"
        )));
    }
    if version < DB_SCHEMA_VERSION {
        conn.execute_batch(&format!(
            "BEGIN IMMEDIATE; {SCHEMA} PRAGMA user_version = {DB_SCHEMA_VERSION}; COMMIT;"
        ))
        .map_err(classify)?;
    }
    Ok(conn)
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
