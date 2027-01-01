//! SQLite persistence for scheduled tasks and webhook deliveries.
//!
//! Uses `<dataDir>/scheduled-tasks.sqlite` with `WAL` journal mode, `synchronous = FULL`,
//! `busy_timeout = 5000`, and `foreign_keys = ON`. Also supports an in-memory SQLite database
//! for unit tests.

use std::path::Path;
use std::time::Duration;

use goat2_host_kit::sqlite_journal::{Journal, maintain_sqlite};
use rusqlite::{Connection, params};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;

mod app_event_store;
#[path = "store_rotations.rs"]
mod rotations;
mod runs;
mod schema;
mod tasks;
#[cfg(test)]
mod tests;
mod webhooks;

pub use app_event_store::{AppEventBatch, AttemptRecord, QueuedAppEvent};

const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const SCHEDULE_MAINTENANCE_WRITE_INTERVAL: u64 = 64;

use super::time::compute_next_run_ms;
use super::{MIN_INTERVAL_MS, SCHEDULED_TASKS_DB_FILE, ScheduleError, StoredSchedule, TaskRecord};
use schema::{SCHEMA_SQL, migrate_columns};

/// Maximum catch-up grace window for fixed-time schedules (12 hours).
const MAX_FIXED_TIME_GRACE_MS: i64 = 12 * 60 * 60 * 1000;

/// Clamp legacy pre-existing interval schedules below `MIN_INTERVAL_MS` up to the minimum cadence
/// so tasks saved before the 1-minute floor cannot spin on claim or tick.
fn effective_schedule(schedule: &StoredSchedule) -> StoredSchedule {
    match schedule {
        StoredSchedule::Interval { every_ms } => StoredSchedule::Interval {
            every_ms: (*every_ms).max(MIN_INTERVAL_MS),
        },
        other => other.clone(),
    }
}

/// A timer occurrence as [ScheduleStore::claim_due_tasks] took it, for [ScheduleStore::release_claimed_tasks].
#[derive(Debug, Clone)]
pub struct TimerClaim {
    id: String,
    due_at_ms: i64,
    next_run_at_ms: Option<i64>,
    starts_at_ms: Option<i64>,
}

impl TimerClaim {
    /// `task`: the claimed record. `due_at_ms`: its next run before the claim.
    pub fn new(task: &TaskRecord, due_at_ms: i64) -> Self {
        Self {
            id: task.id.clone(),
            due_at_ms,
            next_run_at_ms: task.next_run_at_ms,
            starts_at_ms: task.starts_at_ms,
        }
    }
}

/// Compute the half-period catch-up grace window for a due scheduled task.
/// Overdue firings beyond this window have `next_run_at_ms` advanced forward silently without
/// dispatching so sleeping/restarted hosts never stampede stale scheduled runs.
pub fn catch_up_grace_ms(schedule: &StoredSchedule, due_at_ms: i64) -> Option<i64> {
    let schedule = effective_schedule(schedule);
    match &schedule {
        StoredSchedule::Interval { every_ms } => {
            let half = (every_ms / 2).max(1);
            Some(i64::try_from(half).unwrap_or(i64::MAX))
        }
        StoredSchedule::FixedTime { .. } => {
            let following_ms = compute_next_run_ms(&schedule, due_at_ms)?;
            let gap = following_ms.saturating_sub(due_at_ms);
            Some((gap / 2).clamp(MIN_INTERVAL_MS as i64, MAX_FIXED_TIME_GRACE_MS))
        }
        StoredSchedule::Webhook { .. } | StoredSchedule::AppEvent { .. } => None,
        // Only a manual run (`schedule_immediate_run`) makes an MCP or thread event routine due;
        // let the ticker still dispatch it after a restart within the fixed-time window.
        StoredSchedule::McpEvent { .. } | StoredSchedule::ThreadEvent { .. } => {
            Some(MAX_FIXED_TIME_GRACE_MS)
        }
    }
}

/// How a dispatched firing ended, for [ScheduleStore::record_run_settled].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSettlement {
    pub succeeded: bool,
    /// Succeeded with a silent marker: nothing to report.
    pub nothing_to_do: bool,
    pub finished_at_ms: i64,
    pub error: Option<String>,
    pub notification_suppressed: Option<bool>,
}

/// SQLite-backed store for scheduled tasks and webhook deliveries.
pub struct ScheduleStore {
    pub(super) conn: Connection,
    writes_since_maintenance: u64,
}

fn configure_auto_vacuum(conn: &Connection) -> Result<(), rusqlite::Error> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current != 2 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        if page_count > 0 {
            let _ = conn.execute_batch("VACUUM;");
        }
    }
    Ok(())
}

