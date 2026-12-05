//! SQLite persistence for scheduled tasks and webhook deliveries.
//!
//! Uses `<dataDir>/scheduled-tasks.sqlite` with `WAL` journal mode, `synchronous = FULL`,
//! `busy_timeout = 5000`, and `foreign_keys = ON`. Also supports an in-memory SQLite database
//! for unit tests.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ModelSelection, RuntimeMode};
use rusqlite::{Connection, OptionalExtension, Row, params};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const SCHEDULE_MAINTENANCE_WRITE_INTERVAL: u64 = 64;

use super::time::{compute_next_fixed_time_in_tz, format_rfc3339_ms, parse_time_of_day};
use super::timing::{StoredTiming, compute_next_run_for, defer_into_active_hours};
use super::{
    LastRunRecord, LastRunStatus, MAX_RECENT_RUNS, MIN_INTERVAL_MS, SCHEDULED_TASKS_DB_FILE,
    ScheduleError, StoredNotificationPolicy, StoredSchedule, TaskRecord, WebhookDeliveryRecord,
};

const MIN_CATCH_UP_GRACE_MS: i64 = 2 * 60 * 1000;
const MAX_CATCH_UP_GRACE_MS: i64 = 2 * 60 * 60 * 1000;

/// A firing skipped during a claim, for host-side notification.
#[derive(Debug, Clone)]
pub struct MissedFiring {
    pub task: TaskRecord,
    pub due_at_ms: i64,
}

/// A persisted missed-notice outbox entry. The firing id is its idempotency key.
#[derive(Debug, Clone)]
pub struct PendingMissedNotice {
    pub firing_id: String,
    pub task_id: String,
    pub title: String,
    pub thread_id: String,
    pub due_at_ms: i64,
    pub after_seq: u64,
}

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

/// Compute the half-period catch-up grace window for a due scheduled task.
/// Overdue firings outside this window are recorded as missed instead of dispatched.
pub fn catch_up_grace_ms(schedule: &StoredSchedule, due_at_ms: i64) -> Option<i64> {
    let schedule = effective_schedule(schedule);
    match &schedule {
        StoredSchedule::Interval { every_ms } => {
            let half = i64::try_from(every_ms / 2).unwrap_or(i64::MAX);
            Some(half.clamp(MIN_CATCH_UP_GRACE_MS, MAX_CATCH_UP_GRACE_MS))
        }
        StoredSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => fixed_time_grace_in_tz(&chrono::Local, time_of_day, weekdays.as_deref(), due_at_ms),
        StoredSchedule::Webhook { .. } => None,
    }
}

/// Compute a fixed-time schedule's grace using the elapsed UTC period in the supplied zone.
pub fn fixed_time_grace_in_tz<Tz: chrono::TimeZone>(
    tz: &Tz,
    time_of_day: &str,
    weekdays: Option<&[u8]>,
    due_at_ms: i64,
) -> Option<i64> {
    let (hour, minute) = parse_time_of_day(time_of_day).ok()?;
    let following_ms = compute_next_fixed_time_in_tz(tz, hour, minute, weekdays, due_at_ms)?;
    let period = following_ms.saturating_sub(due_at_ms);
    Some((period / 2).clamp(MIN_CATCH_UP_GRACE_MS, MAX_CATCH_UP_GRACE_MS))
}

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS missed_notice_outbox (
    firing_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    title TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    due_at_ms INTEGER NOT NULL,
    after_seq INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS deferred_schedule_firings (
    task_id TEXT PRIMARY KEY REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    due_at_ms INTEGER NOT NULL,
    deferred_until_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS scheduled_tasks (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    title TEXT NOT NULL,
    prompt TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    bound_thread_id TEXT,
    fresh_session INTEGER NOT NULL DEFAULT 0,
    schedule_json TEXT NOT NULL,
    notification_policy TEXT NOT NULL,
    next_run_at_ms INTEGER,
    last_run_status TEXT NOT NULL,
    last_run_json TEXT,
    recent_runs_json TEXT NOT NULL,
    last_run_error TEXT,
    run_count INTEGER NOT NULL DEFAULT 0,
    last_run_at_ms INTEGER,
    webhook_token TEXT,
    webhook_secret_digest TEXT,
    webhook_signature_secret_ref TEXT,
    creator_model_selection_json TEXT,
    creator_runtime_mode TEXT,
    creator_cwd TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    timing_json TEXT
);

CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_project
    ON scheduled_tasks(project_id, created_at_ms, id);

CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_next_run
    ON scheduled_tasks(enabled, next_run_at_ms)
    WHERE enabled = 1 AND next_run_at_ms IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_scheduled_tasks_webhook_token
    ON scheduled_tasks(webhook_token)
    WHERE webhook_token IS NOT NULL;

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    received_at_ms INTEGER NOT NULL,
    method TEXT NOT NULL,
    content_type TEXT,
    body_bytes INTEGER NOT NULL,
    outcome TEXT NOT NULL,
    signature_verified INTEGER NOT NULL,
    pending_window INTEGER,
    firing_accepted INTEGER,
    missing_fields_json TEXT NOT NULL,
    error TEXT
);

CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_task_received
    ON webhook_deliveries(task_id, received_at_ms DESC, id DESC);

CREATE TABLE IF NOT EXISTS webhook_admissions (
    delivery_id TEXT PRIMARY KEY NOT NULL,
    task_id TEXT NOT NULL,
    state TEXT NOT NULL,
    target_thread_id TEXT,
    error TEXT
);
CREATE TABLE IF NOT EXISTS webhook_orphan_failures (
    delivery_id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL, error TEXT NOT NULL
);
";

const SELECT_TASK_COLUMNS: &str = "
    id,
    project_id,
    title,
    prompt,
    enabled,
    bound_thread_id,
    fresh_session,
    schedule_json,
    notification_policy,
    next_run_at_ms,
    last_run_status,
    last_run_json,
    recent_runs_json,
    last_run_error,
    run_count,
    last_run_at_ms,
    webhook_token,
    webhook_secret_digest,
    webhook_signature_secret_ref,
    creator_model_selection_json,
    creator_runtime_mode,
    creator_cwd,
    created_at_ms,
    updated_at_ms,
    timing_json
";

/// Add columns introduced after a database was created (SQLite has no
/// `ADD COLUMN IF NOT EXISTS`). Old rows read the new column as NULL: the default timing.
fn migrate_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('scheduled_tasks')")?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if !names.iter().any(|n| n == "timing_json") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN timing_json TEXT;")?;
    }
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('missed_notice_outbox')")?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if !names.iter().any(|n| n == "after_seq") {
        conn.execute_batch(
            "ALTER TABLE missed_notice_outbox ADD COLUMN after_seq INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    Ok(())
}

