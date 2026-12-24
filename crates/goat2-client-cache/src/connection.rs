use std::ffi::{c_int, c_void};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, ffi};

use crate::CacheConfig;
use crate::error::CacheError;
use crate::shared_fs;

/// SQLite page cache per connection, in KiB (`PRAGMA cache_size` takes a negative KiB count). SQLite's default is
/// also 2 MiB, but the pragma pins it so no build option or later default can grow it on the phone.
pub(crate) const PAGE_CACHE_KIB: i64 = 2_000;

/// Live connection and transaction counts shared by every connection of one cache.
#[derive(Default)]
pub(crate) struct Counters {
    pub open: AtomicU32,
    pub transactions: AtomicU32,
    pub close_failures: AtomicU32,
    /// Checkpoints that left WAL frames behind (a reader, here or in another process, still used them).
    pub incomplete_checkpoints: AtomicU64,
    /// TRUNCATE checkpoints that reset the WAL and cut the `-wal` file to zero bytes.
    pub wal_truncations: AtomicU64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Writer,
    Reader,
}

/// A connection counted in `open_connection_count` from open until `sqlite3_close` succeeded.
pub(crate) struct CountedConnection {
    conn: Option<Connection>,
    counters: Arc<Counters>,
}

impl CountedConnection {
    pub(crate) fn open(
        path: &Path,
        role: Role,
        config: &CacheConfig,
        counters: &Arc<Counters>,
    ) -> Result<Self, CacheError> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if role == Role::Writer {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let conn = Connection::open_with_flags(path, flags)?;
        counters.open.fetch_add(1, Ordering::SeqCst);
        // From here a failure drops `me`, which closes the connection and uncounts it.
        let me = CountedConnection {
            conn: Some(conn),
            counters: Arc::clone(counters),
        };
        configure(me.conn(), role, config)?;
        Ok(me)
    }

    pub(crate) fn conn(&self) -> &Connection {
        match &self.conn {
            Some(conn) => conn,
            None => unreachable!("connection used after close"),
        }
    }
}

impl Drop for CountedConnection {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else { return };
        conn.flush_prepared_statement_cache();
        match conn.close() {
            Ok(()) => {
                self.counters.open.fetch_sub(1, Ordering::SeqCst);
            }
            Err((conn, _err)) => {
                // sqlite3_close refused (an unfinalized statement): the handle and its file locks stay. Keep it
                // counted so open_connection_count tells the truth, and never run rusqlite's drop, which panics on
                // a failed close.
                self.counters.close_failures.fetch_add(1, Ordering::SeqCst);
                std::mem::forget(conn);
            }
        }
    }
}

