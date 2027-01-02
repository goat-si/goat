//! Bounded SQLite space reclaim and WAL hygiene shared by the host's SQLite files.
//!
//! - Reclaim: `PRAGMA incremental_vacuum(N)` in bounded batches. A page count below 1 makes
//!   SQLite clear the whole freelist, so a zero request does not run the pragma at all.
//! - Auto-vacuum: [prefer_incremental] asks for `auto_vacuum = INCREMENTAL` on a file with no
//!   pages yet. An older file keeps `NONE` until [convert_to_incremental] runs its one full VACUUM,
//!   which callers cap by file size.
//! - WAL: [JOURNAL_SIZE_LIMIT_BYTES] for `PRAGMA journal_size_limit`, and [truncate_wal_if_idle]
//!   to cut the WAL file back to zero bytes without waiting on readers or writers.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode};

mod duty_vacuum;
mod fts_heal;
pub use duty_vacuum::{
    DUTY_VACUUM_BATCH_PAGES, DUTY_VACUUM_MAX_BATCHES, DUTY_VACUUM_MAX_DURATION,
    DUTY_VACUUM_MAX_REST, DUTY_VACUUM_REST_MULTIPLIER, DutyCycledStepOutcome,
    DutyCycledVacuumConfig, DutyCycledVacuumReport, duty_cycled_incremental_vacuum,
    duty_cycled_incremental_vacuum_with_sleeper, duty_cycled_vacuum_step, resolve_sqlite_wal_path,
};
pub use fts_heal::{FtsCheck, FtsHealth, heal_fts, is_damage};

/// Default maximum combined SQLite main + WAL size (`32 GiB`) permitted before a destructive or
/// full-rewrite schema migration/rebuild runs. Above or equal to this threshold, preflight fails
/// closed so startup does not OOM or exhaust disk space rewriting a giant database.
pub const DEFAULT_MIGRATION_PREFLIGHT_MAX_BYTES: u64 = 32 * 1024 * 1024 * 1024;

/// Size telemetry returned by [`check_migration_preflight`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPreflightReport {
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub total_bytes: u64,
    pub threshold_bytes: u64,
}

/// Fail-closed error returned when a SQLite database + WAL exceeds the migration preflight budget
/// or its metadata cannot be inspected.
#[derive(Debug, thiserror::Error)]
pub enum MigrationPreflightError {
    #[error("sqlite migration preflight io error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "refusing destructive SQLite migration on {path}: database + WAL size ({total_bytes} bytes = {db_bytes} DB + {wal_bytes} WAL) meets or exceeds preflight threshold ({threshold_bytes} bytes); back up, compact, or archive the database before retrying"
    )]
    ExceedsThreshold {
        path: PathBuf,
        db_bytes: u64,
        wal_bytes: u64,
        total_bytes: u64,
        threshold_bytes: u64,
    },
}

