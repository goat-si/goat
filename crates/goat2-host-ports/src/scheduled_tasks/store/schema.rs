//! Schema DDL, column migrations, and SQLite row decoders for [`super::ScheduleStore`].

use goat2_contracts::{ModelSelection, RuntimeMode};
use rusqlite::{Connection, Row};

use super::super::timing::StoredTiming;
use super::super::{
    LastRunRecord, LastRunStatus, ScheduleError, StoredNotificationPolicy, StoredSchedule,
    TaskRecord, WebhookDeliveryRecord,
};
use super::{bool_to_i64, db_err, de_err, ser_err};

pub(super) const SCHEMA_SQL: &str = "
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
    starts_at_ms INTEGER,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    auto_disabled_at_ms INTEGER,
    last_failure_notice_at_ms INTEGER,
    overrun_policy TEXT,
    coalesced_pending_at_ms INTEGER,
    skipped_overrun_count INTEGER NOT NULL DEFAULT 0,
    last_overrun_skip_json TEXT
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
-- Tasks whose prompt or script is not the owner's, and the threads these began. Kept when the task is deleted.
CREATE TABLE IF NOT EXISTS outside_origins (
    id TEXT PRIMARY KEY NOT NULL
) WITHOUT ROWID;
";

pub(super) const SELECT_TASK_COLUMNS: &str = "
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
pub(super) fn migrate_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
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
    for (column, ty) in [
        ("consecutive_failures", "INTEGER NOT NULL DEFAULT 0"),
        ("auto_disabled_at_ms", "INTEGER"),
        ("last_failure_notice_at_ms", "INTEGER"),
        ("overrun_policy", "TEXT"),
        ("coalesced_pending_at_ms", "INTEGER"),
        ("skipped_overrun_count", "INTEGER NOT NULL DEFAULT 0"),
        ("last_overrun_skip_json", "TEXT"),
    ] {
        if !names.iter().any(|n| n == column) {
            conn.execute_batch(&format!(
                "ALTER TABLE scheduled_tasks ADD COLUMN {column} {ty};"
            ))?;
        }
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

pub(super) fn timing_to_json(timing: &StoredTiming) -> Result<Option<String>, ScheduleError> {
    if *timing == StoredTiming::default() {
        return Ok(None);
    }
    serde_json::to_string(timing).map(Some).map_err(ser_err)
}

pub(super) fn row_to_task_raw(row: &Row<'_>) -> Result<TaskRecord, ScheduleError> {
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

pub(super) fn row_to_delivery_raw(row: &Row<'_>) -> Result<WebhookDeliveryRecord, ScheduleError> {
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

pub(super) struct SerializedTaskFields {
    pub(super) schedule_json: String,
    pub(super) last_run_json: Option<String>,
    pub(super) recent_runs_json: String,
    pub(super) model_json: Option<String>,
    pub(super) timing_json: Option<String>,
}

pub(super) fn serialize_task_fields(
    task: &TaskRecord,
) -> Result<SerializedTaskFields, ScheduleError> {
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
    let timing_json = timing_to_json(&task.timing)?;
    Ok(SerializedTaskFields {
        schedule_json,
        last_run_json,
        recent_runs_json,
        model_json,
        timing_json,
    })
}

pub(super) fn serialize_bool(v: bool) -> i64 {
    bool_to_i64(v)
}
