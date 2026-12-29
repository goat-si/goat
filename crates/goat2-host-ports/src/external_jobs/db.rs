//! `external_jobs.sqlite`: opened as `external_mailboxes.sqlite` is (no symlinks, owner-only files, WAL).

use std::path::Path;
use std::time::Duration;

use goat2_host_kit::sqlite_journal::{
    PrivateSqliteError, harden_sqlite_sidecars, open_private_sqlite_nofollow,
};
use rusqlite::Connection;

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

fn map_sqlite_open_error(err: PrivateSqliteError) -> JobError {
    match err {
        PrivateSqliteError::Sqlite(e) => JobError::from(e),
        other => JobError::unavailable(format!(
            "the external jobs database is unavailable: {other}"
        )),
    }
}

pub(super) fn open(data_dir: &Path) -> Result<Connection, JobError> {
    let (conn, path) =
        open_private_sqlite_nofollow(&data_dir.join(DB_FILE)).map_err(map_sqlite_open_error)?;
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
    harden_sqlite_sidecars(&path).map_err(map_sqlite_open_error)?;
    Ok(conn)
}