fn timing_to_json(timing: &StoredTiming) -> Result<Option<String>, ScheduleError> {
    if *timing == StoredTiming::default() {
        return Ok(None);
    }
    serde_json::to_string(timing).map(Some).map_err(ser_err)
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
    conn: Connection,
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

fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    // PRAGMA incremental_vacuum(N) yields one row per freed page; step through all rows so
    // up to N pages are reclaimed rather than stopping after 1 page.
    if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
    }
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
        let conn = Connection::open(&path).map_err(db_err)?;
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
            .map_err(db_err)?;
        // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
        configure_auto_vacuum(&conn).map_err(db_err)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(db_err)?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)
            .map_err(db_err)?;
        conn.execute_batch(
            "PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(db_err)?;
        conn.execute_batch(SCHEMA_SQL).map_err(db_err)?;
        migrate_columns(&conn).map_err(db_err)?;
        ensure_private_file(&path);
        for suffix in ["-wal", "-shm"] {
            let mut side = path.as_os_str().to_owned();
            side.push(suffix);
            let side_path = Path::new(&side);
            if side_path.exists() {
                ensure_private_file(side_path);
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

    pub fn insert_task(&mut self, task: &TaskRecord) -> Result<(), ScheduleError> {
        let schedule_json = serde_json::to_string(&task.schedule).map_err(ser_err)?;
        let last_run_json = task
            .last_run
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;
        let model_json = task
            .creator_model_selection
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let runtime_mode = task.creator_runtime_mode.as_ref().map(RuntimeMode::as_str);
        let timing_json = timing_to_json(&task.timing)?;

        self.conn
            .execute(
                "INSERT INTO scheduled_tasks (
                    id, project_id, title, prompt, enabled, bound_thread_id, fresh_session,
                    schedule_json, notification_policy, next_run_at_ms, last_run_status,
                    last_run_json, recent_runs_json, last_run_error, run_count, last_run_at_ms,
                    webhook_token, webhook_secret_digest, webhook_signature_secret_ref,
                    creator_model_selection_json, creator_runtime_mode, creator_cwd,
                    created_at_ms, updated_at_ms, timing_json
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19,
                    ?20, ?21, ?22,
                    ?23, ?24, ?25
                )",
                params![
                    task.id,
                    task.project_id,
                    task.title,
                    task.prompt,
                    bool_to_i64(task.enabled),
                    task.bound_thread_id,
                    bool_to_i64(task.fresh_session),
                    schedule_json,
                    task.notification_policy.as_str(),
                    task.next_run_at_ms,
                    task.last_run_status.as_str(),
                    last_run_json,
                    recent_runs_json,
                    task.last_run_error,
                    task.run_count as i64,
                    task.last_run_at_ms,
                    task.webhook_token,
                    task.webhook_secret_digest,
                    task.webhook_signature_secret_ref,
                    model_json,
                    runtime_mode,
                    task.creator_cwd,
                    task.created_at_ms,
                    task.updated_at_ms,
                    timing_json,
                ],
            )
            .map_err(db_err)?;
        self.record_write();
        Ok(())
    }

    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>, ScheduleError> {
        let sql = format!("SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
        let row = self
            .conn
            .query_row(&sql, params![id], |r| Ok(row_to_task_raw(r)))
            .optional()
            .map_err(db_err)?;
        row.transpose()
    }

    pub fn list_tasks(&self, project_id: Option<&str>) -> Result<Vec<TaskRecord>, ScheduleError> {
        let mut out = Vec::new();
        match project_id {
            Some(pid) => {
                let sql = format!(
                    "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks
                     WHERE project_id = ?1
                     ORDER BY created_at_ms ASC, id ASC"
                );
                let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
                let rows = stmt
                    .query_map(params![pid], |r| Ok(row_to_task_raw(r)))
                    .map_err(db_err)?;
                for row in rows {
                    out.push(row.map_err(db_err)??);
                }
            }
            None => {
                let sql = format!(
                    "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks
                     ORDER BY created_at_ms ASC, id ASC"
                );
                let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
                let rows = stmt
                    .query_map([], |r| Ok(row_to_task_raw(r)))
                    .map_err(db_err)?;
                for row in rows {
                    out.push(row.map_err(db_err)??);
                }
            }
        }
        Ok(out)
    }

    pub fn update_task(&mut self, task: &TaskRecord) -> Result<(), ScheduleError> {
        let schedule_json = serde_json::to_string(&task.schedule).map_err(ser_err)?;
        let last_run_json = task
            .last_run
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;
        let model_json = task
            .creator_model_selection
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let runtime_mode = task.creator_runtime_mode.as_ref().map(RuntimeMode::as_str);
        let timing_json = timing_to_json(&task.timing)?;

        let changed = self
            .conn
            .execute(
                "UPDATE scheduled_tasks SET
                    project_id = ?2,
                    title = ?3,
                    prompt = ?4,
                    enabled = ?5,
                    bound_thread_id = ?6,
                    fresh_session = ?7,
                    schedule_json = ?8,
                    notification_policy = ?9,
                    next_run_at_ms = ?10,
                    last_run_status = ?11,
                    last_run_json = ?12,
                    recent_runs_json = ?13,
                    last_run_error = ?14,
                    run_count = ?15,
                    last_run_at_ms = ?16,
                    webhook_token = ?17,
                    webhook_secret_digest = ?18,
                    webhook_signature_secret_ref = ?19,
                    creator_model_selection_json = ?20,
                    creator_runtime_mode = ?21,
                    creator_cwd = ?22,
                    updated_at_ms = ?23,
                    timing_json = ?24
                 WHERE id = ?1",
                params![
                    task.id,
                    task.project_id,
                    task.title,
                    task.prompt,
                    bool_to_i64(task.enabled),
                    task.bound_thread_id,
                    bool_to_i64(task.fresh_session),
                    schedule_json,
                    task.notification_policy.as_str(),
                    task.next_run_at_ms,
                    task.last_run_status.as_str(),
                    last_run_json,
                    recent_runs_json,
                    task.last_run_error,
                    task.run_count as i64,
                    task.last_run_at_ms,
                    task.webhook_token,
                    task.webhook_secret_digest,
                    task.webhook_signature_secret_ref,
                    model_json,
                    runtime_mode,
                    task.creator_cwd,
                    task.updated_at_ms,
                    timing_json,
                ],
            )
            .map_err(db_err)?;
        if changed == 0 {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{}' not found",
                task.id
            )));
        }
        self.record_write();
        Ok(())
    }

    pub fn delete_task(&mut self, id: &str) -> Result<bool, ScheduleError> {
        let changed = self
            .conn
            .execute("DELETE FROM scheduled_tasks WHERE id = ?1", params![id])
            .map_err(db_err)?;
        if changed > 0 {
            self.record_write();
        }
        Ok(changed > 0)
    }

    pub fn list_tasks_by_bound_thread(
        &self,
        thread_id: &str,
    ) -> Result<Vec<TaskRecord>, ScheduleError> {
        let sql = format!(
            "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks
             WHERE bound_thread_id = ?1
             ORDER BY created_at_ms ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![thread_id], |r| Ok(row_to_task_raw(r)))
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)??);
        }
        Ok(out)
    }

    pub fn delete_tasks_by_bound_thread(
        &mut self,
        thread_id: &str,
    ) -> Result<usize, ScheduleError> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM scheduled_tasks WHERE bound_thread_id = ?1",
                params![thread_id],
            )
            .map_err(db_err)?;
        Ok(changed)
    }

    /// Atomically mark an enabled scheduled task due for immediate execution without touching
    /// `last_run`, `run_count`, or `recent_runs`.
    pub fn schedule_immediate_run(&mut self, id: &str, now_ms: i64) -> Result<bool, ScheduleError> {
        let changed = self
            .conn
            .execute(
                "UPDATE scheduled_tasks
                 SET next_run_at_ms = ?2, updated_at_ms = ?3
                 WHERE id = ?1 AND enabled = 1",
                params![id, now_ms, now_ms],
            )
            .map_err(db_err)?;
        Ok(changed > 0)
    }

    /// Return the earliest `next_run_at_ms` across all enabled non-webhook tasks.
    pub fn earliest_next_run_ms(&self) -> Result<Option<i64>, ScheduleError> {
        let min: Option<i64> = self
            .conn
            .query_row(
                "SELECT MIN(next_run_at_ms) FROM scheduled_tasks
                 WHERE enabled = 1 AND next_run_at_ms IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(min)
    }

    /// Atomically claim all enabled tasks with `next_run_at_ms <= now_ms` by advancing their
    /// `next_run_at_ms` in a single SQLite transaction BEFORE returning eligible tasks for dispatch.
    /// Tasks outside the catch-up window are recorded as missed and advanced without firing.
    pub fn claim_due_tasks(&mut self, now_ms: i64) -> Result<Vec<TaskRecord>, ScheduleError> {
        self.claim_due_tasks_with_missed(now_ms)
            .map(|(eligible, _)| eligible)
    }

    /// Claim due firings and return skipped firings to the host for notification.
    pub fn claim_due_tasks_with_missed(
        &mut self,
        now_ms: i64,
    ) -> Result<(Vec<TaskRecord>, Vec<MissedFiring>), ScheduleError> {
        self.claim_due_tasks_with_cursor(now_ms, |_| 0)
    }

    /// Capture a thread cursor before each outbox insertion, so retries only inspect newer lines.
    pub fn claim_due_tasks_with_cursor(
        &mut self,
        now_ms: i64,
        cursor: impl Fn(&str) -> u64,
    ) -> Result<(Vec<TaskRecord>, Vec<MissedFiring>), ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let sql = format!(
            "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks
             WHERE enabled = 1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms <= ?1
             ORDER BY next_run_at_ms ASC, id ASC"
        );
        let mut due = Vec::new();
        {
            let mut stmt = tx.prepare(&sql).map_err(db_err)?;
            let rows = stmt
                .query_map(params![now_ms], |r| Ok(row_to_task_raw(r)))
                .map_err(db_err)?;
            for row in rows {
                due.push(row.map_err(db_err)??);
            }
        }
        let mut eligible = Vec::new();
        let mut missed = Vec::new();
        for mut task in due {
            let next_due = task.next_run_at_ms.unwrap_or(now_ms);
            let due_at_ms: i64 = tx.query_row(
                "SELECT due_at_ms FROM deferred_schedule_firings WHERE task_id = ?1 AND deferred_until_ms = ?2",
                params![task.id, next_due], |r| r.get(0),
            ).optional().map_err(db_err)?.unwrap_or(next_due);
            let effective = effective_schedule(&task.schedule);
            // A catch-up outside active hours is deferred to the next opening, just like
            // an automatic firing originally scheduled outside the window.
            if let Some(opening) = defer_into_active_hours(&task.id, &task.timing, now_ms)
                && opening > now_ms
            {
                tx.execute(
                    "UPDATE scheduled_tasks SET next_run_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1",
                    params![task.id, opening, now_ms],
                ).map_err(db_err)?;
                tx.execute("INSERT INTO deferred_schedule_firings (task_id, due_at_ms, deferred_until_ms) VALUES (?1, ?2, ?3) ON CONFLICT(task_id) DO UPDATE SET due_at_ms = excluded.due_at_ms, deferred_until_ms = excluded.deferred_until_ms", params![task.id, due_at_ms, opening]).map_err(db_err)?;
                continue;
            }
            tx.execute(
                "DELETE FROM deferred_schedule_firings WHERE task_id = ?1",
                params![task.id],
            )
            .map_err(db_err)?;
            let next_ms = compute_next_run_for(&task.id, &effective, &task.timing, now_ms);
            tx.execute(
                "UPDATE scheduled_tasks SET next_run_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![task.id, next_ms, now_ms],
            )
            .map_err(db_err)?;
            task.next_run_at_ms = next_ms;
            task.updated_at_ms = now_ms;

            let overdue_ms = now_ms.saturating_sub(due_at_ms);
            if catch_up_grace_ms(&effective, due_at_ms)
                .is_some_and(|grace_ms| overdue_ms < grace_ms)
            {
                eligible.push(task);
            } else if !effective.is_webhook() {
                let record = LastRunRecord {
                    firing_id: goat2_host_kit::util::new_id("missed"),
                    run_id: None,
                    thread_id: None,
                    status: "missed".into(),
                    dispatch_status: "missed".into(),
                    requested_at: format_rfc3339_ms(due_at_ms),
                    dispatched_at: None,
                    completed_at: None,
                    error: None,
                    notification_suppressed: None,
                    nothing_to_do: None,
                };
                if let Some(thread_id) = task.bound_thread_id.as_deref() {
                    tx.execute(
                        "INSERT INTO missed_notice_outbox (firing_id, task_id, title, thread_id, due_at_ms, after_seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![record.firing_id, task.id, task.title, thread_id, due_at_ms, i64::try_from(cursor(thread_id)).unwrap_or(0)],
                    ).map_err(db_err)?;
                }
                task.recent_runs.insert(0, record);
                task.recent_runs.truncate(MAX_RECENT_RUNS);
                let json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;
                tx.execute(
                    "UPDATE scheduled_tasks SET recent_runs_json = ?2 WHERE id = ?1",
                    params![task.id, json],
                )
                .map_err(db_err)?;
                missed.push(MissedFiring { task, due_at_ms });
            }
        }
        tx.commit().map_err(db_err)?;
        Ok((eligible, missed))
    }

    /// List pending notices, including those committed before a host crash.
    pub fn pending_missed_notices(&self) -> Result<Vec<PendingMissedNotice>, ScheduleError> {
        let mut stmt = self.conn.prepare("SELECT firing_id, task_id, title, thread_id, due_at_ms, after_seq FROM missed_notice_outbox ORDER BY due_at_ms, firing_id").map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(PendingMissedNotice {
                    firing_id: r.get(0)?,
                    task_id: r.get(1)?,
                    title: r.get(2)?,
                    thread_id: r.get(3)?,
                    due_at_ms: r.get(4)?,
                    after_seq: u64::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    /// Acknowledge only after the notice is durably present in the thread log.
    pub fn acknowledge_missed_notice(&mut self, firing_id: &str) -> Result<(), ScheduleError> {
        self.conn
            .execute(
                "DELETE FROM missed_notice_outbox WHERE firing_id = ?1",
                params![firing_id],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Record that a firing was accepted/dispatched into a thread.
    /// Optionally persists `bound_thread_id_update` (used when `fresh_session` creates its
    /// reusable thread on first firing). Returns the updated `TaskRecord` if the task still exists.
    pub fn record_dispatch_started(
        &mut self,
        task_id: &str,
        now_ms: i64,
        bound_thread_id_update: Option<String>,
        last_run: LastRunRecord,
    ) -> Result<Option<TaskRecord>, ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let sql = format!("SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
        let existing = tx
            .query_row(&sql, params![task_id], |r| Ok(row_to_task_raw(r)))
            .optional()
            .map_err(db_err)?
            .transpose()?;
        let Some(mut task) = existing else {
            return Ok(None);
        };

        if let Some(tid) = bound_thread_id_update {
            task.bound_thread_id = Some(tid);
        }
        task.last_run_status = LastRunStatus::Running;
        task.last_run_error = None;
        task.run_count = task.run_count.saturating_add(1);
        task.last_run_at_ms = Some(now_ms);
        task.last_run = Some(last_run.clone());
        task.recent_runs.insert(0, last_run);
        task.recent_runs.truncate(MAX_RECENT_RUNS);
        task.updated_at_ms = now_ms;

        let last_run_json = task
            .last_run
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;

        tx.execute(
            "UPDATE scheduled_tasks SET
                bound_thread_id = ?2,
                last_run_status = ?3,
                last_run_json = ?4,
                recent_runs_json = ?5,
                last_run_error = ?6,
                run_count = ?7,
                last_run_at_ms = ?8,
                updated_at_ms = ?9
             WHERE id = ?1",
            params![
                task.id,
                task.bound_thread_id,
                task.last_run_status.as_str(),
                last_run_json,
                recent_runs_json,
                task.last_run_error,
                task.run_count as i64,
                task.last_run_at_ms,
                task.updated_at_ms,
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(Some(task))
    }

    /// Record a firing that failed during dispatch admission (before an engine run could start).
    pub fn record_dispatch_failed(
        &mut self,
        task_id: &str,
        now_ms: i64,
        last_run: LastRunRecord,
        error: &str,
    ) -> Result<Option<TaskRecord>, ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let sql = format!("SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
        let existing = tx
            .query_row(&sql, params![task_id], |r| Ok(row_to_task_raw(r)))
            .optional()
            .map_err(db_err)?
            .transpose()?;
        let Some(mut task) = existing else {
            return Ok(None);
        };

        task.last_run_status = LastRunStatus::Failed;
        task.last_run_error = Some(error.to_owned());
        task.run_count = task.run_count.saturating_add(1);
        task.last_run_at_ms = Some(now_ms);
        task.last_run = Some(last_run.clone());
        task.recent_runs.insert(0, last_run);
        task.recent_runs.truncate(MAX_RECENT_RUNS);
        task.updated_at_ms = now_ms;

        let last_run_json = task
            .last_run
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;

        tx.execute(
            "UPDATE scheduled_tasks SET
                last_run_status = ?2,
                last_run_json = ?3,
                recent_runs_json = ?4,
                last_run_error = ?5,
                run_count = ?6,
                last_run_at_ms = ?7,
                updated_at_ms = ?8
             WHERE id = ?1",
            params![
                task.id,
                task.last_run_status.as_str(),
                last_run_json,
                recent_runs_json,
                task.last_run_error,
                task.run_count as i64,
                task.last_run_at_ms,
                task.updated_at_ms,
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(Some(task))
    }

    /// Update a previously dispatched firing once its run completes or fails.
    #[allow(clippy::too_many_arguments)]
    pub fn record_run_finished(
        &mut self,
        task_id: &str,
        firing_id: &str,
        run_id: Option<&str>,
        succeeded: bool,
        finished_at_ms: i64,
        error: Option<String>,
        notification_suppressed: Option<bool>,
    ) -> Result<(), ScheduleError> {
        self.record_run_settled(
            task_id,
            firing_id,
            run_id,
            RunSettlement {
                succeeded,
                nothing_to_do: false,
                finished_at_ms,
                error,
                notification_suppressed,
            },
        )
    }

    /// Update a previously dispatched firing once its run settles, including a silent
    /// `nothing_to_do` completion.
    pub fn record_run_settled(
        &mut self,
        task_id: &str,
        firing_id: &str,
        run_id: Option<&str>,
        settlement: RunSettlement,
    ) -> Result<(), ScheduleError> {
        let RunSettlement {
            succeeded,
            nothing_to_do,
            finished_at_ms,
            error,
            notification_suppressed,
        } = settlement;
        let nothing_to_do = (succeeded && nothing_to_do).then_some(true);
        let tx = self.conn.transaction().map_err(db_err)?;
        let sql = format!("SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
        let existing = tx
            .query_row(&sql, params![task_id], |r| Ok(row_to_task_raw(r)))
            .optional()
            .map_err(db_err)?
            .transpose()?;
        let Some(mut task) = existing else {
            return Ok(());
        };

        let finished_iso = format_rfc3339_ms(finished_at_ms);
        let run_status = if succeeded { "completed" } else { "failed" };

        if let Some(entry) = task
            .recent_runs
            .iter_mut()
            .find(|r| r.firing_id == firing_id)
        {
            if let Some(rid) = run_id {
                entry.run_id = Some(rid.to_owned());
            }
            entry.status = run_status.to_owned();
            entry.completed_at = Some(finished_iso.clone());
            entry.error = error.clone();
            if notification_suppressed.is_some() {
                entry.notification_suppressed = notification_suppressed;
            }
            entry.nothing_to_do = nothing_to_do;
        }

        if let Some(last) = task.last_run.as_mut()
            && last.firing_id == firing_id
        {
            if let Some(rid) = run_id {
                last.run_id = Some(rid.to_owned());
            }
            last.status = run_status.to_owned();
            last.completed_at = Some(finished_iso);
            last.error = error.clone();
            if notification_suppressed.is_some() {
                last.notification_suppressed = notification_suppressed;
            }
            last.nothing_to_do = nothing_to_do;
            task.last_run_status = if succeeded {
                LastRunStatus::Succeeded
            } else {
                LastRunStatus::Failed
            };
            task.last_run_error = error;
        }

        task.updated_at_ms = finished_at_ms;

        let last_run_json = task
            .last_run
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(ser_err)?;
        let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;

        tx.execute(
            "UPDATE scheduled_tasks SET
                last_run_status = ?2,
                last_run_json = ?3,
                recent_runs_json = ?4,
                last_run_error = ?5,
                updated_at_ms = ?6
             WHERE id = ?1",
            params![
                task.id,
                task.last_run_status.as_str(),
                last_run_json,
                recent_runs_json,
                task.last_run_error,
                task.updated_at_ms,
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(())
    }

    /// Settle any task rows left with `last_run_status = 'running'` when the host restarts
    /// so interrupted runs never remain stuck in `"running"` forever (GOAT 1 parity: unknown
    /// interrupted runs are settled, never resent).
    pub fn settle_stale_running(&mut self, now_ms: i64) -> Result<usize, ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let sql = format!(
            "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE last_run_status = 'running'"
        );
        let stale: Vec<TaskRecord> = {
            let mut stmt = tx.prepare(&sql).map_err(db_err)?;
            let mapped = stmt
                .query_map([], |r| Ok(row_to_task_raw(r)))
                .map_err(db_err)?;
            let mut out = Vec::new();
            for item in mapped {
                out.push(item.map_err(db_err)??);
            }
            out
        };
        if stale.is_empty() {
            return Ok(0);
        }
        let reason = "interrupted by host restart".to_owned();
        let finished_iso = format_rfc3339_ms(now_ms);
        let count = stale.len();
        for mut task in stale {
            if let Some(last) = task.last_run.as_mut()
                && last.status == "running"
            {
                last.status = "failed".to_owned();
                last.completed_at = Some(finished_iso.clone());
                last.error = Some(reason.clone());
            }
            for entry in &mut task.recent_runs {
                if entry.status == "running" {
                    entry.status = "failed".to_owned();
                    entry.completed_at = Some(finished_iso.clone());
                    entry.error = Some(reason.clone());
                }
            }
            let last_run_json = task
                .last_run
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(ser_err)?;
            let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(ser_err)?;
            tx.execute(
                "UPDATE scheduled_tasks SET
                    last_run_status = 'failed',
                    last_run_json = ?2,
                    recent_runs_json = ?3,
                    last_run_error = ?4,
                    updated_at_ms = ?5
                 WHERE id = ?1",
                params![task.id, last_run_json, recent_runs_json, reason, now_ms],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(count)
    }

    pub fn insert_delivery(
        &mut self,
        delivery: &WebhookDeliveryRecord,
    ) -> Result<(), ScheduleError> {
        let missing_fields_json =
            serde_json::to_string(&delivery.missing_fields).map_err(ser_err)?;
        self.conn
            .execute(
                "INSERT INTO webhook_deliveries (
                    id, task_id, received_at_ms, method, content_type, body_bytes,
                    outcome, signature_verified, pending_window, firing_accepted,
                    missing_fields_json, error
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    delivery.id,
                    delivery.task_id,
                    delivery.received_at_ms,
                    delivery.method,
                    delivery.content_type,
                    delivery.body_bytes as i64,
                    delivery.outcome,
                    bool_to_i64(delivery.signature_verified),
                    delivery.pending_window.map(bool_to_i64),
                    delivery.firing_accepted.map(bool_to_i64),
                    missing_fields_json,
                    delivery.error,
                ],
            )
            .map_err(db_err)?;
        self.record_write();
        Ok(())
    }

    /// Persist the delivery and its dispatch intent together before contacting an actor.
    pub fn intake_webhook(
        &mut self,
        delivery: &WebhookDeliveryRecord,
    ) -> Result<(String, Option<String>), ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        tx.execute("INSERT OR IGNORE INTO webhook_deliveries (id, task_id, received_at_ms, method, content_type, body_bytes, outcome, signature_verified, pending_window, firing_accepted, missing_fields_json, error) VALUES (?1, ?2, ?3, 'POST', NULL, ?4, 'pending', 1, 1, 0, '[]', NULL)", params![delivery.id, delivery.task_id, delivery.received_at_ms, delivery.body_bytes as i64]).map_err(db_err)?;
        tx.execute("INSERT OR IGNORE INTO webhook_admissions (delivery_id, task_id, state) VALUES (?1, ?2, 'pending')", params![delivery.id, delivery.task_id]).map_err(db_err)?;
        let state = tx
            .query_row(
                "SELECT state, target_thread_id FROM webhook_admissions WHERE delivery_id = ?1",
                params![delivery.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(state)
    }

    pub fn webhook_target(&mut self, id: &str, target: &str) -> Result<(), ScheduleError> {
        self.conn.execute("UPDATE webhook_admissions SET target_thread_id = ?2 WHERE delivery_id = ?1 AND state = 'pending'", params![id, target]).map_err(db_err)?;
        Ok(())
    }

    pub fn finish_webhook(
        &mut self,
        id: &str,
        accepted: bool,
        error: Option<&str>,
    ) -> Result<(), ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let state = if accepted { "accepted" } else { "failed" };
        tx.execute(
            "UPDATE webhook_admissions SET state = ?2, error = ?3 WHERE delivery_id = ?1",
            params![id, state, error],
        )
        .map_err(db_err)?;
        tx.execute("UPDATE webhook_deliveries SET outcome = ?2, pending_window = 0, firing_accepted = ?3, error = ?4 WHERE id = ?1", params![id, if accepted { "accepted" } else { "dispatch_failed" }, bool_to_i64(accepted), error]).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn fail_orphan_webhook(&mut self, id: &str, task_id: &str) -> Result<(), ScheduleError> {
        self.conn.execute("INSERT OR IGNORE INTO webhook_orphan_failures (delivery_id, task_id, error) VALUES (?1, ?2, 'scheduled task not found')", params![id, task_id]).map_err(db_err)?;
        Ok(())
    }

    pub fn prepare_webhook(
        &mut self,
        id: &str,
        missing: &[String],
        filtered: bool,
        content_type: Option<&str>,
    ) -> Result<(), ScheduleError> {
        let missing = serde_json::to_string(missing).map_err(ser_err)?;
        let tx = self.conn.transaction().map_err(db_err)?;
        tx.execute("UPDATE webhook_deliveries SET missing_fields_json = ?2, content_type = ?3, outcome = CASE WHEN ?4 THEN 'filtered' ELSE outcome END, pending_window = CASE WHEN ?4 THEN 0 ELSE pending_window END WHERE id = ?1", params![id, missing, content_type, filtered]).map_err(db_err)?;
        if filtered {
            tx.execute(
                "UPDATE webhook_admissions SET state = 'filtered' WHERE delivery_id = ?1",
                params![id],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn list_deliveries(
        &self,
        task_id: &str,
        limit: usize,
    ) -> Result<Vec<WebhookDeliveryRecord>, ScheduleError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT
                    id, task_id, received_at_ms, method, content_type, body_bytes,
                    outcome, signature_verified, pending_window, firing_accepted,
                    missing_fields_json, error
                 FROM webhook_deliveries
                 WHERE task_id = ?1
                 ORDER BY received_at_ms DESC, id DESC
                 LIMIT ?2",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![task_id, limit as i64], |r| {
                Ok(row_to_delivery_raw(r))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)??);
        }
        Ok(out)
    }
}

fn row_to_task_raw(row: &Row<'_>) -> Result<TaskRecord, ScheduleError> {
    let id: String = row.get(0).map_err(db_err)?;
    let project_id: String = row.get(1).map_err(db_err)?;
    let title: String = row.get(2).map_err(db_err)?;
    let prompt: String = row.get(3).map_err(db_err)?;
    let enabled_i64: i64 = row.get(4).map_err(db_err)?;
    let bound_thread_id: Option<String> = row.get(5).map_err(db_err)?;
    let fresh_session_i64: i64 = row.get(6).map_err(db_err)?;
    let schedule_json: String = row.get(7).map_err(db_err)?;
    let notification_policy_raw: String = row.get(8).map_err(db_err)?;
    let next_run_at_ms: Option<i64> = row.get(9).map_err(db_err)?;
    let last_run_status_raw: String = row.get(10).map_err(db_err)?;
    let last_run_json: Option<String> = row.get(11).map_err(db_err)?;
    let recent_runs_json: String = row.get(12).map_err(db_err)?;
    let last_run_error: Option<String> = row.get(13).map_err(db_err)?;
    let run_count_i64: i64 = row.get(14).map_err(db_err)?;
    let last_run_at_ms: Option<i64> = row.get(15).map_err(db_err)?;
    let webhook_token: Option<String> = row.get(16).map_err(db_err)?;
    let webhook_secret_digest: Option<String> = row.get(17).map_err(db_err)?;
    let webhook_signature_secret_ref: Option<String> = row.get(18).map_err(db_err)?;
    let creator_model_json: Option<String> = row.get(19).map_err(db_err)?;
    let creator_runtime_mode_raw: Option<String> = row.get(20).map_err(db_err)?;
    let creator_cwd: Option<String> = row.get(21).map_err(db_err)?;
    let created_at_ms: i64 = row.get(22).map_err(db_err)?;
    let updated_at_ms: i64 = row.get(23).map_err(db_err)?;
    let timing_json: Option<String> = row.get(24).map_err(db_err)?;

    let schedule: StoredSchedule = serde_json::from_str(&schedule_json).map_err(de_err)?;
    let notification_policy = StoredNotificationPolicy::parse(&notification_policy_raw)?;
    let last_run_status = LastRunStatus::parse(&last_run_status_raw)?;
    let last_run: Option<LastRunRecord> = last_run_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(de_err)?;
    let recent_runs: Vec<LastRunRecord> =
        serde_json::from_str(&recent_runs_json).map_err(de_err)?;
    let creator_model_selection: Option<ModelSelection> = creator_model_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(de_err)?;
    let timing: StoredTiming = timing_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(de_err)?
        .unwrap_or_default();
    let creator_runtime_mode: Option<RuntimeMode> = creator_runtime_mode_raw
        .map(|raw| serde_json::from_value(serde_json::Value::String(raw)))
        .transpose()
        .map_err(de_err)?;

    Ok(TaskRecord {
        id,
        project_id,
        title,
        prompt,
        enabled: enabled_i64 != 0,
        bound_thread_id,
        fresh_session: fresh_session_i64 != 0,
        schedule,
        notification_policy,
        next_run_at_ms,
        last_run_status,
        last_run,
        recent_runs,
        last_run_error,
        run_count: u64::try_from(run_count_i64).unwrap_or(0),
        last_run_at_ms,
        webhook_token,
        webhook_secret_digest,
        webhook_signature_secret_ref,
        creator_model_selection,
        creator_runtime_mode,
        creator_cwd,
        timing,
        created_at_ms,
        updated_at_ms,
    })
}

fn row_to_delivery_raw(row: &Row<'_>) -> Result<WebhookDeliveryRecord, ScheduleError> {
    let id: String = row.get(0).map_err(db_err)?;
    let task_id: String = row.get(1).map_err(db_err)?;
    let received_at_ms: i64 = row.get(2).map_err(db_err)?;
    let method: String = row.get(3).map_err(db_err)?;
    let content_type: Option<String> = row.get(4).map_err(db_err)?;
    let body_bytes_i64: i64 = row.get(5).map_err(db_err)?;
    let outcome: String = row.get(6).map_err(db_err)?;
    let signature_verified_i64: i64 = row.get(7).map_err(db_err)?;
    let pending_window_i64: Option<i64> = row.get(8).map_err(db_err)?;
    let firing_accepted_i64: Option<i64> = row.get(9).map_err(db_err)?;
    let missing_fields_json: String = row.get(10).map_err(db_err)?;
    let error: Option<String> = row.get(11).map_err(db_err)?;

    let missing_fields: Vec<String> = serde_json::from_str(&missing_fields_json).map_err(de_err)?;

    Ok(WebhookDeliveryRecord {
        id,
        task_id,
        received_at_ms,
        method,
        content_type,
        body_bytes: u64::try_from(body_bytes_i64).unwrap_or(0),
        outcome,
        signature_verified: signature_verified_i64 != 0,
        pending_window: pending_window_i64.map(|v| v != 0),
        firing_accepted: firing_accepted_i64.map(|v| v != 0),
        missing_fields,
        error,
    })
}

fn bool_to_i64(v: bool) -> i64 {
    if v { 1 } else { 0 }
}

fn db_err(err: rusqlite::Error) -> ScheduleError {
    ScheduleError::Internal(format!("scheduled tasks database error: {err}"))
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