fn file_size_or_zero(path: &Path) -> Result<u64, MigrationPreflightError> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.len()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(source) => Err(MigrationPreflightError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Returns `(db_bytes, wal_bytes)` for a SQLite file and its `-wal` sidecar (resolving
/// symlinked DB paths so `<canonical>-wal` is inspected accurately).
/// Missing files report `0`; all other filesystem errors fail closed.
pub fn sqlite_db_and_wal_bytes(db_path: &Path) -> Result<(u64, u64), MigrationPreflightError> {
    let db_bytes = file_size_or_zero(db_path)?;
    let wal_path = resolve_sqlite_wal_path(db_path);
    let wal_bytes = file_size_or_zero(&wal_path)?;
    Ok((db_bytes, wal_bytes))
}

/// Checks combined SQLite main + WAL size against `max_bytes` before running a destructive or
/// rewrite schema migration. Fails closed when `db_bytes + wal_bytes >= max_bytes`.
pub fn check_migration_preflight(
    db_path: &Path,
    max_bytes: u64,
) -> Result<MigrationPreflightReport, MigrationPreflightError> {
    let (db_bytes, wal_bytes) = sqlite_db_and_wal_bytes(db_path)?;
    let total_bytes = db_bytes.saturating_add(wal_bytes);
    if total_bytes >= max_bytes {
        return Err(MigrationPreflightError::ExceedsThreshold {
            path: db_path.to_path_buf(),
            db_bytes,
            wal_bytes,
            total_bytes,
            threshold_bytes: max_bytes,
        });
    }
    Ok(MigrationPreflightReport {
        db_bytes,
        wal_bytes,
        total_bytes,
        threshold_bytes: max_bytes,
    })
}

struct ExclusiveLockGuard<'a> {
    conn: &'a Connection,
}

impl<'a> ExclusiveLockGuard<'a> {
    fn enter(conn: &'a Connection) -> rusqlite::Result<Self> {
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        Ok(Self { conn })
    }
}

impl Drop for ExclusiveLockGuard<'_> {
    fn drop(&mut self) {
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK;");
        }
        let _ = self.conn.pragma_update(None, "locking_mode", "NORMAL");
        // Switching `locking_mode` to NORMAL only schedules release; SQLite releases the OS
        // exclusive lock on the next real pager-touching read (`SELECT 1` skips the pager).
        let _ = self
            .conn
            .query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()));
    }
}

/// Exclusively checkpoints a WAL-mode database and switches it back to rollback (`DELETE`)
/// journal mode so a migration can safely roll back or cleanly detach sidecar files.
///
/// Must be called outside an active transaction. Honors the connection's `busy_timeout`, fails
/// closed if another connection holds a conflicting lock, and always restores
/// `PRAGMA locking_mode = NORMAL` (releasing the OS exclusive lock) before returning.
pub fn exit_wal_for_rollback(conn: &Connection) -> rusqlite::Result<String> {
    if !conn.is_autocommit() {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISUSE),
            Some("exit_wal_for_rollback must run outside an active transaction".into()),
        ));
    }
    let _guard = ExclusiveLockGuard::enter(conn)?;
    // Acquire and verify exclusive ownership of the database before touching WAL/journal mode.
    conn.execute_batch("BEGIN EXCLUSIVE; COMMIT;")?;
    let (busy, _, _): (i64, i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("WAL checkpoint remained busy under exclusive lock".into()),
        ));
    }
    let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some(format!(
                "expected SQLite journal_mode=delete after WAL exit, got {mode}"
            )),
        ));
    }
    Ok(mode.to_ascii_lowercase())
}

/// Free pages may use at most this fraction of the database file.
pub const FREE_BUDGET_PERCENT: u64 = 5;
/// And never more than 64 MiB, whichever is smaller.
pub const FREE_BUDGET_CAP_BYTES: u64 = 64 << 20;
/// Commit-path reclaim never asks for more pages than this.
pub const COMMIT_RECLAIM_MAX_PAGES: u32 = 256;
/// Idle reclaim frees at most this many pages per call.
pub const RECLAIM_BATCH_SIZE: u32 = 4;
/// `PRAGMA journal_size_limit` for WAL files: after a checkpoint resets the WAL, SQLite cuts a
/// larger file back to this size (the workspace's 64 MiB limit).
pub const JOURNAL_SIZE_LIMIT_BYTES: i64 = crate::index::JOURNAL_SIZE_LIMIT_BYTES;

/// What one look at a database's free pages found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub page_size: u64,
    pub page_count: u64,
    pub freelist_pages: u64,
    /// PRAGMA auto_vacuum is INCREMENTAL (2). Other modes cannot shrink without a full vacuum.
    pub incremental: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleStep {
    /// The freelist is inside the budget, or this call could not free a page.
    Done,
    /// More pages sit above the budget.
    More,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupMethod {
    /// APFS clone (clonefile, the same copy as cp -c).
    Clone,
    /// Ordinary byte copy. Used off macOS and when clonefile refuses the volume.
    Copy,
}

/// The auto-vacuum mode a connection found or set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoVacuum {
    /// `auto_vacuum = INCREMENTAL`: freelist pages can be returned to the file system.
    Incremental,
    /// An existing file in another mode. Only a full VACUUM changes it ([convert_to_incremental]).
    Legacy,
}

