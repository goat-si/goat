//! SQLite persistence for scheduled tasks and webhook deliveries.
//!
//! Uses `<dataDir>/scheduled-tasks.sqlite` with `WAL` journal mode, `synchronous = FULL`,
//! `busy_timeout = 5000`, and `foreign_keys = ON`. Also supports an in-memory SQLite database
//! for unit tests.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ModelSelection, RuntimeMode};
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OptionalExtension, Row, params};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;

#[path = "store_rotations.rs"]
mod rotations;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const SCHEDULE_MAINTENANCE_WRITE_INTERVAL: u64 = 64;

use super::time::{compute_next_run_ms, format_rfc3339_ms};
use super::timing::{StoredTiming, compute_next_run_for};
use super::{
    LastRunRecord, LastRunStatus, MAX_RECENT_RUNS, MIN_INTERVAL_MS, SCHEDULED_TASKS_DB_FILE,
    ScheduleError, StoredNotificationPolicy, StoredSchedule, TaskRecord, WebhookDeliveryRecord,
    WebhookRequestLog,
};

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

mod app_event_store;
pub use app_event_store::{AppEventBatch, AttemptRecord, QueuedAppEvent};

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

const SCHEMA_SQL: &str = "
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
    timing_json TEXT,
    gate_script TEXT,
    gate_timeout_ms INTEGER,
    webhook_routing_json TEXT,
    expires_at_ms INTEGER,
    creator_project_id TEXT,
    starts_at_ms INTEGER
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
CREATE TABLE IF NOT EXISTS app_event_dedup (
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    dedup_key TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, dedup_key)
);
CREATE TABLE IF NOT EXISTS app_event_queue (
    id TEXT PRIMARY KEY NOT NULL,
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    conversation_key TEXT,
    state TEXT NOT NULL,
    first_at_ms INTEGER NOT NULL,
    due_at_ms INTEGER NOT NULL,
    event_count INTEGER NOT NULL,
    chars INTEGER NOT NULL,
    events_json TEXT NOT NULL,
    claim_epoch TEXT,
    scope TEXT NOT NULL DEFAULT '',
    target_thread_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_app_event_queue_state_due ON app_event_queue(state, due_at_ms);
CREATE TABLE IF NOT EXISTS app_event_attempts (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    event_type TEXT NOT NULL,
    received_at_ms INTEGER NOT NULL,
    outcome TEXT NOT NULL,
    reason TEXT,
    firing_id TEXT,
    summary TEXT
);
CREATE INDEX IF NOT EXISTS idx_app_event_attempts_task ON app_event_attempts(task_id, seq DESC);
CREATE TABLE IF NOT EXISTS app_event_threads (
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    conversation_key TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    PRIMARY KEY (task_id, conversation_key)
);
-- Every thread a task's firings ran in (B-15): a thread_event routine never fires on its own
-- run threads, however many runs ago they were.
CREATE TABLE IF NOT EXISTS scheduled_task_threads (
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    PRIMARY KEY (task_id, thread_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS webhook_capture_arms (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    armed_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS webhook_transfer_locks (
    task_id TEXT PRIMARY KEY NOT NULL,
    transfer_id TEXT NOT NULL,
    role TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS webhook_secret_rotations (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    request_id TEXT NOT NULL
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
    timing_json,
    gate_script,
    gate_timeout_ms,
    expires_at_ms,
    creator_project_id,
    starts_at_ms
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
    if !names.iter().any(|n| n == "gate_script") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN gate_script TEXT;")?;
    }
    if !names.iter().any(|n| n == "gate_timeout_ms") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN gate_timeout_ms INTEGER;")?;
    }
    if !names.iter().any(|n| n == "webhook_routing_json") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN webhook_routing_json TEXT;")?;
    }
    if !names.iter().any(|n| n == "expires_at_ms") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN expires_at_ms INTEGER;")?;
    }
    if !names.iter().any(|n| n == "creator_project_id") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN creator_project_id TEXT;")?;
    }
    if !names.iter().any(|n| n == "starts_at_ms") {
        conn.execute_batch("ALTER TABLE scheduled_tasks ADD COLUMN starts_at_ms INTEGER;")?;
    }
    // The stored request of a webhook delivery (inspection, capture and replay). Rows written
    // before these columns read them as NULL: no stored request.
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('webhook_deliveries')")?;
    let delivery_columns = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for (column, ty) in [
        ("request_query", "TEXT"),
        ("request_headers_json", "TEXT"),
        ("request_body", "TEXT"),
        ("request_body_truncated", "INTEGER"),
        ("rendered_prompt", "TEXT"),
    ] {
        if !delivery_columns.iter().any(|n| n == column) {
            conn.execute_batch(&format!(
                "ALTER TABLE webhook_deliveries ADD COLUMN {column} {ty};"
            ))?;
        }
    }
    // App event queue rows keep the trigger they were admitted under and their dispatch target.
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('app_event_queue')")?;
    let queue_columns = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for (column, ty) in [
        ("scope", "TEXT NOT NULL DEFAULT ''"),
        ("target_thread_id", "TEXT"),
    ] {
        if !queue_columns.iter().any(|n| n == column) {
            conn.execute_batch(&format!(
                "ALTER TABLE app_event_queue ADD COLUMN {column} {ty};"
            ))?;
        }
    }
    Ok(())
}