fn configure(conn: &Connection, role: Role, config: &CacheConfig) -> Result<(), CacheError> {
    conn.busy_timeout(config.busy_timeout)?;
    // Keep -wal and -shm on disk when the last connection closes: reopening in the background (device locked,
    // data protection on) never has to create them, and close never deletes files.
    let expected = expected_journal(conn);
    if expected == "wal" {
        // In a shared folder the log must go: one that is kept brings the file back into WAL.
        set_persist_wal(conn)?;
    }
    // Closing the last connection would otherwise take an EXCLUSIVE lock and run a checkpoint of unbounded length.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    if role == Role::Writer && expected == "delete" {
        // Before anything reads the file: the settings below would go through an old log first.
        conn.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
    }
    let locking: String = conn.query_row("PRAGMA locking_mode", [], |row| row.get(0))?;
    if !locking.eq_ignore_ascii_case("normal") {
        return Err(CacheError::NotNormalLocking(locking));
    }
    // No memory-mapped database pages: every file access goes through the handles that close() releases.
    conn.pragma_update(None, "mmap_size", 0)?;
    // Bounded page cache on every connection (writer and each reader), and the WAL size limit on every connection:
    // journal_size_limit is per connection, and a checkpoint run by any of them truncates to its own value.
    conn.pragma_update(None, "cache_size", -PAGE_CACHE_KIB)?;
    conn.pragma_update(None, "journal_size_limit", config.journal_size_limit_bytes)?;
    if role == Role::Writer {
        // Only on a brand-new, empty file (ensure_schema creates the tables after this). On an existing file the pragma
        // starts a write transaction, so a reopen would fail while another process holds the write lock; an older
        // file keeps its mode and `incremental_vacuum` is then a no-op (converting it needs a VACUUM of the whole file,
        // which no suspension deadline bounds).
        let pages: i64 = conn.query_row("PRAGMA page_count", [], |row| row.get(0))?;
        if pages == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
    }
    let mode: String = match role {
        Role::Writer if expected == "wal" => {
            conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?
        }
        Role::Writer => conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?,
        Role::Reader => conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?,
    };
    if !mode.eq_ignore_ascii_case(expected) {
        return Err(CacheError::NotWal(mode));
    }
    match role {
        Role::Writer => {
            let synchronous = if expected == "wal" { "NORMAL" } else { "FULL" };
            conn.pragma_update(None, "synchronous", synchronous)?;
            // No checkpoint inside COMMIT: COMMIT runs under the epoch gate, so an automatic checkpoint there would
            // stall resume_writes for its whole length. The writer checkpoints PASSIVE between writes instead
            // (writer.rs CHECKPOINT_EVERY) and TRUNCATE once the -wal passes journal_size_limit, where the drain can
            // cancel and interrupt it.
            conn.pragma_update(None, "wal_autocheckpoint", 0)?;
        }
        Role::Reader => conn.pragma_update(None, "query_only", true)?,
    }
    Ok(())
}

/// `delete` in a folder shared between a virtual machine or a container and its host: a write-ahead log can corrupt there.
fn expected_journal(conn: &Connection) -> &'static str {
    let Some(path) = conn.path().filter(|path| !path.is_empty()) else {
        return "wal";
    };
    let path = Path::new(path);
    #[cfg(test)]
    if path
        .components()
        .any(|part| part.as_os_str() == SHARED_IN_TESTS)
    {
        return "delete";
    }
    match shared_fs::shared_filesystem(path) {
        Some(_) => "delete",
        None => "wal",
    }
}

/// A folder of this name counts as shared in tests.
#[cfg(test)]
pub(crate) const SHARED_IN_TESTS: &str = "shared-with-a-virtual-machine";

pub(crate) fn set_persist_wal(conn: &Connection) -> Result<(), CacheError> {
    let mut on: c_int = 1;
    // SAFETY: the handle belongs to `conn`, which outlives this call and is used by this thread only;
    // SQLITE_FCNTL_PERSIST_WAL takes a pointer to one int that SQLite reads and overwrites during the call.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_PERSIST_WAL,
            (&raw mut on).cast::<c_void>(),
        )
    };
    if rc != ffi::SQLITE_OK {
        return Err(CacheError::Sqlite(rusqlite::Error::SqliteFailure(
            ffi::Error::new(rc),
            Some("SQLITE_FCNTL_PERSIST_WAL".into()),
        )));
    }
    Ok(())
}

#[cfg(test)]
/// Reads back SQLITE_FCNTL_PERSIST_WAL (-1 queries the current setting).
pub(crate) fn persist_wal_enabled(conn: &Connection) -> bool {
    let mut query: c_int = -1;
    // SAFETY: as in set_persist_wal; -1 asks SQLite to write the current setting into `query`.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_PERSIST_WAL,
            (&raw mut query).cast::<c_void>(),
        )
    };
    rc == ffi::SQLITE_OK && query == 1
}

/// Counts one open transaction in `active_transaction_count` for its lifetime.
pub(crate) struct TxCount {
    counters: Arc<Counters>,
}

impl TxCount {
    pub(crate) fn new(counters: &Arc<Counters>) -> Self {
        counters.transactions.fetch_add(1, Ordering::SeqCst);
        TxCount {
            counters: Arc::clone(counters),
        }
    }
}

impl Drop for TxCount {
    fn drop(&mut self) {
        self.counters.transactions.fetch_sub(1, Ordering::SeqCst);
    }
}