/// What one [maintain] call did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Maintenance {
    /// Freelist pages returned to the file system.
    pub freed_pages: u32,
    /// The WAL file was truncated to zero bytes.
    pub wal_truncated: bool,
}

/// Pages the free list may keep: min(5% of the file, 64 MiB) in pages.
pub fn budget_pages(space: &FreeSpace) -> u64 {
    if space.page_size == 0 {
        return 0;
    }
    let db_bytes = space.page_count.saturating_mul(space.page_size);
    let uncapped = db_bytes.saturating_mul(FREE_BUDGET_PERCENT) / 100;
    let budget_bytes = uncapped.min(FREE_BUDGET_CAP_BYTES);
    budget_bytes / space.page_size
}

/// Freelist pages above budget_pages. Zero when auto-vacuum is not incremental.
pub fn excess_pages(space: &FreeSpace) -> u64 {
    if !space.incremental {
        return 0;
    }
    space.freelist_pages.saturating_sub(budget_pages(space))
}

pub fn commit_pages(space: &FreeSpace) -> u32 {
    excess_pages(space).min(u64::from(COMMIT_RECLAIM_MAX_PAGES)) as u32
}

pub fn idle_pages(space: &FreeSpace) -> u32 {
    excess_pages(space).min(u64::from(RECLAIM_BATCH_SIZE)) as u32
}

/// What `PRAGMA quick_check` finds wrong with the database at `path`, None when nothing. For a database at rest: no
/// process has it open and it has no write-ahead log left. It is opened as a file that cannot change, so SQLite
/// takes no lock and leaves no `-shm` or `-wal` behind.
pub fn quick_check_at_rest(path: &std::path::Path) -> rusqlite::Result<Option<String>> {
    use rusqlite::OpenFlags;
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from(if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b':' => {
                uri.push(char::from(byte));
            }
            other => uri.push_str(&format!("%{other:02X}")),
        }
    }
    uri.push_str("?immutable=1");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(uri, flags)?;
    let said: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    Ok((said != "ok").then_some(said))
}

pub fn read_free_space(conn: &Connection) -> rusqlite::Result<FreeSpace> {
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |row| row.get(0))?;
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
    let freelist_pages: i64 = conn.pragma_query_value(None, "freelist_count", |row| row.get(0))?;
    let auto_vacuum: i64 = conn.pragma_query_value(None, "auto_vacuum", |row| row.get(0))?;
    Ok(FreeSpace {
        page_size: u64::try_from(page_size).unwrap_or(0),
        page_count: u64::try_from(page_count).unwrap_or(0),
        freelist_pages: u64::try_from(freelist_pages).unwrap_or(0),
        incremental: auto_vacuum == 2,
    })
}

/// Frees up to max_pages freelist pages, stepping every result row. Zero does not run the pragma.
pub fn incremental_vacuum(conn: &Connection, max_pages: u32) -> rusqlite::Result<u32> {
    if max_pages == 0 {
        return Ok(0);
    }
    let sql = format!("PRAGMA incremental_vacuum({max_pages})");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut freed = 0u32;
    while rows.next()?.is_some() {
        freed = freed.saturating_add(1);
    }
    Ok(freed)
}

/// One commit-path reclaim: at most COMMIT_RECLAIM_MAX_PAGES pages above the budget.
pub fn reclaim_after_commit(conn: &Connection) -> rusqlite::Result<u32> {
    let space = read_free_space(conn)?;
    incremental_vacuum(conn, commit_pages(&space))
}