/// Recorded deliveries kept per task (GOAT 1 parity): filtered requests have their own, smaller
/// bucket so a noisy filter cannot push real runs out of the history.
const WEBHOOK_DELIVERY_RETENTION: i64 = 50;
const WEBHOOK_FILTERED_DELIVERY_RETENTION: i64 = 20;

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
        let journal = Journal::prepare(&conn, "scheduled-tasks").map_err(db_err)?;
        configure_auto_vacuum(&conn).map_err(db_err)?;
        journal.apply(&conn, "FULL").map_err(db_err)?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)
            .map_err(db_err)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")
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
        self.insert_task_row(task)?;
        self.note_capture_arm(&task.id, false, task)
    }

    /// When capture mode turns on, remember that moment: only requests received from then on
    /// may become the sample (dispatching other requests moves `updated_at_ms`, never this).
    fn note_capture_arm(
        &mut self,
        id: &str,
        was_armed: bool,
        task: &TaskRecord,
    ) -> Result<(), ScheduleError> {
        let armed = task.schedule.capture_armed();
        if armed && !was_armed {
            self.conn
                .execute(
                    "INSERT OR REPLACE INTO webhook_capture_arms (task_id, armed_at_ms) VALUES (?1, ?2)",
                    params![id, task.updated_at_ms],
                )
                .map_err(db_err)?;
        } else if !armed {
            self.conn
                .execute(
                    "DELETE FROM webhook_capture_arms WHERE task_id = ?1",
                    params![id],
                )
                .map_err(db_err)?;
        }
        Ok(())
    }

    /// When capture mode was armed for `task_id` (`None`: not armed, or armed by an older host).
    pub fn capture_armed_at(&self, task_id: &str) -> Result<Option<i64>, ScheduleError> {
        self.conn
            .query_row(
                "SELECT armed_at_ms FROM webhook_capture_arms WHERE task_id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_task_row(&mut self, task: &TaskRecord) -> Result<(), ScheduleError> {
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
                    created_at_ms, updated_at_ms, timing_json, gate_script, gate_timeout_ms,
                    expires_at_ms, creator_project_id, starts_at_ms
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19,
                    ?20, ?21, ?22,
                    ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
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
                    task.gate_script,
                    task.gate_timeout_ms.and_then(|v| i64::try_from(v).ok()),
                    task.expires_at_ms,
                    task.creator_project_id,
                    task.starts_at_ms,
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

    /// Every task whose row decodes, oldest first. Unlike [Self::list_tasks], a row whose columns
    /// do not decode is skipped (logged with its id), so one corrupt row cannot stop the
    /// event-triggered routines. A SQLite error while stepping still fails the call, so a caller
    /// never mistakes a partial read for the full list.
    pub fn list_readable_tasks(&self) -> Result<Vec<TaskRecord>, ScheduleError> {
        let sql = format!(
            "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks
             ORDER BY created_at_ms ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                let id: Option<String> = r.get(0).ok();
                Ok((id, row_to_task_raw(r)))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            match row {
                Ok((_, Ok(task))) => out.push(task),
                Ok((id, Err(err))) => {
                    tracing::warn!(task_id = id.as_deref().unwrap_or("?"), %err, "skipping unreadable scheduled task row");
                }
                Err(err) => return Err(db_err(err)),
            }
        }
        Ok(out)
    }

    /// Whether one of `task_id`'s firings ran in `thread_id` (recorded at dispatch).
    pub fn task_owns_thread(&self, task_id: &str, thread_id: &str) -> Result<bool, ScheduleError> {
        self.conn
            .query_row(
                "SELECT 1 FROM scheduled_task_threads WHERE task_id = ?1 AND thread_id = ?2",
                params![task_id, thread_id],
                |_| Ok(()),
            )
            .optional()
            .map(|row| row.is_some())
            .map_err(db_err)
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
        let was_armed = self
            .get_task(&task.id)?
            .is_some_and(|old| old.schedule.capture_armed());
        self.update_task_row(task)?;
        self.note_capture_arm(&task.id, was_armed, task)
    }

    fn update_task_row(&mut self, task: &TaskRecord) -> Result<(), ScheduleError> {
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
                    timing_json = ?24,
                    gate_script = ?25,
                    gate_timeout_ms = ?26,
                    expires_at_ms = ?27,
                    creator_project_id = ?28,
                    starts_at_ms = ?29
                 WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = ?1)",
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
                    task.gate_script,
                    task.gate_timeout_ms.and_then(|v| i64::try_from(v).ok()),
                    task.expires_at_ms,
                    task.creator_project_id,
                    task.starts_at_ms,
                ],
            )
            .map_err(db_err)?;
        if changed == 0 {
            transfer_unlocked(&self.conn, &task.id)?;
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
            .execute(
                "DELETE FROM scheduled_tasks WHERE id = ?1 \
                 AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = ?1)",
                params![id],
            )
            .map_err(db_err)?;
        if changed == 0 {
            transfer_unlocked(&self.conn, id)?;
            return Ok(false);
        }
        self.record_write();
        Ok(true)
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
        // One write transaction: a routine a webhook transfer owns refuses the whole delete, so nothing is
        // deleted in part.
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let owned: Option<String> = tx
            .query_row(
                "SELECT t.id FROM scheduled_tasks t JOIN webhook_transfer_locks l ON l.task_id = t.id \
                 WHERE t.bound_thread_id = ?1 LIMIT 1",
                params![thread_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if let Some(id) = owned {
            return Err(transfer_conflict(&id));
        }
        let changed = tx
            .execute(
                "DELETE FROM scheduled_tasks WHERE bound_thread_id = ?1",
                params![thread_id],
            )
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(changed)
    }

    /// Turns off the enabled routines of a thread in one write: (id, whether it is a webhook routine).
    pub(super) fn pause_tasks_by_bound_thread(
        &mut self,
        thread_id: &str,
        now_ms: i64,
    ) -> Result<Vec<(String, bool)>, ScheduleError> {
        let enabled: Vec<_> = (self.list_tasks_by_bound_thread(thread_id)?.into_iter())
            .filter(|task| task.enabled)
            .collect();
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_err)?;
        for task in &enabled {
            // A routine on its way to another machine is not this one's to change.
            transfer_unlocked(&tx, &task.id)?;
            tx.execute(
                "UPDATE scheduled_tasks SET enabled = 0, next_run_at_ms = NULL, updated_at_ms = ?2 WHERE id = ?1",
                params![task.id, now_ms],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(enabled
            .into_iter()
            .map(|task| (task.id, task.schedule.is_webhook()))
            .collect())
    }

    /// Atomically mark an enabled scheduled task due for immediate execution without touching
    /// `last_run`, `run_count`, or `recent_runs`.
    pub fn schedule_immediate_run(&mut self, id: &str, now_ms: i64) -> Result<bool, ScheduleError> {
        let changed = self
            .conn
            .execute(
                "UPDATE scheduled_tasks
                 SET next_run_at_ms = ?2, updated_at_ms = ?3
                 WHERE id = ?1 AND enabled = 1 AND (expires_at_ms IS NULL OR expires_at_ms > ?3)",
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
    /// Tasks overdue beyond their half-period catch-up grace window have `next_run_at_ms` advanced
    /// forward silently without firing, preventing overdue bursts after sleep or restart.
    pub fn claim_due_tasks(&mut self, now_ms: i64) -> Result<Vec<TaskRecord>, ScheduleError> {
        self.claim_due_tasks_if(now_ms, |_| true)
    }

    /// A frozen or remote-owned bot retains its unclaimed due occurrence.
    /// The predicate must not re-enter the schedule store.
    pub fn claim_due_tasks_if(
        &mut self,
        now_ms: i64,
        allow: impl Fn(&TaskRecord) -> bool,
    ) -> Result<Vec<TaskRecord>, ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let sql = format!(
            "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks
             WHERE enabled = 1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms <= ?1
               AND (expires_at_ms IS NULL OR expires_at_ms > ?1)
             ORDER BY next_run_at_ms ASC, id ASC"
        );
        let mut due = Vec::new();
        let mut corrupt: Vec<(String, String)> = Vec::new();
        {
            let mut stmt = tx.prepare(&sql).map_err(db_err)?;
            let rows = stmt
                .query_map(params![now_ms], |r| {
                    let row_id = r.get::<_, String>(0).ok();
                    Ok((row_id, row_to_task_raw(r)))
                })
                .map_err(db_err)?;
            for row in rows {
                let (row_id, parsed) = row.map_err(db_err)?;
                match parsed {
                    Ok(task) => due.push(task),
                    Err(err) => {
                        if let Some(id) = row_id {
                            corrupt.push((id, err.to_string()));
                        } else {
                            return Err(err);
                        }
                    }
                }
            }
        }
        for (corrupt_id, reason) in corrupt {
            tracing::warn!(
                task_id = %corrupt_id,
                error = %reason,
                "quarantining corrupt due scheduled task row to prevent head-of-line starvation"
            );
            tx.execute(
                "UPDATE scheduled_tasks
                 SET enabled = 0,
                     next_run_at_ms = NULL,
                     last_run_status = 'failed',
                     last_run_error = ?2,
                     updated_at_ms = ?3
                 WHERE id = ?1",
                params![
                    corrupt_id,
                    format!("corrupt task row quarantined: {reason}"),
                    now_ms
                ],
            )
            .map_err(db_err)?;
        }
        let mut eligible = Vec::new();
        for mut task in due.into_iter().filter(allow) {
            let due_at_ms = task.next_run_at_ms.unwrap_or(now_ms);
            let effective = effective_schedule(&task.schedule);
            let next_ms = compute_next_run_for(
                &task.id,
                &effective,
                &task.timing,
                task.starts_at_ms,
                now_ms,
            );
            tx.execute(
                "UPDATE scheduled_tasks SET next_run_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![task.id, next_ms, now_ms],
            )
            .map_err(db_err)?;
            task.next_run_at_ms = next_ms;
            task.updated_at_ms = now_ms;

            let overdue_ms = now_ms.saturating_sub(due_at_ms);
            if catch_up_grace_ms(&effective, due_at_ms)
                .is_some_and(|grace_ms| overdue_ms <= grace_ms)
            {
                eligible.push(task);
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(eligible)
    }

    /// Put back occurrences whose claim could not be confirmed, so nothing that never fired is
    /// lost: each becomes due again and shows `error` as a failed last run (a run still in
    /// progress keeps `running`). A row paused, rescheduled or reclaimed since the claim (its
    /// watermark moved), or given a start that is still ahead, keeps its state. Returns how many
    /// rows were put back.
    pub fn release_claimed_tasks(
        &mut self,
        claims: &[TimerClaim],
        error: &str,
        now_ms: i64,
    ) -> Result<usize, ScheduleError> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let mut released = 0;
        for claim in claims {
            released += tx
                .execute(
                    "UPDATE scheduled_tasks
                     SET next_run_at_ms = ?2,
                         last_run_error = ?3,
                         last_run_status = CASE last_run_status
                             WHEN 'running' THEN 'running' ELSE 'failed' END,
                         updated_at_ms = ?4
                     WHERE id = ?1 AND enabled = 1 AND next_run_at_ms IS ?5
                       AND (starts_at_ms IS NULL OR starts_at_ms <= ?4 OR starts_at_ms IS ?6)",
                    params![
                        claim.id,
                        claim.due_at_ms,
                        error,
                        now_ms,
                        claim.next_run_at_ms,
                        claim.starts_at_ms
                    ],
                )
                .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        if released > 0 {
            self.record_write();
        }
        Ok(released)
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

        if let Some(thread_id) = last_run.thread_id.as_deref() {
            tx.execute(
                "INSERT OR IGNORE INTO scheduled_task_threads (task_id, thread_id) VALUES (?1, ?2)",
                params![task_id, thread_id],
            )
            .map_err(db_err)?;
        }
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

    /// Record a 0-token `gate_script` no-op firing without creating a thread or starting an LLM
    /// turn. Preserves `next_run_at_ms` and records `last_run_status = Succeeded`.
    pub fn record_gate_noop(
        &mut self,
        task_id: &str,
        now_ms: i64,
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

        task.last_run_status = LastRunStatus::Succeeded;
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
                last_run_status = ?2,
                last_run_json = ?3,
                recent_runs_json = ?4,
                last_run_error = NULL,
                run_count = ?5,
                last_run_at_ms = ?6,
                updated_at_ms = ?7
             WHERE id = ?1",
            params![
                task.id,
                task.last_run_status.as_str(),
                last_run_json,
                recent_runs_json,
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
        tx.execute("INSERT OR IGNORE INTO webhook_deliveries (id, task_id, received_at_ms, method, content_type, body_bytes, outcome, signature_verified, pending_window, firing_accepted, missing_fields_json, error) VALUES (?1, ?2, ?3, 'POST', NULL, ?4, 'pending', ?5, 1, 0, '[]', NULL)", params![delivery.id, delivery.task_id, delivery.received_at_ms, delivery.body_bytes as i64, bool_to_i64(delivery.signature_verified)]).map_err(db_err)?;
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

    /// Records why a delivery was held back (the semantic filter's verdict or failure, B-06) on
    /// its delivery row, shown by `schedule.delivery_list`.
    pub fn record_webhook_filter_reason(
        &mut self,
        id: &str,
        reason: &str,
    ) -> Result<(), ScheduleError> {
        self.conn
            .execute(
                "UPDATE webhook_deliveries SET error = ?2 WHERE id = ?1",
                params![id, reason],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Moves a pending admission to `posting` before a `post` delivery is written (B-06), in the
    /// same statement that checks `task_id` still exists and is enabled. Returns false when the
    /// admission was not pending (another pass took it) or the task is gone or disabled: a post is
    /// written at most once and never for a deleted task, and a host that stops mid-post finds the
    /// admission in `posting`.
    pub fn begin_webhook_post(
        &mut self,
        id: &str,
        task_id: &str,
        now_ms: i64,
    ) -> Result<bool, ScheduleError> {
        let changed = self
            .conn
            .execute(
                "UPDATE webhook_admissions SET state = 'posting' WHERE delivery_id = ?1 AND state = 'pending' AND EXISTS (SELECT 1 FROM scheduled_tasks WHERE id = ?2 AND enabled = 1 AND (starts_at_ms IS NULL OR starts_at_ms <= ?3) AND (expires_at_ms IS NULL OR expires_at_ms > ?3))",
                params![id, task_id, now_ms],
            )
            .map_err(db_err)?;
        Ok(changed == 1)
    }

    /// The task's webhook routing (B-06); `None` when unset or the task does not exist.
    pub fn webhook_routing(
        &self,
        task_id: &str,
    ) -> Result<Option<super::StoredWebhookRouting>, ScheduleError> {
        let raw: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT webhook_routing_json FROM scheduled_tasks WHERE id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        match raw.flatten() {
            None => Ok(None),
            Some(json) => serde_json::from_str(&json).map(Some).map_err(|_| {
                ScheduleError::Internal(format!(
                    "scheduled task '{task_id}' has an unreadable webhook routing"
                ))
            }),
        }
    }

    /// Replaces the task's webhook routing; `None` or the default routing stores NULL.
    pub fn set_webhook_routing(
        &mut self,
        task_id: &str,
        routing: Option<&super::StoredWebhookRouting>,
    ) -> Result<(), ScheduleError> {
        let json = match routing.filter(|r| !r.is_default()) {
            None => None,
            Some(routing) => Some(serde_json::to_string(routing).map_err(ser_err)?),
        };
        let changed = self
            .conn
            .execute(
                "UPDATE scheduled_tasks SET webhook_routing_json = ?2 WHERE id = ?1",
                params![task_id, json],
            )
            .map_err(db_err)?;
        if changed == 0 {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{task_id}' not found"
            )));
        }
        Ok(())
    }

    /// Inserts (`insert`) or updates `task` and, when `routing` is `Some`, replaces its webhook
    /// routing in the same savepoint: a crash never leaves a task without the routing it was
    /// written with (a `post` task must never start a turn).
    pub fn write_task_with_routing(
        &mut self,
        task: &TaskRecord,
        insert: bool,
        routing: Option<Option<&super::StoredWebhookRouting>>,
    ) -> Result<(), ScheduleError> {
        self.conn
            .execute_batch("SAVEPOINT task_with_routing")
            .map_err(db_err)?;
        let written = if insert {
            self.insert_task(task)
        } else {
            self.update_task(task)
        }
        .and_then(|()| match routing {
            Some(routing) => self.set_webhook_routing(&task.id, routing),
            None => Ok(()),
        });
        match written {
            Ok(()) => self
                .conn
                .execute_batch("RELEASE task_with_routing")
                .map_err(db_err),
            Err(error) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO task_with_routing; RELEASE task_with_routing");
                Err(error)
            }
        }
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

    /// Store the request of a delivery (redacted headers and query, capped body, rendered prompt).
    pub fn record_webhook_request(
        &mut self,
        id: &str,
        request: &WebhookRequestLog,
    ) -> Result<(), ScheduleError> {
        let headers = serde_json::to_string(&request.headers).map_err(ser_err)?;
        self.conn
            .execute(
                "UPDATE webhook_deliveries SET request_query = ?2, request_headers_json = ?3,
                    request_body = ?4, request_body_truncated = ?5, rendered_prompt = ?6
                 WHERE id = ?1",
                params![
                    id,
                    request.query,
                    headers,
                    request.body,
                    bool_to_i64(request.body_truncated),
                    request.rendered_prompt
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Keep delivery `id` of `task_id` as capture mode's sample in one transaction: store its
    /// request, settle it as `captured` (no run) and switch capture off on the task's stored
    /// schedule (re-read here, so an edit made meanwhile is never overwritten).
    pub fn capture_webhook(
        &mut self,
        id: &str,
        task_id: &str,
        request: &WebhookRequestLog,
        missing: &[String],
        content_type: Option<&str>,
        now_ms: i64,
    ) -> Result<(), ScheduleError> {
        let headers = serde_json::to_string(&request.headers).map_err(ser_err)?;
        let missing = serde_json::to_string(missing).map_err(ser_err)?;
        let tx = self.conn.transaction().map_err(db_err)?;
        tx.execute(
            "UPDATE webhook_deliveries SET request_query = ?2, request_headers_json = ?3,
                request_body = ?4, request_body_truncated = ?5, rendered_prompt = ?6,
                missing_fields_json = ?7, content_type = ?8, outcome = 'captured',
                pending_window = 0, firing_accepted = 0
             WHERE id = ?1",
            params![
                id,
                request.query,
                headers,
                request.body,
                bool_to_i64(request.body_truncated),
                request.rendered_prompt,
                missing,
                content_type
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE webhook_admissions SET state = 'captured' WHERE delivery_id = ?1",
            params![id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM webhook_capture_arms WHERE task_id = ?1",
            params![task_id],
        )
        .map_err(db_err)?;
        let stored: Option<String> = tx
            .query_row(
                "SELECT schedule_json FROM scheduled_tasks WHERE id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if let Some(json) = stored {
            let mut schedule: StoredSchedule = serde_json::from_str(&json).map_err(de_err)?;
            if let StoredSchedule::Webhook { capture_mode, .. } = &mut schedule
                && capture_mode.is_some()
            {
                *capture_mode = None;
                tx.execute(
                    "UPDATE scheduled_tasks SET schedule_json = ?2, updated_at_ms = ?3 WHERE id = ?1",
                    params![
                        task_id,
                        serde_json::to_string(&schedule).map_err(ser_err)?,
                        now_ms
                    ],
                )
                .map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(())
    }

    /// Keep the newest settled deliveries of `task_id` (50, plus 20 filtered); pending rows stay.
    pub fn prune_deliveries(&mut self, task_id: &str) -> Result<(), ScheduleError> {
        for (filtered, keep) in [
            (false, WEBHOOK_DELIVERY_RETENTION),
            (true, WEBHOOK_FILTERED_DELIVERY_RETENTION),
        ] {
            self.conn
                .execute(
                    "DELETE FROM webhook_deliveries
                     WHERE task_id = ?1 AND outcome != 'pending' AND (outcome = 'filtered') = ?2
                       AND id NOT IN (
                         SELECT id FROM webhook_deliveries
                         WHERE task_id = ?1 AND outcome != 'pending' AND (outcome = 'filtered') = ?2
                         ORDER BY received_at_ms DESC, id DESC LIMIT ?3)",
                    params![task_id, filtered, keep],
                )
                .map_err(db_err)?;
        }
        Ok(())
    }

    /// One delivery of `task_id` with its stored request.
    pub fn get_delivery(
        &self,
        task_id: &str,
        id: &str,
    ) -> Result<Option<WebhookDeliveryRecord>, ScheduleError> {
        self.conn
            .query_row(
                "SELECT
                    id, task_id, received_at_ms, method, content_type, body_bytes,
                    outcome, signature_verified, pending_window, firing_accepted,
                    missing_fields_json, error, request_query, request_headers_json,
                    request_body, request_body_truncated, rendered_prompt
                 FROM webhook_deliveries WHERE task_id = ?1 AND id = ?2",
                params![task_id, id],
                |r| {
                    let mut record = row_to_delivery_raw(r);
                    if let Ok(record) = record.as_mut() {
                        let body: Option<String> = r.get(14)?;
                        if let Some(body) = body {
                            let headers: Option<String> = r.get(13)?;
                            let truncated: Option<i64> = r.get(15)?;
                            record.request = Some(WebhookRequestLog {
                                query: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                                headers: headers
                                    .and_then(|h| serde_json::from_str(&h).ok())
                                    .unwrap_or_default(),
                                body,
                                body_truncated: truncated.is_some_and(|t| t != 0),
                                rendered_prompt: r.get(16)?,
                            });
                        }
                    }
                    Ok(record)
                },
            )
            .optional()
            .map_err(db_err)?
            .transpose()
    }

    /// Replace a webhook task's URL token.
    pub fn set_webhook_token(
        &mut self,
        id: &str,
        token: &str,
        now_ms: i64,
    ) -> Result<bool, ScheduleError> {
        let changed = self
            .conn
            .execute(
                "UPDATE scheduled_tasks SET webhook_token = ?2, updated_at_ms = ?3
                 WHERE id = ?1 AND webhook_token IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = ?1)",
                params![id, token, now_ms],
            )
            .map_err(db_err)?;
        if changed == 0 {
            transfer_unlocked(&self.conn, id)?;
        }
        if changed > 0 {
            self.record_write();
        }
        Ok(changed > 0)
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
    let gate_script: Option<String> = row.get(25).map_err(db_err)?;
    let gate_timeout_ms_raw: Option<i64> = row.get(26).map_err(db_err)?;
    let gate_timeout_ms = gate_timeout_ms_raw.and_then(|v| u64::try_from(v).ok());
    let expires_at_ms: Option<i64> = row.get(27).map_err(db_err)?;
    let creator_project_id: Option<String> = row.get(28).map_err(db_err)?;
    let starts_at_ms: Option<i64> = row.get(29).map_err(db_err)?;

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
        creator_project_id,
        gate_script,
        gate_timeout_ms,
        timing,
        starts_at_ms,
        expires_at_ms,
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
        request: None,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_due_task(id: &str, due_at_ms: i64) -> TaskRecord {
        TaskRecord {
            id: id.to_owned(),
            project_id: "proj_1".to_owned(),
            title: format!("Task {id}"),
            prompt: "Ping".to_owned(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            next_run_at_ms: Some(due_at_ms),
            last_run_status: LastRunStatus::Never,
            last_run: None,
            recent_runs: Vec::new(),
            last_run_error: None,
            run_count: 0,
            last_run_at_ms: None,
            webhook_token: None,
            webhook_secret_digest: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
            creator_project_id: None,
            gate_script: None,
            gate_timeout_ms: None,
            timing: StoredTiming::default(),
            created_at_ms: due_at_ms - 60_000,
            updated_at_ms: due_at_ms - 60_000,
            starts_at_ms: None,
            expires_at_ms: None,
        }
    }

    #[test]
    fn frozen_hub_routine_keeps_its_due_time() {
        let mut store = ScheduleStore::open_in_memory().unwrap();
        let now = 1_796_153_400_000_i64;
        for id in ["frozen", "local"] {
            store.insert_task(&sample_due_task(id, now)).unwrap();
        }
        let fired = store.claim_due_tasks_if(now, |t| t.id != "frozen").unwrap();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].id, "local");
        assert_eq!(
            store.get_task("frozen").unwrap().unwrap().next_run_at_ms,
            Some(now)
        );
        assert_eq!(store.claim_due_tasks(now).unwrap()[0].id, "frozen");
    }

    #[test]
    fn claim_due_tasks_quarantines_corrupt_rows_without_starving_healthy_due_tasks() {
        let mut store = ScheduleStore::open_in_memory().unwrap();
        let t0 = 1_796_153_400_000_i64;

        store
            .insert_task(&sample_due_task("sched_corrupt_schedule", t0))
            .unwrap();
        store
            .insert_task(&sample_due_task("sched_corrupt_timing", t0 + 100))
            .unwrap();
        store
            .insert_task(&sample_due_task("sched_corrupt_recent", t0 + 200))
            .unwrap();
        store
            .insert_task(&sample_due_task("sched_healthy", t0 + 300))
            .unwrap();

        // Corrupt JSON columns directly in SQLite.
        store
            .conn
            .execute(
                "UPDATE scheduled_tasks SET schedule_json = '{not valid json' WHERE id = 'sched_corrupt_schedule'",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE scheduled_tasks SET timing_json = '{\"bad\":' WHERE id = 'sched_corrupt_timing'",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE scheduled_tasks SET recent_runs_json = '[broken' WHERE id = 'sched_corrupt_recent'",
                [],
            )
            .unwrap();

        let now_ms = t0 + 1_000;
        let claimed = store
            .claim_due_tasks(now_ms)
            .expect("corrupt rows must be quarantined instead of aborting claim_due_tasks");

        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, "sched_healthy");
        assert_eq!(claimed[0].next_run_at_ms, Some(now_ms + 60_000));

        // Corrupt rows must be quarantined so earliest_next_run_ms advances to the healthy task's next run.
        assert_eq!(store.earliest_next_run_ms().unwrap(), Some(now_ms + 60_000));

        for corrupt_id in [
            "sched_corrupt_schedule",
            "sched_corrupt_timing",
            "sched_corrupt_recent",
        ] {
            let (enabled, next_run, status, err): (i64, Option<i64>, String, Option<String>) =
                store
                    .conn
                    .query_row(
                        "SELECT enabled, next_run_at_ms, last_run_status, last_run_error FROM scheduled_tasks WHERE id = ?1",
                        params![corrupt_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .unwrap();
            assert_eq!(enabled, 0, "{corrupt_id} should be disabled");
            assert_eq!(
                next_run, None,
                "{corrupt_id} should have next_run_at_ms = NULL"
            );
            assert_eq!(status, "failed", "{corrupt_id} should record failed status");
            assert!(
                err.as_deref().is_some_and(|e| e.contains("corrupt")),
                "{corrupt_id} should record quarantine error, got {err:?}"
            );
        }
    }

    #[test]
    fn readable_listing_skips_a_corrupt_row_that_fails_the_full_listing() {
        let mut store = ScheduleStore::open_in_memory().unwrap();
        let t0 = 1_796_153_400_000_i64;
        store
            .insert_task(&sample_due_task("sched_corrupt", t0))
            .unwrap();
        store
            .insert_task(&sample_due_task("sched_ok", t0 + 1))
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE scheduled_tasks SET schedule_json = '{not valid json' WHERE id = 'sched_corrupt'",
                [],
            )
            .unwrap();
        assert!(store.list_tasks(None).is_err());
        let ids: Vec<_> = store
            .list_readable_tasks()
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, vec!["sched_ok".to_owned()]);
    }

    #[test]
    fn a_manually_queued_mcp_event_run_is_claimed_once_and_leaves_no_timer() {
        let mut store = ScheduleStore::open_in_memory().unwrap();
        let t0 = 1_796_153_400_000_i64;
        let mut task = sample_due_task("sched_mcp", t0);
        task.schedule = StoredSchedule::McpEvent {
            server: "github".into(),
            event_kind: super::super::StoredMcpEventKind::Notification,
            filter: None,
        };
        task.next_run_at_ms = None;
        store.insert_task(&task).unwrap();
        assert!(store.claim_due_tasks(t0).unwrap().is_empty());
        // What `goat2 schedule run` does.
        assert!(store.schedule_immediate_run("sched_mcp", t0).unwrap());
        let claimed = store.claim_due_tasks(t0 + 1_000).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].next_run_at_ms, None);
        assert_eq!(
            store.get_task("sched_mcp").unwrap().unwrap().next_run_at_ms,
            None
        );
        assert!(store.claim_due_tasks(t0 + 2_000).unwrap().is_empty());
    }

    #[test]
    fn webhook_routing_column_is_added_to_an_older_database() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut store = ScheduleStore::open(dir.path()).unwrap();
            store.insert_task(&sample_due_task("old", 0)).unwrap();
        }
        {
            // A database from before B-06 has no webhook_routing_json column.
            let conn = Connection::open(dir.path().join(SCHEDULED_TASKS_DB_FILE)).unwrap();
            conn.execute_batch("ALTER TABLE scheduled_tasks DROP COLUMN webhook_routing_json;")
                .unwrap();
        }
        let mut store = ScheduleStore::open(dir.path()).unwrap();
        assert_eq!(store.webhook_routing("old").unwrap(), None);
        let routing = super::super::StoredWebhookRouting {
            delivery_mode: super::super::StoredWebhookDeliveryMode::Post,
            ..Default::default()
        };
        store.set_webhook_routing("old", Some(&routing)).unwrap();
        assert_eq!(store.webhook_routing("old").unwrap(), Some(routing));
        store
            .set_webhook_routing("old", Some(&Default::default()))
            .unwrap();
        assert_eq!(
            store.webhook_routing("old").unwrap(),
            None,
            "default stores NULL"
        );
        assert!(matches!(
            store.set_webhook_routing("missing", None),
            Err(ScheduleError::NotFound(_))
        ));
    }

    #[test]
    fn task_and_routing_are_written_together_or_not_at_all() {
        let mut store = ScheduleStore::open_in_memory().unwrap();
        let task = sample_due_task("t1", 0);
        let routing = super::super::StoredWebhookRouting {
            delivery_mode: super::super::StoredWebhookDeliveryMode::Post,
            ..Default::default()
        };
        store
            .write_task_with_routing(&task, true, Some(Some(&routing)))
            .unwrap();
        assert_eq!(store.webhook_routing("t1").unwrap(), Some(routing.clone()));
        // A second insert of the same id fails and leaves the first write intact.
        let err = store.write_task_with_routing(&task, true, Some(None));
        assert!(err.is_err());
        assert_eq!(store.webhook_routing("t1").unwrap(), Some(routing));
        // An update of a missing task changes nothing and reports the failure.
        let missing = sample_due_task("ghost", 0);
        assert!(
            store
                .write_task_with_routing(&missing, false, Some(None))
                .is_err()
        );
        assert!(store.get_task("ghost").unwrap().is_none());
    }

    #[test]
    fn begin_webhook_post_claims_a_pending_admission_once() {
        let mut store = ScheduleStore::open_in_memory().unwrap();
        store.insert_task(&sample_due_task("t1", 0)).unwrap();
        let record = WebhookDeliveryRecord {
            id: "whdel-1".into(),
            task_id: "t1".into(),
            received_at_ms: 0,
            method: "POST".into(),
            content_type: None,
            body_bytes: 2,
            outcome: "pending".into(),
            signature_verified: true,
            pending_window: Some(true),
            firing_accepted: Some(false),
            missing_fields: Vec::new(),
            error: None,
            request: None,
        };
        let (state, _) = store.intake_webhook(&record).unwrap();
        assert_eq!(state, "pending");
        assert!(
            !store
                .begin_webhook_post("whdel-1", "other-task", 1)
                .unwrap()
        );
        assert!(store.begin_webhook_post("whdel-1", "t1", 1).unwrap());
        assert!(!store.begin_webhook_post("whdel-1", "t1", 1).unwrap());
        let (state, _) = store.intake_webhook(&record).unwrap();
        assert_eq!(state, "posting");
        store
            .record_webhook_filter_reason("whdel-1", "semantic filter: no")
            .unwrap();
        let listed = store.list_deliveries("t1", 10).unwrap();
        assert_eq!(listed[0].error.as_deref(), Some("semantic filter: no"));
    }
}
