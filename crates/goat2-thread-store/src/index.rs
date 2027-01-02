//! `cards.sqlite`: the card index. A cache: one row per thread, rebuildable from the folders.

use std::cell::Cell;
use std::path::Path;

use rusqlite::{Connection, ErrorCode, OpenFlags, params};

use crate::contract::{CardFile, ThreadCard};
use crate::error::Result;
use crate::rollups::RollupWrites;

pub mod event_log_lineage;
mod rollup_rows;
pub mod step_retention;

pub const INDEX_FILE: &str = "cards.sqlite";
pub const SCHEMA_VERSION: i64 = 1;
/// Meta key recording the OS boot identifier while a writable store is open. Cleared durably on
/// clean shutdown; if a subsequent open sees a non-empty boot ID from an *earlier* OS boot, the
/// host experienced an unclean power loss/reboot and `cards.sqlite` is rebuilt from canonical
/// `threads/*/goat.jsonl` logs.
pub const META_UNCLEAN_BOOT_ID: &str = "unclean_boot_id";

/// Stable identifier for the current OS boot (changes on reboot/power loss, never on `SIGKILL`
/// process crash). Returns `None` on platforms without an OS boot identifier, causing
/// [`Index::mark`] to fall back to `synchronous=FULL`.
pub fn os_boot_id() -> Option<&'static str> {
    static BOOT_ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    BOOT_ID.get_or_init(read_os_boot_id).as_deref()
}

#[cfg(target_os = "linux")]
fn read_os_boot_id() -> Option<String> {
    let raw = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(target_os = "macos")]
fn read_os_boot_id() -> Option<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    let mut tv = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let mut len = std::mem::size_of::<libc::timeval>();
    // SAFETY: `mib` has 2 elements and `tv` has `len` writable bytes for `KERN_BOOTTIME`.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            (&mut tv as *mut libc::timeval).cast::<libc::c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len == std::mem::size_of::<libc::timeval>() && tv.tv_sec > 0)
        .then(|| format!("{}.{}", tv.tv_sec, tv.tv_usec))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_os_boot_id() -> Option<String> {
    None
}
/// Cap the WAL journal size after checkpoints (`perf.md` #9: 64 MiB).
pub const JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
/// Run passive WAL checkpoint + incremental vacuum every this many write/delete ops.
const MAINTAIN_EVERY_OPS: u32 = 128;
/// Bytes of the index file SQLite reads through a memory map instead of read() into its own
/// page cache. The index is rebuilt from the thread logs, so a file damaged under the map costs a
/// rebuild, and clean mapped pages are shared with the OS page cache.
pub const MMAP_SIZE_BYTES: i64 = 64 * 1024 * 1024;
/// Secondary indexes older builds created on `cards`. No query filters the table (it is loaded
/// whole and deleted by its primary key), so they only cost every card write; an open drops them.
const DROP_OLD_CARD_INDEXES: &str = "
    DROP INDEX IF EXISTS cards_parent;
    DROP INDEX IF EXISTS cards_status;
    DROP INDEX IF EXISTS cards_cwd;
    DROP INDEX IF EXISTS cards_project;
    DROP INDEX IF EXISTS cards_bot;
    DROP INDEX IF EXISTS cards_kind;
    DROP INDEX IF EXISTS cards_marks;";

/// Why the index was rebuilt from the folders.
#[derive(Debug, Clone)]
pub enum RebuildReason {
    Missing,
    Corrupt(String),
    SchemaMismatch(i64),
    /// A previous rebuild did not finish or could not index every folder.
    Incomplete,
    /// The store is read-only (coordinator decision 1): cards.sqlite is never opened, and the
    /// rows are always built in memory from the thread folders.
    ReadOnly(String),
    /// Asked for (`Store::open_reindexing`, `goat2 doctor --reindex-threads`).
    Requested,
}

impl std::fmt::Display for RebuildReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RebuildReason::Missing => f.write_str("missing"),
            RebuildReason::Corrupt(detail) => write!(f, "corrupt: {detail}"),
            RebuildReason::SchemaMismatch(v) => write!(f, "schema version {v}"),
            RebuildReason::Incomplete => f.write_str("incomplete"),
            RebuildReason::ReadOnly(detail) => {
                write!(f, "read-only, rows built in memory: {detail}")
            }
            RebuildReason::Requested => f.write_str("requested"),
        }
    }
}

