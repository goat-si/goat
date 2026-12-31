//! `artifacts.sqlite`: hardened opener (the `goat2-host-gateway` `gateway/store.rs` pattern: symlink
//! refusal, `0o600` files, WAL, value-free errors), forward-only schema migration, WAL maintenance.

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::ARTIFACT_SCHEMA_VERSION;
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OpenFlags};

use super::{ArtifactStoreError, Code, FailPoint, schema_v5};

/// Post-checkpoint WAL truncation target (not a live-WAL cap; design section 6).
pub(super) const WAL_TARGET_BYTES: i64 = 64 * 1024 * 1024;
const BUSY_TIMEOUT_MS: u64 = 5_000;
pub(super) const DB_FILE: &str = "artifacts.sqlite";

pub(super) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_owned();
    os.push(suffix);
    PathBuf::from(os)
}

fn io(detail: &'static str) -> ArtifactStoreError {
    ArtifactStoreError::new(Code::IoError, detail)
}

pub(super) fn sql(_: rusqlite::Error) -> ArtifactStoreError {
    ArtifactStoreError::new(Code::SqliteError, "artifact database operation failed")
}

/// Refuses a symlink or a non-file at `path`; a missing path is fine.
fn ensure_plain_file_or_missing(path: &Path) -> Result<(), ArtifactStoreError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(ArtifactStoreError::new(
            Code::IoError,
            "artifact database path is a symlink or not a file",
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(io("could not inspect the artifact database path")),
    }
}

/// Restricts the database and its sidecars to the owner (Unix).
pub(crate) fn harden_files(path: &Path) -> Result<(), ArtifactStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for p in [
            path.to_path_buf(),
            sidecar(path, "-wal"),
            sidecar(path, "-shm"),
        ] {
            ensure_plain_file_or_missing(&p)?;
            if p.exists() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))
                    .map_err(|_| io("could not restrict the artifact database files"))?;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Opens (creating when `create`) the database without changing anything in it yet: the caller
/// reads `user_version` first so a database from a newer build is refused untouched.
pub(crate) fn open_raw(path: &Path, create: bool) -> Result<Connection, ArtifactStoreError> {
    ensure_plain_file_or_missing(path)?;
    for suffix in ["-wal", "-shm"] {
        ensure_plain_file_or_missing(&sidecar(path, suffix))?;
    }
    #[cfg(unix)]
    if create && !path.exists() {
        use std::os::unix::fs::OpenOptionsExt as _;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure_plain_file_or_missing(path)?;
            }
            Err(_) => return Err(io("could not create the artifact database")),
        }
    }
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(path, flags).map_err(sql)?;
    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))
        .map_err(sql)?;
    // Before the version check reads the file; [configure] applies it.
    let _journal = Journal::prepare(&conn, "artifacts").map_err(sql)?;
    Ok(conn)
}

pub(crate) fn user_version(conn: &Connection) -> Result<u32, ArtifactStoreError> {
    let v: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(sql)?;
    u32::try_from(v)
        .map_err(|_| ArtifactStoreError::new(Code::Corrupt, "bad artifact schema version"))
}

/// Connection settings for every connection (after the version check).
pub(crate) fn configure(conn: &Connection) -> Result<(), ArtifactStoreError> {
    let journal = Journal::prepare(conn, "artifacts").map_err(sql)?;
    configure_auto_vacuum(conn)?;
    journal.apply(conn, "FULL").map_err(sql)?;
    conn.pragma_update(None, "journal_size_limit", WAL_TARGET_BYTES)
        .map_err(sql)?;
    conn.pragma_update(None, "secure_delete", "ON")
        .map_err(sql)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(sql)?;
    // The list keeps one statement per filter combination (16) besides the reads' own.
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    Ok(())
}

/// Statements each connection keeps prepared ([Connection::prepare_cached]).
const STATEMENT_CACHE: usize = 64;

