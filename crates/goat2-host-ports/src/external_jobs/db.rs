//! `external_jobs.sqlite`: opened as `external_mailboxes.sqlite` is (no symlinks, owner-only files, WAL).

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use super::JobError;

pub(super) const DB_FILE: &str = "external_jobs.sqlite";
const SCHEMA_VERSION: i64 = 1;
/// The WAL file is cut back to this size after a checkpoint.
const JOURNAL_SIZE_LIMIT_BYTES: i64 = 4 * 1024 * 1024;
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS jobs (
    job_id TEXT PRIMARY KEY,
    origin_key TEXT NOT NULL,
    grouping TEXT NOT NULL,
    job_key TEXT NOT NULL,
    title TEXT NOT NULL,
    origin TEXT NOT NULL,
    project_id TEXT,
    repo TEXT,
    branch TEXT,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    launched_ms INTEGER NOT NULL,
    archived_ms INTEGER
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS jobs_by_key ON jobs(origin_key, grouping, job_key) WHERE grouping <> 'branch';
CREATE TABLE IF NOT EXISTS members (
    machine TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    job_id TEXT NOT NULL REFERENCES jobs(job_id) ON DELETE CASCADE,
    origin TEXT NOT NULL,
    PRIMARY KEY (machine, thread_id)
) STRICT;
CREATE INDEX IF NOT EXISTS members_by_job ON members(job_id);
";

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_owned();
    os.push(suffix);
    PathBuf::from(os)
}

fn plain_file_or_missing(path: &Path) -> Result<(), JobError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(JobError::unavailable(
            "the external jobs database is not a plain file",
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(JobError::unavailable(format!(
            "the external jobs database could not be inspected: {e}"
        ))),
    }
}

#[cfg(unix)]
fn owner_only(path: &Path) -> Result<(), JobError> {
    use std::os::unix::fs::PermissionsExt as _;
    for file in [
        path.to_owned(),
        sidecar(path, "-wal"),
        sidecar(path, "-shm"),
    ] {
        plain_file_or_missing(&file)?;
        match std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(JobError::unavailable(format!(
                    "the external jobs database could not be made private: {e}"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn open(data_dir: &Path) -> Result<Connection, JobError> {
    let io = |e: std::io::Error| {
        JobError::unavailable(format!("the external jobs folder is unavailable: {e}"))
    };
    std::fs::create_dir_all(data_dir).map_err(io)?;
    // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, and /var is one on macOS.
    let path = std::fs::canonicalize(data_dir).map_err(io)?.join(DB_FILE);
    for file in [path.clone(), sidecar(&path, "-wal"), sidecar(&path, "-shm")] {
        plain_file_or_missing(&file)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io(e)),
        }
        owner_only(&path)?;
    }
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(JobError::unavailable(
            "the external jobs database was written by a newer GOAT 2",
        ));
    }
    // Takes effect only in a file without tables, so before the first one is made.
    conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT_BYTES)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch(SCHEMA)?;
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    #[cfg(unix)]
    owner_only(&path)?;
    Ok(conn)
}