/// One stored row.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub dirty: bool,
    pub creating: bool,
    pub active_run: bool,
    /// `CardFile` JSON, absent while a create is in progress.
    pub doc: Option<String>,
}

pub struct Index {
    conn: Connection,
    fsync: bool,
    ops_since_maintain: Cell<u32>,
    /// Rollup rows that go into the next transaction of card rows.
    staged: RollupWrites,
    /// Completed tool-output / reasoning step rows staged for `prunable_steps`.
    staged_steps: Vec<step_retention::StagedStep>,
}

pub fn is_corruption(err: &rusqlite::Error) -> bool {
    matches!(err, rusqlite::Error::SqliteFailure(e, _)
        if e.code == ErrorCode::NotADatabase || e.code == ErrorCode::DatabaseCorrupt)
}

/// True when a stored row decodes to the wrong shape (a NULL id, text where a mark belongs). A cut
/// or zero-filled page can read back as such rows without SQLITE_CORRUPT (SQLite returns the
/// missing bytes of a short read as zeros), so [Index::load_all] treats them as damage in a
/// rebuildable cache.
pub fn is_damaged_row(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::InvalidColumnType(..)
            | rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::IntegralValueOutOfRange(..)
    )
}

fn flush_wal_before_backup(path: &Path) {
    if let Ok(conn) = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
}

/// The longest the copy before a rebuild may take. The host waits for it at start, and the index is made again from the
/// threads with or without it.
const BACKUP_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

fn backup_before_rebuild(path: &Path) {
    if !path.is_file() {
        return;
    }
    let mut backup_os = path.as_os_str().to_owned();
    backup_os.push(".pre-rebuild.bak");
    let backup_path = std::path::PathBuf::from(backup_os);
    let until = std::time::Instant::now() + BACKUP_LIMIT;
    let _ =
        crate::fsutil::clone_file_backup(path, &backup_path, || std::time::Instant::now() < until);
}