/// Indexes outside the versioned schema (Perf-R8): `list` reads one of them in its own order and
/// stops at the page end, where it used to scan and sort the whole table for every page. They are
/// created when missing, with no schema version step, so an older build still opens the database
/// (SQLite keeps every index current on its writes too).
const LIST_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS idx_artifacts_created ON artifacts(created_at_ms, artifact_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_thread_created ON artifacts(thread_id, created_at_ms, artifact_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_project_created ON artifacts(project_id, created_at_ms, artifact_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_kind_created ON artifacts(kind, created_at_ms, artifact_id);
";

/// Creates [LIST_INDEXES] when missing (after [migrate]).
pub(super) fn ensure_list_indexes(conn: &Connection) -> Result<(), ArtifactStoreError> {
    conn.execute_batch(LIST_INDEXES).map_err(sql)
}

const SCHEMA_V1: &str = "
CREATE TABLE artifacts (
    artifact_id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    project_id TEXT,
    thread_id TEXT,
    latest_version INTEGER NOT NULL,
    latest_version_id TEXT NOT NULL,
    capabilities_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_artifacts_thread ON artifacts(thread_id);
CREATE TABLE artifact_versions (
    artifact_id TEXT NOT NULL REFERENCES artifacts(artifact_id),
    version INTEGER NOT NULL,
    version_id TEXT NOT NULL UNIQUE,
    blob_sha256 TEXT NOT NULL,
    raw_bytes INTEGER NOT NULL,
    stored_bytes INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    hold_count INTEGER NOT NULL DEFAULT 0,
    change TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (artifact_id, version)
) STRICT;
CREATE INDEX idx_versions_blob ON artifact_versions(blob_sha256);
CREATE TABLE blobs (
    blob_sha256 TEXT PRIMARY KEY NOT NULL,
    stored_bytes INTEGER NOT NULL,
    raw_bytes INTEGER NOT NULL,
    ref_count INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'live',
    created_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_blobs_ref_count ON blobs(ref_count);
CREATE TABLE pending_blob_writes (
    intent_id TEXT PRIMARY KEY NOT NULL,
    blob_sha256 TEXT NOT NULL,
    stored_bytes INTEGER NOT NULL,
    writes_file INTEGER NOT NULL,
    state TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_pending_blob ON pending_blob_writes(blob_sha256);
CREATE TABLE request_ledger (
    host_id TEXT NOT NULL,
    caller_scope TEXT NOT NULL,
    op_kind TEXT NOT NULL,
    client_request_id TEXT NOT NULL,
    payload_sha256 TEXT NOT NULL,
    result_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    last_used_at_ms INTEGER NOT NULL,
    PRIMARY KEY (host_id, caller_scope, op_kind, client_request_id)
) STRICT;
CREATE INDEX idx_ledger_created ON request_ledger(created_at_ms);
CREATE INDEX idx_ledger_used ON request_ledger(last_used_at_ms);
";

/// P1-B: where an artifact's text came from (`ArtifactOrigin`); every P1-A row is `local`.
const SCHEMA_V2: &str = "
ALTER TABLE artifacts ADD COLUMN origin TEXT NOT NULL DEFAULT 'local';
";

/// P1-C: when a blob lost its last version (NULL while some version names it). GC unlinks a blob
/// only a grace period after this; startup recovery stamps rows that are already unreferenced.
const SCHEMA_V3: &str = "
ALTER TABLE blobs ADD COLUMN unreferenced_at_ms INTEGER;
";

/// Forward-only migrations, each in one transaction. Index `i` moves `user_version` from `i` to
/// `i + 1`.
const SCHEMA_V4: &str = "ALTER TABLE artifacts ADD COLUMN starred INTEGER NOT NULL DEFAULT 0;";
const MIGRATIONS: [Step; 5] = [
    Step::Sql(SCHEMA_V1),
    Step::Sql(SCHEMA_V2),
    Step::Sql(SCHEMA_V3),
    Step::Sql(SCHEMA_V4),
    Step::V5,
];

#[derive(Clone, Copy)]
enum Step {
    Sql(&'static str),
    /// [schema_v5::apply], which fills a column SQL cannot compute.
    V5,
}

#[cfg(test)]
mod migration_v4_tests {
    use super::*;

    #[test]
    fn schema_three_rows_gain_an_unstarred_default() {
        let mut conn = Connection::open_in_memory().unwrap();
        for step in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3] {
            conn.execute_batch(step).unwrap();
        }
        conn.execute_batch("INSERT INTO artifacts (artifact_id, title, kind, status, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms) VALUES ('a', 'kept', 'html', 'active', 1, 'v1', '{}', 1, 1); PRAGMA user_version = 3;").unwrap();
        migrate(&mut conn, &|_| Ok(())).unwrap();
        let row: (String, bool) = conn
            .query_row(
                "SELECT title, starred FROM artifacts WHERE artifact_id = 'a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, ("kept".to_owned(), false));
    }
}

/// Brings the schema to [ARTIFACT_SCHEMA_VERSION]. A newer database was already refused.
pub(super) fn migrate(
    conn: &mut Connection,
    fail: &dyn Fn(FailPoint) -> Result<(), ArtifactStoreError>,
) -> Result<(), ArtifactStoreError> {
    let _: [(); MIGRATIONS.len()] = [(); ARTIFACT_SCHEMA_VERSION as usize];
    let current = user_version(conn)?;
    for (from, step) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction().map_err(sql)?;
        match step {
            Step::Sql(text) => tx.execute_batch(text).map_err(sql)?,
            Step::V5 => schema_v5::apply(&tx, fail)?,
        }
        tx.pragma_update(None, "user_version", from as i64 + 1)
            .map_err(sql)?;
        fail(FailPoint::BeforeMigrationCommit)?;
        tx.commit().map_err(sql)?;
    }
    Ok(())
}

/// New databases use incremental auto-vacuum (must be set before the first table).
fn configure_auto_vacuum(conn: &Connection) -> Result<(), ArtifactStoreError> {
    let pages: i64 = conn
        .pragma_query_value(None, "page_count", |r| r.get(0))
        .map_err(sql)?;
    if pages == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .map_err(sql)?;
    }
    Ok(())
}

/// What one maintenance pass did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceReport {
    /// A reader kept the checkpoint from finishing; the WAL may stay above its target until the
    /// reader ends and the next pass runs.
    pub checkpoint_blocked: bool,
    /// Size of the WAL file after the pass.
    pub wal_bytes: u64,
}

/// `incremental_vacuum`, then `wal_checkpoint(PASSIVE)` and, when nothing blocks it, a non-blocking
/// `wal_checkpoint(TRUNCATE)`.
pub(super) fn maintain(conn: &Connection, db_path: &Path) -> MaintenanceReport {
    reclaim(conn, false);
    finish_checkpoint(conn, db_path)
}

/// Commit-path reclaim: at most 256 pages above the free-page budget, then the same checkpoint.
pub(super) fn maintain_commit(conn: &Connection, db_path: &Path) -> MaintenanceReport {
    reclaim(conn, true);
    finish_checkpoint(conn, db_path)
}

/// Copies the database before a real migration, over the copy of the migration before it. Failure is logged and the
/// migration still runs. A brand-new database (version 0) and an up-to-date one are not copied. The copy takes its name
/// only once it is whole and has mode 0600, and a link or folder in its place is left alone.
pub(super) fn backup_if_migrating(conn: &Connection, db_path: &Path) {
    let Ok(version) = user_version(conn) else {
        return;
    };
    if version == 0 || version >= goat2_contracts::ARTIFACT_SCHEMA_VERSION {
        return;
    }
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |_| Ok(()));
    let Some(parent) = db_path.parent() else {
        return;
    };
    let dest = parent.join("artifacts.sqlite.pre-migration.bak");
    if let Err(error) = goat2_host_kit::durable_fs::clone_file_backup(db_path, &dest) {
        tracing::warn!(%error, "artifact migration backup failed; migration continues");
    }
}

fn reclaim(conn: &Connection, commit: bool) {
    if commit {
        let _ = goat2_thread_store::sqlite_space::reclaim_after_commit(conn);
        return;
    }
    let started = std::time::Instant::now();
    for _ in 0..64 {
        match goat2_thread_store::sqlite_space::reclaim_idle_batch(conn) {
            Ok(goat2_thread_store::sqlite_space::IdleStep::Done) | Err(_) => return,
            Ok(goat2_thread_store::sqlite_space::IdleStep::More)
                if started.elapsed() >= std::time::Duration::from_millis(20) =>
            {
                return;
            }
            Ok(goat2_thread_store::sqlite_space::IdleStep::More) => {}
        }
    }
}

fn finish_checkpoint(conn: &Connection, db_path: &Path) -> MaintenanceReport {
    let checkpoint = |mode: &str| -> Option<(i64, i64, i64)> {
        conn.query_row(&format!("PRAGMA wal_checkpoint({mode});"), [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .ok()
    };
    let passive = checkpoint("PASSIVE");
    let mut blocked = match passive {
        Some((busy, log, done)) => busy != 0 || done < log,
        None => true,
    };
    if !blocked {
        let _ = conn.busy_timeout(Duration::ZERO);
        blocked = !matches!(checkpoint("TRUNCATE"), Some((0, _, _)));
        let _ = conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS));
    }
    let wal_bytes = std::fs::metadata(sidecar(db_path, "-wal")).map_or(0, |m| m.len());
    MaintenanceReport {
        checkpoint_blocked: blocked,
        wal_bytes,
    }
}

#[cfg(test)]
mod backup_tests {
    use super::*;

    #[test]
    fn an_older_database_is_copied_before_migration() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("artifacts");
        std::fs::create_dir_all(&root).unwrap();
        let db = root.join(DB_FILE);
        let conn = Connection::open(&db).unwrap();
        for step in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3] {
            conn.execute_batch(step).unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        drop(conn);
        let _store = crate::artifacts::tests::open(dir.path());
        let bak = root.join("artifacts.sqlite.pre-migration.bak");
        assert!(bak.is_file(), "missing migration backup");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&bak).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_new_database_is_not_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let _store = crate::artifacts::tests::open(dir.path());
        let bak = dir
            .path()
            .join("artifacts")
            .join("artifacts.sqlite.pre-migration.bak");
        assert!(!bak.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_backup_path_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        let mine = dir.path().join("mine");
        std::fs::write(&mine, b"mine").unwrap();
        let bak = dir.path().join("artifacts.sqlite.pre-migration.bak");
        std::os::unix::fs::symlink(&mine, &bak).unwrap();

        backup_if_migrating(&conn, &db);

        assert_eq!(std::fs::read_link(&bak).unwrap(), mine);
        assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
    }
}
