//! Opening, locking, integrity checks, schema setup, legacy import, and corruption quarantine.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::Duration;

use goat2_host_kit::sqlite_journal::Journal;
use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::{
    BUSY_TIMEOUT, DB_SCHEMA_VERSION, FINGERPRINT_ABSENT, LOCK_WAIT, LedgerDb, META_CHECKPOINT,
    META_CLEAN_CLOSE, META_OPEN_HOLDERS, META_QUICK_CHECK_AT, OpenError, QUICK_CHECK_MAX_AGE_SECS,
    SCHEMA, clear_all, db_path_for, finish_txn, in_immediate, is_symlink,
    legacy_export_enabled_from_env, meta_get, meta_set, now_secs, sidecar,
};
use crate::providers::usage_ledger::cursor::CursorStore;
use crate::providers::usage_ledger::ledger_db_import::{
    ImportOutcome, import_legacy, legacy_fingerprint,
};
#[cfg(test)]
use crate::providers::usage_ledger::ledger_db_rollup::{PRUNE_BATCH_EVENTS, PRUNE_COOLDOWN_SECS};
use crate::providers::usage_ledger::ledger_db_rollup::{SCHEMA_V2, ensure_frozen_rollup_table};

const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;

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

pub(super) fn read_holders(conn: &Connection) -> rusqlite::Result<i64> {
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
    conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)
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
        let needs_legacy_auto_vacuum_check =
            !sqlite_space::read_free_space(&opened.conn).is_ok_and(|s| s.incremental);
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
            needs_legacy_auto_vacuum_check,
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

    /// Re-reads the committed metadata after a failed scan; reopens the connection if needed.
    /// Until it succeeds the ledger is poisoned: no scan runs on the possibly stale store.
    pub(super) fn recover(&mut self, store: &mut CursorStore) -> Result<(), String> {
        let _ = self.conn.execute_batch("ROLLBACK");
        self.poisoned = true;
        let fresh = match self.load_store() {
            Ok(fresh) => fresh,
            Err(_) => {
                let opened = open_checked(&self.db_path).map_err(|e| e.to_string())?;
                self.needs_legacy_auto_vacuum_check =
                    !sqlite_space::read_free_space(&opened.conn).is_ok_and(|s| s.incremental);
                self.conn = opened.conn;
                self.load_store().map_err(|e| e.to_string())?
            }
        };
        *store = fresh;
        self.store_needs_reload = false;
        self.poisoned = false;
        Ok(())
    }
}