fn remove_files(path: &Path) -> std::io::Result<()> {
    let mut removed_any = false;
    for suffix in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        match std::fs::remove_file(&p) {
            Ok(()) => removed_any = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if removed_any && let Some(parent) = path.parent() {
        let _ = crate::fsutil::sync_dir(parent);
    }
    Ok(())
}

impl Index {
    /// Open the index with the default giant-SQLite migration preflight threshold (`32 GiB`).
    /// Returns a fresh empty index plus the reason when it had to be recreated (missing file,
    /// SQLITE_CORRUPT / NOTADB, schema version mismatch). Other errors fail.
    #[cfg(test)]
    pub fn open(path: &Path, fsync: bool) -> Result<(Index, Option<RebuildReason>)> {
        Self::open_with_preflight_limit(
            path,
            fsync,
            crate::sqlite_space::DEFAULT_MIGRATION_PREFLIGHT_MAX_BYTES,
        )
    }

    /// Open the index, failing closed before any destructive rebuild/migration if `path` + `-wal`
    /// meets or exceeds `max_migration_bytes`.
    pub fn open_with_preflight_limit(
        path: &Path,
        fsync: bool,
        max_migration_bytes: u64,
    ) -> Result<(Index, Option<RebuildReason>)> {
        if !path.exists() {
            return Ok((Self::create(path, fsync)?, Some(RebuildReason::Missing)));
        }
        match Self::open_existing(path, fsync) {
            Ok(Ok(index)) => Ok((index, None)),
            Ok(Err(Some(version))) => {
                crate::sqlite_space::check_migration_preflight(path, max_migration_bytes)?;
                flush_wal_before_backup(path);
                backup_before_rebuild(path);
                Ok((
                    Self::create(path, fsync)?,
                    Some(RebuildReason::SchemaMismatch(version)),
                ))
            }
            Ok(Err(None)) => {
                crate::sqlite_space::check_migration_preflight(path, max_migration_bytes)?;
                Ok((Self::create(path, fsync)?, Some(RebuildReason::Incomplete)))
            }
            Err(e) if is_corruption(&e) || is_damaged_row(&e) => {
                crate::sqlite_space::check_migration_preflight(path, max_migration_bytes)?;
                backup_before_rebuild(path);
                Ok((
                    Self::create(path, fsync)?,
                    Some(RebuildReason::Corrupt(e.to_string())),
                ))
            }
            Err(e) => Err(crate::error::StoreError::index_open(path, e)),
        }
    }

    fn open_existing(
        path: &Path,
        fsync: bool,
    ) -> rusqlite::Result<std::result::Result<Index, Option<i64>>> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != SCHEMA_VERSION {
            drop(conn);
            return Ok(Err(Some(version)));
        }
        conn.query_row("SELECT count(*) FROM cards", [], |r| r.get::<_, i64>(0))?;
        // Rows are only trusted once a rebuild committed its completion marker.
        let complete: Option<String> =
            match conn.query_row("SELECT value FROM meta WHERE key = 'complete'", [], |r| {
                r.get(0)
            }) {
                Ok(v) => Some(v),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(e),
            };
        if complete.as_deref() != Some("1") {
            drop(conn);
            return Ok(Err(None));
        }
        // If a previous writable store exited uncleanly AND the OS rebooted/lost power since then,
        // unsynced `synchronous=NORMAL` WAL frames may have rolled back. Rebuild from canonical
        // `threads/*/goat.jsonl` logs so no active run settlement, card update, or delete is missed.
        let unclean_boot: Option<String> = match conn.query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![META_UNCLEAN_BOOT_ID],
            |r| r.get(0),
        ) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e),
        };
        if let Some(stored) = unclean_boot.as_deref().filter(|s| !s.is_empty())
            && os_boot_id() != Some(stored)
        {
            drop(conn);
            return Ok(Err(None));
        }
        // Best effort: a file that keeps them still works, only its writes stay slower.
        let _ = conn.execute_batch(DROP_OLD_CARD_INDEXES);
        conn.execute_batch(rollup_rows::TABLES)?;
        conn.execute_batch(event_log_lineage::TABLES)?;
        conn.execute_batch(step_retention::TABLES)?;
        let index = Index {
            conn,
            fsync,
            ops_since_maintain: Cell::new(0),
            staged: RollupWrites::default(),
            staged_steps: Vec::new(),
        };
        index.configure()?;
        let _ = index.maintain();
        Ok(Ok(index))
    }

    /// Close this connection, capture a best-effort safety backup, delete the files and start an
    /// empty index at `path`, failing closed before touching disk when `path` + `-wal` meets or
    /// exceeds `max_migration_bytes`.
    pub fn recreate_with_preflight_limit(
        &mut self,
        path: &Path,
        max_migration_bytes: u64,
    ) -> Result<()> {
        crate::sqlite_space::check_migration_preflight(path, max_migration_bytes)?;
        let placeholder = Connection::open_in_memory()?;
        drop(std::mem::replace(&mut self.conn, placeholder));
        backup_before_rebuild(path);
        *self = Self::create(path, self.fsync)?;
        Ok(())
    }

    fn create(path: &Path, fsync: bool) -> Result<Index> {
        remove_files(path)?;
        let conn =
            Connection::open(path).map_err(|e| crate::error::StoreError::index_open(path, e))?;
        match Self::init(conn, fsync) {
            Ok(index) => Ok(index),
            Err(crate::error::StoreError::Index(e)) => {
                Err(crate::error::StoreError::index_open(path, e))
            }
            Err(e) => Err(e),
        }
    }

    /// An empty index that lives in memory only (a read-only store's rebuilt rows).
    pub fn in_memory() -> Result<Index> {
        Self::init(Connection::open_in_memory()?, false)
    }

    fn init(conn: Connection, fsync: bool) -> Result<Index> {
        let index = Index {
            conn,
            fsync,
            ops_since_maintain: Cell::new(0),
            staged: RollupWrites::default(),
            staged_steps: Vec::new(),
        };
        index.configure()?;
        index.conn.execute_batch(rollup_rows::TABLES)?;
        index.conn.execute_batch(event_log_lineage::TABLES)?;
        index.conn.execute_batch(step_retention::TABLES)?;
        index.conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE cards (
               id TEXT PRIMARY KEY,
               card_seq INTEGER NOT NULL DEFAULT 0,
               kind TEXT, status TEXT, parent_thread_id TEXT, bot_id TEXT, project_id TEXT, cwd TEXT,
               archived INTEGER NOT NULL DEFAULT 0,
               updated_at TEXT,
               dirty INTEGER NOT NULL DEFAULT 0,
               creating INTEGER NOT NULL DEFAULT 0,
               active_run INTEGER NOT NULL DEFAULT 0,
               doc TEXT);
             PRAGMA user_version = 1;",
        )?;
        Ok(index)
    }
    fn configure(&self) -> rusqlite::Result<()> {
        self.conn
            .execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
        self.conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))?;
        self.conn.query_row(
            &format!("PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT_BYTES}"),
            [],
            |r| r.get::<_, i64>(0),
        )?;
        // Sorts and temporary b-trees stay in memory instead of temp files.
        self.conn.pragma_update(None, "temp_store", "MEMORY")?;
        self.conn
            .pragma_update(None, "mmap_size", MMAP_SIZE_BYTES)?;
        self.set_sync(false)
    }

    /// Reclaim a bounded batch of freelist pages and checkpoint the WAL passively without
    /// blocking readers or hot writers (`perf.md` #9).
    pub fn maintain(&self) -> rusqlite::Result<()> {
        self.ops_since_maintain.set(0);
        let _ = crate::sqlite_space::reclaim_after_commit(&self.conn);
        let _ = self
            .conn
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            });
        Ok(())
    }

    /// Write the database again without the pages deleted rows left behind, empty the WAL, and
    /// remove the copy a rebuild keeps. Returns false when SQLite reports the database busy: old
    /// pages may then remain, and the caller tries again later.
    pub fn scrub(&self) -> rusqlite::Result<bool> {
        self.conn.execute_batch("VACUUM;")?;
        let busy = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                r.get::<_, i64>(0)
            })?;
        Ok(busy == 0)
    }

    /// Run one measured `PRAGMA incremental_vacuum` step so the store can drop its mutex while resting.
    pub fn idle_reclaim_step(
        &self,
        batch_pages: u32,
    ) -> crate::sqlite_space::DutyCycledStepOutcome {
        crate::sqlite_space::duty_cycled_vacuum_step(&self.conn, batch_pages).unwrap_or(
            crate::sqlite_space::DutyCycledStepOutcome {
                done: true,
                ..Default::default()
            },
        )
    }

    /// Record a new host boot in `event_log_runs` and compute per-boot sequence upper bounds.
    pub fn record_event_log_boot(
        &mut self,
        started_after_override: Option<u64>,
    ) -> Result<event_log_lineage::EventLogLineage> {
        event_log_lineage::EventLogLineage::open_and_record_boot(
            &mut self.conn,
            started_after_override,
        )
    }

    /// Lazily persist a thread's pre-mutation sequence bound for the current boot.
    pub fn persist_thread_mutation_bound(
        &self,
        thread_id: &str,
        current_run_seq: i64,
        boot_applied_seq: u64,
    ) -> Result<()> {
        event_log_lineage::persist_thread_mutation_bound(
            &self.conn,
            thread_id,
            current_run_seq,
            boot_applied_seq,
        )
    }

    /// Stage completed tool-output / reasoning step metadata for the next card transaction.
    pub fn stage_steps(&mut self, steps: impl IntoIterator<Item = step_retention::StagedStep>) {
        self.staged_steps.extend(steps);
    }

    /// Backfill `thread_lineage_state` from `cards` once for upgraded databases before pruning.
    /// Returns `false` if any card row cannot be decoded (fail closed: skip pruning).
    pub fn backfill_lineage_state_if_needed(&mut self) -> Result<bool> {
        step_retention::backfill_lineage_state_if_needed(&mut self.conn)
    }

    /// Execute one atomic `BEGIN IMMEDIATE` `DELETE ... RETURNING` retention batch.
    pub fn prune_steps_batch(
        &mut self,
        policy: &step_retention::StepRetentionPolicy,
        now_ms: i64,
    ) -> Result<(Vec<step_retention::PrunedStep>, u32)> {
        step_retention::prune_steps_batch(&mut self.conn, policy, now_ms)
    }

    /// Run `truncate_wal_if_idle` on the index connection (used during shutdown drain).
    pub fn truncate_wal_if_idle(&self) -> bool {
        crate::sqlite_space::truncate_wal_if_idle(&self.conn).unwrap_or(false)
    }

    /// Run [`Self::maintain`] once enough write/delete operations have accumulated.
    pub fn maybe_maintain(&self) {
        if self.ops_since_maintain.get() >= MAINTAIN_EVERY_OPS {
            let _ = self.maintain();
        }
    }

    fn note_ops(&self, delta: u32) {
        self.ops_since_maintain
            .set(self.ops_since_maintain.get().saturating_add(delta));
    }

    fn set_sync(&self, durable: bool) -> rusqlite::Result<()> {
        let mode = match (self.fsync, durable) {
            (false, _) => "OFF",
            (true, true) => "FULL",
            (true, false) => "NORMAL",
        };
        self.conn
            .execute_batch(&format!("PRAGMA synchronous={mode}"))
    }

    pub fn load_all(&self) -> rusqlite::Result<Vec<Row>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, dirty, creating, active_run, doc FROM cards")?;
        let rows = stmt.query_map([], |r| {
            Ok(Row {
                id: r.get(0)?,
                dirty: r.get::<_, i64>(1)? != 0,
                creating: r.get::<_, i64>(2)? != 0,
                active_run: r.get::<_, i64>(3)? != 0,
                doc: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    /// Set the dirty/creating marks before the caller appends to the log.
    ///
    /// On platforms with a kernel boot ID (macOS, Linux), `cards.sqlite` stays on WAL
    /// `PRAGMA synchronous=NORMAL` (zero `F_FULLFSYNC` under `self.shared` on hot appends):
    /// - Process crashes (`SIGKILL`, panic, OOM) on the same boot preserve the WAL in the OS page
    ///   cache, so `dirty=1` is recovered on restart.
    /// - OS power loss / kernel panic changes `os_boot_id()`, which mismatches the durably stored
    ///   `META_UNCLEAN_BOOT_ID` and triggers a clean rebuild from canonical `threads/*/goat.jsonl`.
    ///
    /// Falls back to [`Self::mark_durable`] (`synchronous=FULL`) if the platform lacks a boot ID.
    pub fn mark(&self, id: &str, dirty: bool, creating: bool) -> Result<()> {
        if os_boot_id().is_none() {
            return self.mark_durable(id, dirty, creating);
        }
        self.conn.execute(
            "INSERT INTO cards (id, dirty, creating) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET dirty = excluded.dirty, creating = excluded.creating,
               doc = CASE WHEN excluded.creating = 1 THEN NULL ELSE doc END
             WHERE cards.dirty IS NOT excluded.dirty
                OR cards.creating IS NOT excluded.creating
                OR (excluded.creating = 1 AND cards.doc IS NOT NULL)",
            params![id, dirty as i64, creating as i64],
        )?;
        Ok(())
    }

    /// Durable variant of [`Self::mark`] (`PRAGMA synchronous=FULL`) for rare structural
    /// transitions (`create_thread`, `delete_thread`, `purge_connector_data`) that mutate
    /// directory/log layout before updating the index row.
    pub fn mark_durable(&self, id: &str, dirty: bool, creating: bool) -> Result<()> {
        self.set_sync(true)?;
        let result = self.conn.execute(
            "INSERT INTO cards (id, dirty, creating) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET dirty = excluded.dirty, creating = excluded.creating,
               doc = CASE WHEN excluded.creating = 1 THEN NULL ELSE doc END
             WHERE cards.dirty IS NOT excluded.dirty
                OR cards.creating IS NOT excluded.creating
                OR (excluded.creating = 1 AND cards.doc IS NOT NULL)",
            params![id, dirty as i64, creating as i64],
        );
        self.set_sync(false)?;
        result?;
        Ok(())
    }

    /// Write card rows in one transaction. `dirty` is stored as given; `creating` is cleared.
    pub fn upsert(&mut self, rows: &[(&ThreadCard, bool, bool, String)]) -> Result<()> {
        self.write_rows(rows, false)
    }

    /// Write card rows in one durable transaction (`synchronous=FULL`) so the row survives power
    /// loss before the caller unlinks a durable intent marker.
    pub fn upsert_durable(&mut self, rows: &[(&ThreadCard, bool, bool, String)]) -> Result<()> {
        self.set_sync(true)?;
        let result = self.write_rows(rows, false);
        self.set_sync(false)?;
        result
    }

    /// Write the rebuilt rows and, when every folder was indexed, the completion marker, in one
    /// durable transaction. Without the marker the next start rebuilds again.
    pub fn finish_rebuild(
        &mut self,
        rows: &[(&ThreadCard, bool, bool, String)],
        complete: bool,
    ) -> Result<()> {
        self.set_sync(true)?;
        let result = self.write_rows(rows, complete);
        self.set_sync(false)?;
        result
    }

    fn write_rows(
        &mut self,
        rows: &[(&ThreadCard, bool, bool, String)],
        mark_complete: bool,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO cards (id, card_seq, kind, status, parent_thread_id, bot_id, project_id,
                   cwd, archived, updated_at, dirty, creating, active_run, doc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, ?12, ?13)
                 ON CONFLICT(id) DO UPDATE SET card_seq = excluded.card_seq, kind = excluded.kind,
                   status = excluded.status, parent_thread_id = excluded.parent_thread_id,
                   bot_id = excluded.bot_id, project_id = excluded.project_id, cwd = excluded.cwd,
                   archived = excluded.archived, updated_at = excluded.updated_at,
                   dirty = excluded.dirty, creating = 0, active_run = excluded.active_run,
                   doc = excluded.doc
                 WHERE cards.card_seq IS NOT excluded.card_seq
                    OR cards.kind IS NOT excluded.kind
                    OR cards.status IS NOT excluded.status
                    OR cards.parent_thread_id IS NOT excluded.parent_thread_id
                    OR cards.bot_id IS NOT excluded.bot_id
                    OR cards.project_id IS NOT excluded.project_id
                    OR cards.cwd IS NOT excluded.cwd
                    OR cards.archived IS NOT excluded.archived
                    OR cards.updated_at IS NOT excluded.updated_at
                    OR cards.dirty IS NOT excluded.dirty
                    OR cards.creating IS NOT 0
                    OR cards.active_run IS NOT excluded.active_run
                    OR cards.doc IS NOT excluded.doc",
            )?;
            for (card, dirty, active_run, doc) in rows {
                stmt.execute(params![
                    card.id.as_str(),
                    card.card_seq as i64,
                    serde_json::to_value(&card.kind)?
                        .as_str()
                        .unwrap_or_default(),
                    serde_json::to_value(&card.status)?
                        .as_str()
                        .unwrap_or_default(),
                    card.parent
                        .as_ref()
                        .map(|p| p.thread_id.as_str().to_owned()),
                    card.bot_id.as_ref().map(|b| b.as_str().to_owned()),
                    card.project_id.as_ref().map(|p| p.as_str().to_owned()),
                    card.engine.cwd,
                    card.archived_at.is_some() as i64,
                    card.updated_at,
                    *dirty as i64,
                    *active_run as i64,
                    doc,
                ])?;
                let mut protection = step_retention::ThreadProtectionState::from_card_and_fold(
                    card,
                    None,
                    *active_run,
                );
                if doc.contains("\"pendingHandoff\"") {
                    protection.has_pending_transfer = true;
                }
                step_retention::upsert_lineage_state(&tx, &protection)?;
            }
        }
        if mark_complete {
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('complete', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value
                 WHERE meta.value IS NOT excluded.value",
                [],
            )?;
        }
        rollup_rows::write(&tx, &self.staged)?;
        step_retention::upsert_prunable_steps(&tx, &self.staged_steps)?;
        tx.commit()?;
        self.staged = RollupWrites::default();
        self.staged_steps.clear();
        self.note_ops(rows.len().clamp(1, u32::MAX as usize) as u32);
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        // One statement batch in one transaction: a mark must not outlive its thread's row.
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM cards WHERE id = ?1", params![id])?;
        tx.execute("DELETE FROM thread_marks WHERE id = ?1", params![id])?;
        event_log_lineage::delete_thread_bounds(&tx, id)?;
        step_retention::delete_thread(&tx, id)?;
        tx.commit()?;
        self.note_ops(8);
        self.maybe_maintain();
        Ok(())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value
             WHERE meta.value IS NOT excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Durably persist one `meta` key (`PRAGMA synchronous=FULL`), used once on store open/close
    /// for [`META_UNCLEAN_BOOT_ID`].
    pub fn set_meta_durable(&self, key: &str, value: &str) -> Result<()> {
        self.set_sync(true)?;
        let result = self.set_meta(key, value);
        self.set_sync(false)?;
        result
    }
}

/// Decode a row's `doc`.
/// A cached card file this build folds: its `v` must be the one `CardFile::new` writes for its
/// card and fold (v 3 with a goal, v 2 while a provider handoff is pending, else v 1). Anything else is a cache miss,
/// so the thread is rebuilt from its log.
pub fn decode_doc(doc: &str) -> Option<CardFile> {
    serde_json::from_str::<CardFile>(doc)
        .ok()
        .filter(|f| f.v == CardFile::version_for_card(&f.card, &f.fold))
}

/// Decode clean rows in parallel for large indexes. The results retain SQLite's row order;
/// installation and recovery remain serial. Dirty and creating rows are handled by the caller.
pub fn decode_clean_rows(rows: &[Row]) -> std::io::Result<Vec<Option<CardFile>>> {
    const MIN_ROWS_PER_WORKER: usize = 128;
    const MAX_WORKERS: usize = 4;
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKERS)
        .min((rows.len() / MIN_ROWS_PER_WORKER).max(1));
    decode_clean_rows_with_workers(rows, workers)
}

fn decode_clean_rows_with_workers(
    rows: &[Row],
    workers: usize,
) -> std::io::Result<Vec<Option<CardFile>>> {
    let mut decoded: Vec<Option<CardFile>> = (0..rows.len()).map(|_| None).collect();
    let chunk_size = rows.len().div_ceil(workers).max(1);
    let decode = |rows: &[Row], output: &mut [Option<CardFile>]| {
        for (row, result) in rows.iter().zip(output) {
            if !row.dirty && !row.creating && !row.active_run {
                *result = row.doc.as_deref().and_then(decode_doc);
            }
        }
    };
    if workers == 1 {
        decode(rows, &mut decoded);
    } else {
        std::thread::scope(|scope| {
            for (input, output) in rows.chunks(chunk_size).zip(decoded.chunks_mut(chunk_size)) {
                std::thread::Builder::new().spawn_scoped(scope, move || decode(input, output))?;
            }
            Ok::<_, std::io::Error>(())
        })?;
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_clean_decode_preserves_order_and_skips_recovery_rows() {
        let valid = include_str!("../../goat2-contracts/tests/fixtures/card_file/example.json");
        let rows: Vec<_> = (0..300)
            .map(|i| {
                let mut doc: serde_json::Value = serde_json::from_str(valid).unwrap();
                doc["card"]["cardSeq"] = i.into();
                Row {
                    id: i.to_string(),
                    dirty: i % 17 == 0,
                    creating: i % 19 == 0,
                    active_run: i % 23 == 0,
                    doc: Some(if i % 13 == 0 {
                        "{bad".into()
                    } else {
                        doc.to_string()
                    }),
                }
            })
            .collect();
        let serial = decode_clean_rows_with_workers(&rows, 1).unwrap();
        let parallel = decode_clean_rows_with_workers(&rows, 4).unwrap();
        assert!(serial.iter().any(Option::is_some));
        for ((row, expected), actual) in rows.iter().zip(serial).zip(parallel) {
            assert_eq!(
                expected.as_ref().map(|v| serde_json::to_value(v).unwrap()),
                actual.as_ref().map(|v| serde_json::to_value(v).unwrap()),
                "row {}",
                row.id
            );
            if row.dirty
                || row.creating
                || row.active_run
                || row.id.parse::<usize>().unwrap() % 13 == 0
            {
                assert!(actual.is_none());
            }
        }
    }

    /// Secondary indexes on `cards` (the primary key's automatic index has no SQL).
    fn card_secondary_indexes(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'index' AND tbl_name = 'cards' AND sql IS NOT NULL ORDER BY name",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// The secondary indexes builds before this one created (no query filters `cards`).
    const OLD_CARD_INDEXES: &str = "
        CREATE INDEX cards_parent ON cards(parent_thread_id);
        CREATE INDEX cards_status ON cards(status);
        CREATE INDEX cards_cwd ON cards(cwd);
        CREATE INDEX cards_project ON cards(project_id);
        CREATE INDEX cards_bot ON cards(bot_id);
        CREATE INDEX cards_kind ON cards(kind);
        CREATE INDEX cards_marks ON cards(dirty, active_run);";

    #[test]
    fn a_new_index_has_no_secondary_card_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let (index, _) = Index::open(&dir.path().join(INDEX_FILE), false).unwrap();
        assert_eq!(card_secondary_indexes(&index.conn), Vec::<String>::new());
    }

    #[test]
    fn an_older_index_file_drops_its_card_indexes_on_open_without_a_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let (index, _) = Index::open(&path, false).unwrap();
        index.conn.execute_batch(OLD_CARD_INDEXES).unwrap();
        index.mark("t-1", true, false).unwrap();
        index.set_meta("complete", "1").unwrap();
        assert_eq!(card_secondary_indexes(&index.conn).len(), 7);
        drop(index);

        let (reopened, reason) = Index::open(&path, false).unwrap();
        assert!(reason.is_none(), "kept, not rebuilt: {reason:?}");
        assert_eq!(card_secondary_indexes(&reopened.conn), Vec::<String>::new());
        let rows = reopened.load_all().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "t-1");
        assert!(rows[0].dirty);
    }

    #[test]
    fn new_index_enables_incremental_auto_vacuum_wal_and_journal_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let (index, reason) = Index::open(&path, true).unwrap();
        assert!(matches!(reason, Some(RebuildReason::Missing)));

        let journal_mode: String = index
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

        // SQLite PRAGMA auto_vacuum: 0=NONE, 1=FULL, 2=INCREMENTAL.
        let auto_vacuum: i64 = index
            .conn
            .query_row("PRAGMA auto_vacuum", [], |r| r.get(0))
            .unwrap();
        assert_eq!(auto_vacuum, 2);

        let limit: i64 = index
            .conn
            .query_row("PRAGMA journal_size_limit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(limit, JOURNAL_SIZE_LIMIT_BYTES);

        // Mark complete and reopen to verify existing DB open preserves PRAGMAs and runs
        // maintenance cleanly.
        index.set_meta("complete", "1").unwrap();
        drop(index);

        let (reopened, reason) = Index::open(&path, true).unwrap();
        assert!(reason.is_none(), "{reason:?}");
        let reopened_limit: i64 = reopened
            .conn
            .query_row("PRAGMA journal_size_limit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(reopened_limit, JOURNAL_SIZE_LIMIT_BYTES);
        let reopened_vacuum: i64 = reopened
            .conn
            .query_row("PRAGMA auto_vacuum", [], |r| r.get(0))
            .unwrap();
        assert_eq!(reopened_vacuum, 2);
        // Per connection, so the reopened index sets them again. temp_store: 2 = MEMORY.
        let temp_store: i64 = reopened
            .conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(temp_store, 2);
        let mmap: i64 = reopened
            .conn
            .query_row("PRAGMA mmap_size", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mmap, MMAP_SIZE_BYTES);
        reopened.maintain().unwrap();
    }

    #[test]
    fn mark_stays_on_synchronous_normal_in_wal_and_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let (index, _) = Index::open(&path, true).unwrap();

        // SQLite PRAGMA synchronous: 0=OFF, 1=NORMAL, 2=FULL.
        let sync_before: i64 = index
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            sync_before, 1,
            "cards.sqlite WAL index must open with synchronous=NORMAL (1)"
        );

        index.mark("thr-normal-1", true, false).unwrap();
        index.mark("thr-creating-2", true, true).unwrap();
        index.set_meta("complete", "1").unwrap();

        let sync_after: i64 = index
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            sync_after, 1,
            "Index::mark must stay on synchronous=NORMAL (1) without toggling FULL"
        );
        drop(index);

        let (reopened, reason) = Index::open(&path, true).unwrap();
        assert!(
            reason.is_none(),
            "clean WAL reopen should not rebuild: {reason:?}"
        );
        let mut rows = reopened.load_all().unwrap();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "thr-creating-2");
        assert!(rows[0].dirty && rows[0].creating);
        assert_eq!(rows[1].id, "thr-normal-1");
        assert!(rows[1].dirty && !rows[1].creating);
    }

    #[test]
    fn unclean_previous_boot_id_forces_rebuild_while_same_boot_or_clean_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let (index, _) = Index::open(&path, true).unwrap();
        index.mark("thr-1", true, false).unwrap();
        index.set_meta("complete", "1").unwrap();

        // Same boot ID (process crash / SIGKILL without reboot): WAL intact -> loads without rebuild.
        let current = os_boot_id().expect("Linux/macOS must expose an OS boot ID");
        index
            .set_meta_durable(META_UNCLEAN_BOOT_ID, current)
            .unwrap();
        drop(index);
        let (reopened, reason) = Index::open(&path, true).unwrap();
        assert!(
            reason.is_none(),
            "same-boot unclean reopen must reuse intact WAL: {reason:?}"
        );

        // Clean shutdown clears META_UNCLEAN_BOOT_ID -> loads without rebuild.
        reopened.set_meta_durable(META_UNCLEAN_BOOT_ID, "").unwrap();
        drop(reopened);
        let (clean, reason) = Index::open(&path, true).unwrap();
        assert!(
            reason.is_none(),
            "clean shutdown must load without rebuild: {reason:?}"
        );

        // Stale boot ID from a prior OS boot (power loss / reboot while open) -> forces rebuild.
        clean
            .set_meta_durable(META_UNCLEAN_BOOT_ID, "prior-boot-before-power-loss")
            .unwrap();
        drop(clean);
        let (_rebuilt, reason) = Index::open(&path, true).unwrap();
        assert!(
            matches!(reason, Some(RebuildReason::Incomplete)),
            "power-loss boot ID mismatch must force rebuild, got {reason:?}"
        );
    }
}