/// One idle micro-batch of at most RECLAIM_BATCH_SIZE pages.
pub fn reclaim_idle_batch(conn: &Connection) -> rusqlite::Result<IdleStep> {
    let space = read_free_space(conn)?;
    let pages = idle_pages(&space);
    if pages == 0 {
        return Ok(IdleStep::Done);
    }
    let freed = incremental_vacuum(conn, pages)?;
    let after = read_free_space(conn)?;
    if freed == 0 || excess_pages(&after) == 0 {
        Ok(IdleStep::Done)
    } else {
        Ok(IdleStep::More)
    }
}

/// Asks for `auto_vacuum = INCREMENTAL` when the file has no pages yet. SQLite takes the mode only
/// before the first page is written, and `PRAGMA journal_mode = WAL` already writes the header,
/// so call this before switching the journal mode or creating tables.
pub fn prefer_incremental(conn: &Connection) -> rusqlite::Result<AutoVacuum> {
    if auto_vacuum_mode(conn)? == 2 {
        return Ok(AutoVacuum::Incremental);
    }
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    Ok(if auto_vacuum_mode(conn)? == 2 {
        AutoVacuum::Incremental
    } else {
        AutoVacuum::Legacy
    })
}

/// Switches an existing file to `auto_vacuum = INCREMENTAL` with one full VACUUM, which also
/// drops every freelist page. Files above `max_bytes` are left alone: the VACUUM rewrites the whole
/// file (through the WAL in WAL mode) and holds the write lock while it runs. Must run outside a
/// transaction. Returns whether the file is incremental afterwards because of this call.
pub fn convert_to_incremental(conn: &Connection, max_bytes: u64) -> rusqlite::Result<bool> {
    let space = read_free_space(conn)?;
    if space.incremental {
        return Ok(false);
    }
    if space.page_count.saturating_mul(space.page_size) > max_bytes {
        return Ok(false);
    }
    conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    conn.execute_batch("VACUUM")?;
    Ok(auto_vacuum_mode(conn)? == 2)
}

/// Copies the WAL into the database without waiting (busy timeout 0, restored afterwards) and,
/// when every frame was copied, truncates the WAL file to zero bytes. A reader or writer that holds
/// the WAL makes this a no-op that returns false. Outside WAL mode it does nothing.
pub fn truncate_wal_if_idle(conn: &Connection) -> rusqlite::Result<bool> {
    let timeout_ms: i64 = conn.pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
    conn.busy_timeout(Duration::ZERO)?;
    let result = (|| {
        let (busy, log, copied): (i64, i64, i64) =
            conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        if busy != 0 || log < 0 || copied != log {
            return Ok(false);
        }
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok(row.get::<_, i64>(0)? == 0)
        })
    })();
    conn.busy_timeout(Duration::from_millis(
        u64::try_from(timeout_ms).unwrap_or(0),
    ))?;
    match result {
        Err(err)
            if matches!(
                err.sqlite_error_code(),
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
            ) =>
        {
            Ok(false)
        }
        other => other,
    }
}

/// Bounded hygiene after a commit: [reclaim_after_commit], then [truncate_wal_if_idle]. Must run
/// outside a transaction.
pub fn maintain(conn: &Connection) -> rusqlite::Result<Maintenance> {
    let freed_pages = reclaim_after_commit(conn)?;
    let wal_truncated = truncate_wal_if_idle(conn)?;
    Ok(Maintenance {
        freed_pages,
        wal_truncated,
    })
}

fn auto_vacuum_mode(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, "auto_vacuum", |row| row.get(0))
}

/// What [compact_deleted] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compacted {
    Done,
    /// Another connection was using the database. Old pages can remain: try again later.
    Busy,
    /// Less than twice the database's size is free. Nothing was changed.
    NoSpace,
}

