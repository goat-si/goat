//! Which journal a store may use where its file lives.
//!
//! A write-ahead log needs shared memory between everyone who opens the database. A folder a virtual machine or a
//! container shares with its host does not give that, and a log there can corrupt the file. A store in such a folder
//! uses a rollback journal and full syncs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use goat2_thread_store::sqlite_space::exit_wal_for_rollback;
use rusqlite::Connection;

pub mod shared_fs;

/// Databases this process already took out of WAL. Held while one is converted, so another connection of the same file
/// waits for the result.
static CONVERTED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The journal of one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "Journal::apply sets it"]
pub enum Journal {
    Wal,
    Rollback,
}

impl Journal {
    /// Call after `busy_timeout` and before anything reads the file: the `auto_vacuum` setup may rewrite it, which must
    /// not go through an old write-ahead log on a shared folder. An error means the file could not leave WAL there.
    pub fn prepare(conn: &Connection, store: &'static str) -> rusqlite::Result<Self> {
        let Some(path) = conn.path().filter(|path| !path.is_empty()) else {
            return Ok(Self::Wal);
        };
        let path = Path::new(path);
        let Some(filesystem) = shared_filesystem(path) else {
            return Ok(Self::Wal);
        };
        let mut converted = CONVERTED.lock().unwrap_or_else(PoisonError::into_inner);
        if converted.contains(path) {
            rollback(conn)?;
        } else {
            leave_wal(conn)?;
            converted.insert(path.to_owned());
            tracing::warn!(
                store,
                filesystem,
                path = %path.display(),
                journal_mode = "delete",
                synchronous = "full",
                "this folder is shared with another machine: the store uses a rollback journal"
            );
        }
        Ok(Self::Rollback)
    }

    /// Call after the `auto_vacuum` setup, which must come before the first page. `wal_synchronous` is the store's own
    /// level with a write-ahead log. Answers the mode SQLite is in, for a store that insists on [Self::mode].
    pub fn apply(self, conn: &Connection, wal_synchronous: &str) -> rusqlite::Result<String> {
        let (mode, synchronous) = match self {
            Self::Wal => {
                let mode = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
                (mode, wal_synchronous)
            }
            Self::Rollback => (rollback(conn)?, "FULL"),
        };
        conn.pragma_update(None, "synchronous", synchronous)?;
        Ok(mode)
    }

    pub fn mode(self) -> &'static str {
        match self {
            Self::Wal => "wal",
            Self::Rollback => "delete",
        }
    }
}

/// Takes the file out of WAL if it is in it. Only then: the exit takes the whole file for itself, which writes the first
/// page of a new one (too early for `auto_vacuum`) and fails beside any other connection.
fn leave_wal(conn: &Connection) -> rusqlite::Result<()> {
    // The first read of a WAL file in this mode keeps the log's index in this process's own memory.
    conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    let left = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
        .and_then(|mode| match mode.eq_ignore_ascii_case("wal") {
            true => exit_wal_for_rollback(conn).map(|_| ()),
            false => Ok(()),
        });
    // SQLite gives the lock back at the next read after the change.
    let restored = conn.pragma_update(None, "locking_mode", "NORMAL");
    let _ = conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()));
    left.and(restored)
}

fn rollback(conn: &Connection) -> rusqlite::Result<String> {
    let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if mode.eq_ignore_ascii_case("delete") {
        return Ok(mode);
    }
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
        Some(format!("journal_mode is {mode}, not delete")),
    ))
}

fn shared_filesystem(path: &Path) -> Option<&'static str> {
    #[cfg(any(test, feature = "test-support"))]
    if testing::is_shared(path) {
        return Some("virtiofs");
    }
    shared_fs::shared_filesystem(path)
}

/// Lets a test treat a local folder as shared.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use super::{BTreeSet, Mutex, Path, PathBuf, PoisonError};

    static SHARED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    /// Databases below `dir` are on a shared folder from now on.
    pub fn share(dir: &Path) {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.insert(dir.to_owned());
        shared.extend(dir.canonicalize());
    }

    pub(super) fn is_shared(path: &Path) -> bool {
        let shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.iter().any(|dir| path.starts_with(dir))
    }

    /// Opens a store on a shared `dir` and checks that its `file` has a rollback journal and no log.
    pub fn opens_in_rollback(dir: &Path, file: &str, open: impl FnOnce(&Path)) {
        share(dir);
        open(dir);
        assert_eq!(on_disk(&dir.join(file)), ("delete".to_owned(), false));
    }

    /// The `journal_mode` a new connection finds in the file, and whether a log is beside it.
    pub fn on_disk(db: &Path) -> (String, bool) {
        let conn = rusqlite::Connection::open(db).expect("open");
        let mode = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal_mode");
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        (mode, Path::new(&wal).exists())
    }
}

#[cfg(test)]
#[path = "sqlite_journal_tests.rs"]
mod tests;
