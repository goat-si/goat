//! SQLite store for the usage ledger's cursors and parsed events (PERF-P1-02).
//!
//! The parsed history used to live in one JSON cursor file that was loaded whole into host memory
//! and rewritten after every changed scan. Here it lives in `<cursor file stem>.sqlite3`: the host keeps
//! only per-file cursor metadata, a scan loads the events of the files it changes and writes them back
//! one file at a time inside a single transaction, and snapshots stream from SQL
//! ([`super::ledger_db_query`]). Any legacy JSON file is imported once and unlinked after verified
//! SQLite migration; legacy checkpoint re-export is disabled by default and gated behind
//! `GOAT2_USAGE_LEDGER_LEGACY_EXPORT=1` ([`super::ledger_db_import`]).

mod cursors;
mod lifecycle;
mod query;
mod scan;

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

use super::ledger_db_rollup::{clear_frozen_rollups, invalidate_rollups};

#[cfg(test)]
pub(super) use cursors::fill_id_table;
pub(super) use cursors::{Placement, load_events, write_cursor};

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
/// Opt-in environment flag for writing the legacy `usage-ledger-cursor.json` rollback checkpoint
/// on archive changes (disabled by default to avoid synchronously rewriting 100+ MB JSON inside
/// the SQLite write transaction).
const LEGACY_EXPORT_ENV: &str = "GOAT2_USAGE_LEDGER_LEGACY_EXPORT";

fn legacy_export_enabled_from_env() -> bool {
    std::env::var(LEGACY_EXPORT_ENV).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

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

/// Reads a single key from the SQLite `meta` table.
pub(super) fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached("SELECT value FROM meta WHERE key = ?1")?
        .query_row([key], |row| row.get(0))
        .optional()
}

/// Inserts or updates a single key in the SQLite `meta` table.
pub(super) fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )?
    .execute(params![key, value])?;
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
    /// True until a legacy `auto_vacuum = NONE` database has been converted to `INCREMENTAL`
    /// (or marked skipped in `meta`) so the first post-open scan still runs hygiene even when no
    /// log files changed.
    needs_legacy_auto_vacuum_check: bool,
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
                let holders = (lifecycle::read_holders(conn)? - 1).max(0);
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
                if lifecycle::read_holders(conn)? == 0 {
                    meta_set(conn, META_CLEAN_CLOSE, "1")
                } else {
                    meta_set(conn, META_OPEN_HOLDERS, "0")
                }
            });
            let _ = self.lock.unlock();
        }
    }
}