/// Rewrite the database at `path` without the pages its deleted rows left, and empty its WAL. For a
/// file another program owns: SQLite's locks alone decide whether it is free, and this never waits
/// long. `free` is the space left on its volume. A file that is gone from a folder that is there is
/// done. One that cannot be reached (an unmounted volume, no permission) is an error.
pub fn compact_deleted(path: &Path, free: u64) -> rusqlite::Result<Compacted> {
    let size = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound && path.parent().is_some_and(Path::is_dir) =>
        {
            return Ok(Compacted::Done);
        }
        Err(_) => return Err(rusqlite::Error::InvalidPath(path.to_path_buf())),
    };
    let wal = std::fs::metadata(resolve_sqlite_wal_path(path)).map_or(0, |meta| meta.len());
    if free < size.saturating_add(wal).saturating_mul(2) {
        return Ok(Compacted::NoSpace);
    }
    let compact = || {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(2))?;
        // First, so that VACUUM rewrites the newest pages.
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        conn.execute_batch("VACUUM")?;
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            row.get::<_, i64>(0)
        })
    };
    match compact() {
        Ok(0) => Ok(Compacted::Done),
        Ok(_) => Ok(Compacted::Busy),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
            ) =>
        {
            Ok(Compacted::Busy)
        }
        Err(error) => Err(error),
    }
}

/// Copies src to dst, which must not exist, readable by this user alone. On macOS this tries an APFS clone first. A byte
/// copy goes in pieces of [crate::fsutil::COPY_PIECE_BYTES] and asks `keep_going` before each one. When it says no, the
/// error is [io::ErrorKind::Interrupted]. A failed or stopped copy leaves no dst behind.
pub fn clone_or_copy(
    src: &Path,
    dst: &Path,
    keep_going: impl FnMut() -> bool,
) -> io::Result<BackupMethod> {
    #[cfg(target_os = "macos")]
    {
        if clone_file(src, dst).is_ok() {
            return Ok(BackupMethod::Clone);
        }
    }
    let mut from = std::fs::File::open(src)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut to = options.open(dst)?;
    let copied = crate::fsutil::copy_in_pieces(&mut from, &mut to, keep_going);
    drop(to);
    if let Err(why) = copied {
        let _ = std::fs::remove_file(dst);
        return Err(why);
    }
    Ok(BackupMethod::Copy)
}

#[cfg(target_os = "macos")]
fn clone_file(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(src.as_os_str().as_bytes())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let to = std::ffi::CString::new(dst.as_os_str().as_bytes())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    // CLONE_NOFOLLOW: do not follow a symlink at the destination.
    let rc = unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0x0001) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