fn is_sqlite_corruption(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

fn schedule_sidecar(db_path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    std::path::PathBuf::from(os)
}

fn quarantine_corrupt_schedule_db(db_path: &Path) -> std::io::Result<std::path::PathBuf> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let dest = schedule_sidecar(
        db_path,
        &format!(".corrupt-{ts}-{}", uuid::Uuid::new_v4().simple()),
    );
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match std::fs::symlink_metadata(schedule_sidecar(&dest, suffix)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
            Ok(_) => return Err(std::io::ErrorKind::AlreadyExists.into()),
        }
        let from = schedule_sidecar(db_path, suffix);
        match std::fs::symlink_metadata(&from) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("refusing to quarantine non-regular file {}", from.display()),
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    std::fs::rename(db_path, &dest)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = schedule_sidecar(db_path, suffix);
        let to = schedule_sidecar(&dest, suffix);
        if let Err(err) = std::fs::rename(&from, &to)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err);
        }
    }
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = goat2_host_kit::durable_fs::sync_parent_dir(parent);
    }
    Ok(dest)
}

impl ScheduleStore {
    /// Open (or create) `<data_dir>/scheduled-tasks.sqlite`.
    pub fn open(data_dir: &Path) -> Result<Self, ScheduleError> {
        std::fs::create_dir_all(data_dir).map_err(|e| {
            ScheduleError::Internal(format!(
                "failed to create scheduled tasks data directory: {e}"
            ))
        })?;
        let path = data_dir.join(SCHEDULED_TASKS_DB_FILE);
        ensure_private_file(&path);
        let open_once = || -> Result<Connection, rusqlite::Error> {
            let conn = Connection::open(&path)?;
            conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
            let check: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            if check != "ok" {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                    Some(format!(
                        "scheduled-tasks.sqlite quick_check failed: {check}"
                    )),
                ));
            }
            // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
            let journal = Journal::prepare(&conn, "scheduled-tasks")?;
            configure_auto_vacuum(&conn)?;
            journal.apply(&conn, "FULL")?;
            conn.pragma_update(None, "journal_size_limit", 4 * 1024 * 1024)?;
            conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            conn.execute_batch(SCHEMA_SQL)?;
            migrate_columns(&conn)?;
            Ok(conn)
        };
        let conn = match open_once() {
            Ok(conn) => conn,
            Err(err) if is_sqlite_corruption(&err) => {
                let kept = quarantine_corrupt_schedule_db(&path).map_err(|e| {
                    ScheduleError::Internal(format!(
                        "failed to quarantine corrupt scheduled tasks database: {e}"
                    ))
                })?;
                tracing::warn!(
                    reason = %err,
                    kept = %kept.display(),
                    "corrupt scheduled-tasks.sqlite quarantined; recreating clean store"
                );
                ensure_private_file(&path);
                open_once().map_err(db_err)?
            }
            Err(err) => return Err(db_err(err)),
        };
        ensure_private_file(&path);
        for suffix in ["-wal", "-shm"] {
            let side_path = schedule_sidecar(&path, suffix);
            if side_path.exists() {
                ensure_private_file(&side_path);
            }
        }
        Ok(Self {
            conn,
            writes_since_maintenance: 0,
        })
    }

    /// Open an isolated in-memory SQLite store (for unit tests).
    pub fn open_in_memory() -> Result<Self, ScheduleError> {
        let conn = Connection::open_in_memory().map_err(db_err)?;
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(db_err)?;
        conn.execute_batch(SCHEMA_SQL).map_err(db_err)?;
        migrate_columns(&conn).map_err(db_err)?;
        Ok(Self {
            conn,
            writes_since_maintenance: 0,
        })
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls writers on `SQLITE_BUSY`.
    pub fn maintain(&mut self, truncate: bool) {
        maintain_sqlite(&self.conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance = 0;
    }

    fn record_write(&mut self) {
        self.writes_since_maintenance = self.writes_since_maintenance.saturating_add(1);
        if self.writes_since_maintenance >= SCHEDULE_MAINTENANCE_WRITE_INTERVAL {
            self.maintain(false);
        }
    }
}

fn bool_to_i64(v: bool) -> i64 {
    if v { 1 } else { 0 }
}

pub(super) fn db_err(err: rusqlite::Error) -> ScheduleError {
    ScheduleError::Internal(format!("scheduled tasks database error: {err}"))
}

/// The refusal while an Auto-Hub webhook transfer owns a routine (`webhook_transfer.rs`): retryable once it ends.
pub(super) fn transfer_conflict(task_id: &str) -> ScheduleError {
    ScheduleError::Conflict(format!(
        "webhook routine '{task_id}' is moving to another Hub; try again when the move finishes"
    ))
}

/// `Ok` when no webhook transfer owns `task_id`; [`transfer_conflict`] when one does. Owner writes check the lock
/// in the same statement or transaction that writes, so SQLite orders them against the transfer taking it.
pub(super) fn transfer_unlocked(conn: &Connection, task_id: &str) -> Result<(), ScheduleError> {
    let locked: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM webhook_transfer_locks WHERE task_id = ?1)",
            params![task_id],
            |row| row.get(0),
        )
        .map_err(db_err)?;
    if locked {
        return Err(transfer_conflict(task_id));
    }
    Ok(())
}

fn ser_err(err: serde_json::Error) -> ScheduleError {
    ScheduleError::Internal(format!("scheduled tasks serialization error: {err}"))
}

fn de_err(err: serde_json::Error) -> ScheduleError {
    ScheduleError::Internal(format!("scheduled tasks deserialization error: {err}"))
}

fn ensure_private_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if !path.exists() {
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path);
        }
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}