#[path = "sqlite_space_tests.rs"]
mod preflight_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const CANARY: &str = "SYNTHETIC-CANARY-deleted-row";

    fn on_disk(path: &Path) -> bool {
        ["sqlite", "sqlite-wal"].iter().any(|ext| {
            std::fs::read(path.with_extension(ext))
                .is_ok_and(|raw| raw.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()))
        })
    }

    #[test]
    fn a_database_at_rest_is_checked_without_leaving_a_file_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("100% [mine] #1");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("a b.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL; CREATE TABLE t (v TEXT); CREATE INDEX i ON t (v);",
            )
            .unwrap();
            for n in 0..2_000 {
                conn.execute("INSERT INTO t VALUES (?1)", [format!("value {n}")])
                    .unwrap();
            }
        }
        let files = || std::fs::read_dir(&folder).unwrap().count();
        assert_eq!(files(), 1);
        assert_eq!(quick_check_at_rest(&path).unwrap(), None);
        assert_eq!(files(), 1, "no -shm or -wal");

        let mut bytes = std::fs::read(&path).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle..middle + 4096].fill(0xff);
        std::fs::write(&path, bytes).unwrap();
        let said = quick_check_at_rest(&path);
        assert!(!matches!(said, Ok(None)), "{said:?}");
        assert!(quick_check_at_rest(&folder.join("none.sqlite")).is_err());
        assert_eq!(files(), 1);
    }

    /// A WAL database whose deleted row is still in its pages.
    fn deleted_row(dir: &Path) -> (PathBuf, Connection) {
        let path = dir.join("thread_history_1.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; CREATE TABLE t (id INTEGER PRIMARY KEY, x TEXT);",
        )
        .unwrap();
        conn.execute("INSERT INTO t (x) VALUES (?1)", [CANARY])
            .unwrap();
        conn.execute_batch("INSERT INTO t (x) VALUES ('kept'); DELETE FROM t WHERE id = 1;")
            .unwrap();
        assert!(on_disk(&path));
        (path, conn)
    }

    #[test]
    fn compacting_clears_deleted_rows_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = deleted_row(dir.path());
        drop(conn);
        assert_eq!(compact_deleted(&path, 1 << 30).unwrap(), Compacted::Done);
        assert!(!on_disk(&path));
        let kept: String = Connection::open(&path)
            .unwrap()
            .query_row("SELECT x FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "kept");
        let missing = dir.path().join("none.sqlite");
        assert_eq!(compact_deleted(&missing, 0).unwrap(), Compacted::Done);
        assert!(!missing.exists());
    }

    #[test]
    fn a_database_in_use_or_a_full_disk_leaves_the_work_for_later() {
        let dir = tempfile::tempdir().unwrap();
        let (path, reader) = deleted_row(dir.path());
        assert_eq!(compact_deleted(&path, 4096).unwrap(), Compacted::NoSpace);
        assert!(on_disk(&path));
        reader.execute_batch("BEGIN; SELECT * FROM t;").unwrap();
        assert_eq!(compact_deleted(&path, 1 << 30).unwrap(), Compacted::Busy);
        reader.execute_batch("COMMIT").unwrap();
        drop(reader);
        assert_eq!(compact_deleted(&path, 1 << 30).unwrap(), Compacted::Done);
        assert!(!on_disk(&path));
    }

    fn space(page_count: u64, freelist: u64) -> FreeSpace {
        FreeSpace {
            page_size: 4096,
            page_count,
            freelist_pages: freelist,
            incremental: true,
        }
    }

    #[test]
    fn budget_is_five_percent_and_caps_at_64_mib() {
        assert_eq!(budget_pages(&space(1000, 0)), 50);
        let huge = space(10_000_000, 0);
        assert_eq!(budget_pages(&huge), FREE_BUDGET_CAP_BYTES / 4096);
    }

    #[test]
    fn non_incremental_databases_have_no_excess() {
        let mut row = space(1000, 900);
        row.incremental = false;
        assert_eq!(excess_pages(&row), 0);
        assert_eq!(commit_pages(&row), 0);
    }

    fn freelist_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("t.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             CREATE TABLE t (b BLOB);",
        )
        .unwrap();
        let blob = vec![7u8; 3500];
        let tx = conn.transaction().unwrap();
        for _ in 0..2500 {
            tx.execute("INSERT INTO t (b) VALUES (?1)", [&blob])
                .unwrap();
        }
        tx.commit().unwrap();
        conn.execute("DELETE FROM t", []).unwrap();
        (dir, conn)
    }

    #[test]
    fn commit_reclaim_frees_at_most_256_pages_and_idle_frees_4() {
        let (_dir, conn) = freelist_db();
        let before = read_free_space(&conn).unwrap();
        assert!(
            excess_pages(&before) > u64::from(COMMIT_RECLAIM_MAX_PAGES),
            "fixture freelist excess {}, want more than 256",
            excess_pages(&before)
        );
        let freed = reclaim_after_commit(&conn).unwrap();
        assert_eq!(freed, COMMIT_RECLAIM_MAX_PAGES);
        let mid = read_free_space(&conn).unwrap();
        assert_eq!(
            before.freelist_pages - mid.freelist_pages,
            u64::from(COMMIT_RECLAIM_MAX_PAGES)
        );
        let idle = reclaim_idle_batch(&conn).unwrap();
        assert_eq!(idle, IdleStep::More);
        let after = read_free_space(&conn).unwrap();
        assert_eq!(
            mid.freelist_pages - after.freelist_pages,
            u64::from(RECLAIM_BATCH_SIZE)
        );
    }

    #[test]
    fn zero_page_request_does_not_clear_the_freelist() {
        let (_dir, conn) = freelist_db();
        let before = read_free_space(&conn).unwrap().freelist_pages;
        assert_eq!(incremental_vacuum(&conn, 0).unwrap(), 0);
        assert_eq!(read_free_space(&conn).unwrap().freelist_pages, before);
    }

    #[test]
    fn within_budget_reclaims_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("small.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             CREATE TABLE t (n INTEGER);
             INSERT INTO t VALUES (1);",
        )
        .unwrap();
        assert_eq!(reclaim_after_commit(&conn).unwrap(), 0);
        assert_eq!(reclaim_idle_batch(&conn).unwrap(), IdleStep::Done);
    }

    #[test]
    fn none_auto_vacuum_does_not_reclaim_or_report_more_work() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("none.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = NONE;
             CREATE TABLE t (b BLOB);",
        )
        .unwrap();
        let blob = vec![9u8; 3500];
        for _ in 0..400 {
            conn.execute("INSERT INTO t (b) VALUES (?1)", [&blob])
                .unwrap();
        }
        conn.execute("DELETE FROM t", []).unwrap();
        let before = read_free_space(&conn).unwrap();
        assert!(!before.incremental);
        assert!(
            before.freelist_pages > 10,
            "freelist {}",
            before.freelist_pages
        );
        assert_eq!(excess_pages(&before), 0);
        assert_eq!(reclaim_idle_batch(&conn).unwrap(), IdleStep::Done);
        assert_eq!(
            read_free_space(&conn).unwrap().freelist_pages,
            before.freelist_pages
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_stopped_database_copy_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a.sqlite"), dir.path().join("a.bak"));
        std::fs::write(&src, vec![7u8; 9 * 1024 * 1024]).unwrap();
        let mut pieces = 0;
        let stopped = clone_or_copy(&src, &dst, || {
            pieces += 1;
            pieces < 3
        });
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(pieces, 3, "asked before each 4 MiB piece");
        assert!(!dst.exists());
        clone_or_copy(&src, &dst, || true).unwrap();
        assert!(std::fs::read(&src).unwrap() == std::fs::read(&dst).unwrap());
    }

    #[test]
    fn clone_or_copy_on_this_host_matches_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        let dst = dir.path().join("dst.bin");
        std::fs::write(&src, b"sqlite-bytes").unwrap();
        let method = clone_or_copy(&src, &dst, || true).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"sqlite-bytes");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(method, BackupMethod::Copy);
        #[cfg(target_os = "macos")]
        {
            let _ = method;
        }
    }

    fn wal_len(db: &Path) -> u64 {
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        std::fs::metadata(wal).map_or(0, |meta| meta.len())
    }

    /// A WAL file with a big freelist, as a store would leave it after deleting most rows.
    fn legacy_wal_db(dir: &Path, auto_vacuum: &str) -> (std::path::PathBuf, Connection) {
        let path = dir.join("legacy.sqlite");
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "auto_vacuum", auto_vacuum)
            .unwrap();
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
            .unwrap();
        conn.execute_batch("CREATE TABLE t (b BLOB);").unwrap();
        let blob = vec![5u8; 3500];
        let tx = conn.transaction().unwrap();
        for _ in 0..600 {
            tx.execute("INSERT INTO t (b) VALUES (?1)", [&blob])
                .unwrap();
        }
        tx.commit().unwrap();
        conn.execute("DELETE FROM t WHERE rowid > 10", []).unwrap();
        (path, conn)
    }

    #[test]
    fn prefer_incremental_only_takes_effect_before_wal() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = Connection::open(dir.path().join("fresh.sqlite")).unwrap();
        assert_eq!(prefer_incremental(&fresh).unwrap(), AutoVacuum::Incremental);
        fresh
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
            .unwrap();
        fresh.execute_batch("CREATE TABLE t (n INTEGER);").unwrap();
        assert!(read_free_space(&fresh).unwrap().incremental);

        // The order the proactive store used: WAL first, then the pragma, which SQLite ignores.
        let late = Connection::open(dir.path().join("late.sqlite")).unwrap();
        late.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
            .unwrap();
        late.pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .unwrap();
        late.execute_batch("CREATE TABLE t (n INTEGER);").unwrap();
        assert!(!read_free_space(&late).unwrap().incremental);
        assert_eq!(prefer_incremental(&late).unwrap(), AutoVacuum::Legacy);
    }

    #[test]
    fn convert_to_incremental_vacuums_once_and_respects_the_size_cap() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = legacy_wal_db(dir.path(), "NONE");
        let before = read_free_space(&conn).unwrap();
        assert!(!before.incremental);
        assert!(
            before.freelist_pages > 400,
            "freelist {}",
            before.freelist_pages
        );

        let too_small_cap = before.page_count * before.page_size - 1;
        assert!(!convert_to_incremental(&conn, too_small_cap).unwrap());
        assert!(!read_free_space(&conn).unwrap().incremental);

        assert!(convert_to_incremental(&conn, u64::MAX).unwrap());
        let after = read_free_space(&conn).unwrap();
        assert!(after.incremental);
        assert_eq!(after.freelist_pages, 0);
        assert!(after.page_count < before.page_count / 10);
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 10, "VACUUM keeps every live row");
        // Already incremental: nothing to do, and no second VACUUM.
        assert!(!convert_to_incremental(&conn, u64::MAX).unwrap());
        assert!(truncate_wal_if_idle(&conn).unwrap());
        assert_eq!(wal_len(&path), 0);
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            after.page_count * after.page_size
        );
    }

    #[test]
    fn truncate_wal_waits_for_no_one_and_restores_the_busy_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = legacy_wal_db(dir.path(), "INCREMENTAL");
        conn.busy_timeout(Duration::from_millis(4321)).unwrap();
        assert!(wal_len(&path) > 0);

        // A reader whose snapshot predates the last write pins the WAL frames after it.
        let reader = Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM t;")
            .unwrap();
        conn.execute("DELETE FROM t WHERE rowid > 5", []).unwrap();
        let pinned = wal_len(&path);
        assert!(!truncate_wal_if_idle(&conn).unwrap());
        assert_eq!(wal_len(&path), pinned);
        let timeout: i64 = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .unwrap();
        assert_eq!(timeout, 4321);

        reader.execute_batch("COMMIT").unwrap();
        assert!(truncate_wal_if_idle(&conn).unwrap());
        assert_eq!(wal_len(&path), 0);
    }

    #[test]
    fn maintain_reclaims_a_bounded_batch_and_truncates_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = legacy_wal_db(dir.path(), "INCREMENTAL");
        let before = read_free_space(&conn).unwrap();
        assert!(excess_pages(&before) > u64::from(COMMIT_RECLAIM_MAX_PAGES));
        let done = maintain(&conn).unwrap();
        assert_eq!(done.freed_pages, COMMIT_RECLAIM_MAX_PAGES);
        assert!(done.wal_truncated);
        assert_eq!(wal_len(&path), 0);
        // Outside WAL mode the checkpoint half is a no-op.
        let plain = Connection::open(dir.path().join("plain.sqlite")).unwrap();
        plain.execute_batch("CREATE TABLE t (n INTEGER);").unwrap();
        assert!(!truncate_wal_if_idle(&plain).unwrap());
    }
}
