//! Portable webhook state in `scheduled-tasks.sqlite`.
//!
//! These helpers open the same database as [`super::ScheduleStore`] in their own transactions. The store's connection is
//! private to its implementation module; a second connection also gives a source snapshot a stable WAL read view
//! without holding the scheduler's store lock. A target import is always disabled and has no next run until
//! [`activate_imported_webhook_task`] explicitly enables it.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ModelSelection, RuntimeMode};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::timing::StoredTiming;
use super::{
    LastRunRecord, LastRunStatus, SCHEDULED_TASKS_DB_FILE, ScheduleError, StoredNotificationPolicy,
    StoredSchedule, StoredWebhookRouting, TaskRecord, WebhookDeliveryRecord, WebhookRequestLog,
};

/// Maximum task histories carried by one portable webhook.
pub const MAX_TRANSFER_DELIVERIES: usize = 4096;
/// Maximum admission records carried by one portable webhook.
pub const MAX_TRANSFER_ADMISSIONS: usize = 4096;

#[path = "webhook_transfer_locks.rs"]
mod locks;
use locks::{LOCK_TARGET, take_transfer_lock, transfer_lock_of};
pub use locks::{
    lock_webhook_task_for_export, owner_webhook_writes, release_webhook_task_lock,
    webhook_task_transfer_lock,
};

const SELECT_TASK_COLUMNS: &str = "
    id, project_id, title, prompt, enabled, bound_thread_id, fresh_session, schedule_json,
    notification_policy, next_run_at_ms, last_run_status, last_run_json, recent_runs_json,
    last_run_error, run_count, last_run_at_ms, webhook_token, webhook_secret_digest,
    webhook_signature_secret_ref, creator_model_selection_json, creator_runtime_mode, creator_cwd,
    created_at_ms, updated_at_ms, timing_json, gate_script, gate_timeout_ms, expires_at_ms,
    starts_at_ms
";
/// Every column of a `webhook_deliveries` row, the stored request (inspection, capture, replay) included.
const SELECT_DELIVERY_COLUMNS: &str = "id, task_id, received_at_ms, method, content_type, body_bytes, outcome, \
     signature_verified, pending_window, firing_accepted, missing_fields_json, error, request_query, \
     request_headers_json, request_body, request_body_truncated, rendered_prompt";

/// One row of `webhook_admissions`. Delivery bodies are never part of this record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookAdmissionTransfer {
    pub delivery_id: String,
    pub task_id: String,
    pub state: String,
    pub target_thread_id: Option<String>,
    pub error: Option<String>,
}

/// The three scheduled-task tables belonging to one webhook, read in one SQLite transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookTaskSnapshot {
    #[serde(with = "task_wire")]
    pub task: TaskRecord,
    pub admissions: Vec<WebhookAdmissionTransfer>,
    #[serde(with = "delivery_vec_wire")]
    pub deliveries: Vec<WebhookDeliveryRecord>,
    /// When capture mode was armed (`webhook_capture_arms`): only requests received from then on are captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_armed_at_ms: Option<i64>,
    /// The routing stored beside the task row (B-06, `webhook_routing_json`): semantic filter and delivery mode.
    /// `None` is the default (no semantic filter, `run`). Without it a post-only or filtered routine would start
    /// the model turns its owner turned off once it lands on the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<StoredWebhookRouting>,
    /// The request id of the signing-secret rotation last applied to the routine (`webhook_secret_rotations`,
    /// W2-B09), so a retry of that request on the target is answered as already applied instead of rotating again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_secret_rotation: Option<String>,
}

impl WebhookTaskSnapshot {
    /// Fail closed on non-webhook tasks, oversized histories, duplicate rows, or rows of another task.
    pub fn validate(&self) -> Result<(), ScheduleError> {
        if !self.task.schedule.is_webhook() {
            return Err(ScheduleError::InvalidRequest(
                "portable transfer requires a webhook task".into(),
            ));
        }
        if self.deliveries.len() > MAX_TRANSFER_DELIVERIES
            || self.admissions.len() > MAX_TRANSFER_ADMISSIONS
        {
            return Err(ScheduleError::InvalidRequest(
                "portable webhook history is too large".into(),
            ));
        }
        let mut delivery_ids = BTreeSet::new();
        for row in &self.deliveries {
            if row.task_id != self.task.id || !delivery_ids.insert(row.id.as_str()) {
                return Err(ScheduleError::InvalidRequest(
                    "invalid portable webhook delivery history".into(),
                ));
            }
        }
        // Routing is stored normalized and never as the default (that is NULL); anything else fails closed.
        if let Some(routing) = &self.routing {
            let normalized = routing
                .clone()
                .validate_and_normalize(self.task.bound_thread_id.as_deref())
                .map_err(ScheduleError::InvalidRequest)?;
            if routing.is_default() || &normalized != routing {
                return Err(ScheduleError::InvalidRequest(
                    "invalid portable webhook routing".into(),
                ));
            }
        }
        if self.applied_secret_rotation.as_deref().is_some_and(|id| {
            id.is_empty() || id.len() > 256 || !id.bytes().all(|b| (0x21..=0x7e).contains(&b))
        }) {
            return Err(ScheduleError::InvalidRequest(
                "invalid portable webhook rotation record".into(),
            ));
        }
        let mut admission_ids = BTreeSet::new();
        for row in &self.admissions {
            if row.task_id != self.task.id || !admission_ids.insert(row.delivery_id.as_str()) {
                return Err(ScheduleError::InvalidRequest(
                    "invalid portable webhook admission history".into(),
                ));
            }
        }
        Ok(())
    }
}

fn db_err(error: rusqlite::Error) -> ScheduleError {
    ScheduleError::Internal(format!("scheduled task transfer database error: {error}"))
}

fn de_err(error: serde_json::Error) -> ScheduleError {
    ScheduleError::Internal(format!("scheduled task transfer data error: {error}"))
}

fn open(data_dir: &Path) -> Result<Connection, ScheduleError> {
    let conn = Connection::open_with_flags(
        data_dir.join(SCHEDULED_TASKS_DB_FILE),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(db_err)?;
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(db_err)?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
        .map_err(db_err)?;
    Ok(conn)
}

/// Read a webhook's `TaskRecord`, admissions and deliveries from one deferred read transaction.
pub fn snapshot_webhook_task(
    data_dir: &Path,
    task_id: &str,
) -> Result<Option<WebhookTaskSnapshot>, ScheduleError> {
    let mut conn = open(data_dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(db_err)?;
    let task = read_task(&tx, task_id)?;
    let Some(task) = task else {
        return Ok(None);
    };
    if !task.schedule.is_webhook() {
        return Err(ScheduleError::InvalidRequest(
            "portable transfer requires a webhook task".into(),
        ));
    }
    let admissions = {
        let mut stmt = tx
            .prepare(
                "SELECT delivery_id, task_id, state, target_thread_id, error \
                 FROM webhook_admissions WHERE task_id = ?1 ORDER BY delivery_id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![task_id], |row| {
                Ok(WebhookAdmissionTransfer {
                    delivery_id: row.get(0)?,
                    task_id: row.get(1)?,
                    state: row.get(2)?,
                    target_thread_id: row.get(3)?,
                    error: row.get(4)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };
    let deliveries = {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT {SELECT_DELIVERY_COLUMNS} \
                 FROM webhook_deliveries WHERE task_id = ?1 ORDER BY received_at_ms, id"
            ))
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![task_id], |row| Ok(row_to_delivery(row)))
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)??);
        }
        out
    };
    let capture_armed_at_ms: Option<i64> = tx
        .query_row(
            "SELECT armed_at_ms FROM webhook_capture_arms WHERE task_id = ?1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_err)?;
    let routing = read_routing(&tx, task_id)?;
    let applied_secret_rotation = read_applied_rotation(&tx, task_id)?;
    tx.commit().map_err(db_err)?;
    let snapshot = WebhookTaskSnapshot {
        task,
        admissions,
        deliveries,
        capture_armed_at_ms,
        routing,
        applied_secret_rotation,
    };
    snapshot.validate()?;
    Ok(Some(snapshot))
}

/// Import a snapshot in one transaction with `enabled = false` and `next_run_at_ms = NULL`, held by
/// `transfer_id` (owner writes, enabling included, are refused until [`activate_imported_webhook_task`]).
///
/// An existing task is refused. The sole exception is an identical inert import, which makes a retry after a
/// committed task transaction but a lost journal write safe. Existing history rows must likewise be identical.
pub fn import_webhook_task(
    data_dir: &Path,
    snapshot: &WebhookTaskSnapshot,
    transfer_id: &str,
) -> Result<(), ScheduleError> {
    snapshot.validate()?;
    if snapshot.task.gate_script.is_some() {
        return Err(ScheduleError::PermissionDenied(
            "gate-script tasks are machine-local".into(),
        ));
    }
    let mut imported_task = snapshot.task.clone();
    imported_task.enabled = false;
    imported_task.next_run_at_ms = None;
    let mut conn = open(data_dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_err)?;
    if let Some(existing) = read_task(&tx, &snapshot.task.id)? {
        if existing != imported_task
            || read_routing(&tx, &snapshot.task.id)? != snapshot.routing
            || read_applied_rotation(&tx, &snapshot.task.id)? != snapshot.applied_secret_rotation
        {
            return Err(ScheduleError::Conflict(
                "webhook task id already exists on the target".into(),
            ));
        }
    } else {
        insert_task(&tx, &imported_task)?;
        // The routing is written in the import transaction, so the task never exists here without it.
        let routing_json = snapshot
            .routing
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(de_err)?;
        tx.execute(
            "UPDATE scheduled_tasks SET webhook_routing_json = ?2 WHERE id = ?1",
            params![snapshot.task.id, routing_json],
        )
        .map_err(db_err)?;
        if let Some(request_id) = &snapshot.applied_secret_rotation {
            tx.execute(
                "INSERT INTO webhook_secret_rotations (task_id, request_id) VALUES (?1, ?2)",
                params![snapshot.task.id, request_id],
            )
            .map_err(db_err)?;
        }
    }
    take_transfer_lock(&tx, &snapshot.task.id, transfer_id, LOCK_TARGET)?;
    for row in &snapshot.deliveries {
        if let Some(existing) = read_delivery(&tx, &row.id)? {
            if &existing != row {
                return Err(ScheduleError::Conflict(
                    "webhook delivery id already exists on the target".into(),
                ));
            }
        } else {
            insert_delivery(&tx, row)?;
        }
    }
    for row in &snapshot.admissions {
        let existing = tx
            .query_row(
                "SELECT delivery_id, task_id, state, target_thread_id, error \
                 FROM webhook_admissions WHERE delivery_id = ?1",
                params![row.delivery_id],
                |r| {
                    Ok(WebhookAdmissionTransfer {
                        delivery_id: r.get(0)?,
                        task_id: r.get(1)?,
                        state: r.get(2)?,
                        target_thread_id: r.get(3)?,
                        error: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)?;
        if let Some(existing) = existing {
            if &existing != row {
                return Err(ScheduleError::Conflict(
                    "webhook admission id already exists on the target".into(),
                ));
            }
        } else {
            tx.execute(
                "INSERT INTO webhook_admissions \
                 (delivery_id, task_id, state, target_thread_id, error) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    row.delivery_id,
                    row.task_id,
                    row.state,
                    row.target_thread_id,
                    row.error
                ],
            )
            .map_err(db_err)?;
        }
    }
    // Capture mode's arm time travels with the task, so capture keeps ignoring requests from before it.
    if let Some(armed_at_ms) = snapshot.capture_armed_at_ms {
        tx.execute(
            "INSERT OR REPLACE INTO webhook_capture_arms (task_id, armed_at_ms) VALUES (?1, ?2)",
            params![snapshot.task.id, armed_at_ms],
        )
        .map_err(db_err)?;
    }
    tx.commit().map_err(db_err)
}

/// Enable an imported webhook task before its gateway outbox rows become visible to the consumer. The transfer keeps
/// the task until promotion has finished: the caller then hands it to its owner with [`release_webhook_task_lock`].
/// Idempotent: once the lock is gone the task is the owner's, and a replay leaves it as the owner set it.
pub fn activate_imported_webhook_task(
    data_dir: &Path,
    task_id: &str,
    transfer_id: &str,
) -> Result<(), ScheduleError> {
    let mut conn = open(data_dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_err)?;
    if read_task(&tx, task_id)?.is_none() {
        return Err(ScheduleError::NotFound(
            "imported webhook task not found".into(),
        ));
    }
    match transfer_lock_of(&tx, task_id)? {
        None => return Ok(()),
        Some((holder, role)) if holder == transfer_id && role == LOCK_TARGET => {}
        Some(_) => {
            return Err(ScheduleError::Conflict(
                "another transfer holds this webhook task".into(),
            ));
        }
    }
    tx.execute(
        "UPDATE scheduled_tasks SET enabled = 1, next_run_at_ms = NULL \
         WHERE id = ?1 AND json_extract(schedule_json, '$.type') = 'webhook'",
        params![task_id],
    )
    .map_err(db_err)?;
    tx.commit().map_err(db_err)
}

/// Roll back only the task generation imported by this transfer. Admissions are explicit because that legacy table
/// has no foreign key; deliveries cascade with the task. A newly recreated task id with another creation time stays.
pub fn rollback_imported_webhook_task(
    data_dir: &Path,
    task_id: &str,
    imported_created_at_ms: i64,
    transfer_id: &str,
) -> Result<(), ScheduleError> {
    delete_task_generation(data_dir, task_id, imported_created_at_ms, transfer_id)
}

/// Retire the source task after the target has durably activated. Idempotent and generation-checked.
pub fn retire_transferred_webhook_task(
    data_dir: &Path,
    task_id: &str,
    imported_created_at_ms: i64,
    transfer_id: &str,
) -> Result<(), ScheduleError> {
    delete_task_generation(data_dir, task_id, imported_created_at_ms, transfer_id)
}

/// Delete one task generation held by `transfer_id` and drop that lock, in one transaction. A task this transfer
/// does not hold (a newer import by another transfer, or the owner's) is never touched, so a stale replay is a
/// no-op.
fn delete_task_generation(
    data_dir: &Path,
    task_id: &str,
    created_at_ms: i64,
    transfer_id: &str,
) -> Result<(), ScheduleError> {
    let mut conn = open(data_dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_err)?;
    let held: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM webhook_transfer_locks WHERE task_id = ?1 AND transfer_id = ?2)",
            params![task_id, transfer_id],
            |row| row.get(0),
        )
        .map_err(db_err)?;
    if !held {
        return Ok(());
    }
    let generation: Option<i64> = tx
        .query_row(
            "SELECT created_at_ms FROM scheduled_tasks WHERE id = ?1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_err)?;
    match generation {
        // Another generation under this transfer's lock: neither is touched.
        Some(created) if created != created_at_ms => return Ok(()),
        Some(_) => {
            for sql in [
                "DELETE FROM webhook_admissions WHERE task_id = ?1",
                "DELETE FROM webhook_capture_arms WHERE task_id = ?1",
                "DELETE FROM scheduled_tasks WHERE id = ?1",
            ] {
                tx.execute(sql, params![task_id]).map_err(db_err)?;
            }
        }
        None => {}
    }
    tx.execute(
        "DELETE FROM webhook_transfer_locks WHERE task_id = ?1 AND transfer_id = ?2",
        params![task_id, transfer_id],
    )
    .map_err(db_err)?;
    tx.commit().map_err(db_err)
}

/// The request id of the signing-secret rotation last applied to a task (`webhook_secret_rotations`).
fn read_applied_rotation(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<String>, ScheduleError> {
    conn.query_row(
        "SELECT request_id FROM webhook_secret_rotations WHERE task_id = ?1",
        params![task_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_err)
}

/// A task's stored routing (`webhook_routing_json`); unreadable JSON fails closed.
fn read_routing(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<StoredWebhookRouting>, ScheduleError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT webhook_routing_json FROM scheduled_tasks WHERE id = ?1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_err)?
        .flatten();
    raw.map(|json| {
        serde_json::from_str(&json).map_err(|_| {
            ScheduleError::Internal(format!(
                "scheduled task '{task_id}' has an unreadable webhook routing"
            ))
        })
    })
    .transpose()
}

fn read_task(conn: &Connection, id: &str) -> Result<Option<TaskRecord>, ScheduleError> {
    conn.query_row(
        &format!("SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1"),
        params![id],
        |row| Ok(row_to_task(row)),
    )
    .optional()
    .map_err(db_err)?
    .transpose()
}

fn read_delivery(
    conn: &Connection,
    id: &str,
) -> Result<Option<WebhookDeliveryRecord>, ScheduleError> {
    conn.query_row(
        &format!("SELECT {SELECT_DELIVERY_COLUMNS} FROM webhook_deliveries WHERE id = ?1"),
        params![id],
        |row| Ok(row_to_delivery(row)),
    )
    .optional()
    .map_err(db_err)?
    .transpose()
}

fn insert_task(tx: &Transaction<'_>, task: &TaskRecord) -> Result<(), ScheduleError> {
    let schedule_json = serde_json::to_string(&task.schedule).map_err(de_err)?;
    let last_run_json = task
        .last_run
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(de_err)?;
    let recent_runs_json = serde_json::to_string(&task.recent_runs).map_err(de_err)?;
    let model_json = task
        .creator_model_selection
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(de_err)?;
    let runtime_mode = task.creator_runtime_mode.as_ref().map(RuntimeMode::as_str);
    let timing_json = (task.timing != StoredTiming::default())
        .then(|| serde_json::to_string(&task.timing))
        .transpose()
        .map_err(de_err)?;
    tx.execute(
        "INSERT INTO scheduled_tasks ( \
            id, project_id, title, prompt, enabled, bound_thread_id, fresh_session, schedule_json, \
            notification_policy, next_run_at_ms, last_run_status, last_run_json, recent_runs_json, \
            last_run_error, run_count, last_run_at_ms, webhook_token, webhook_secret_digest, \
            webhook_signature_secret_ref, creator_model_selection_json, creator_runtime_mode, creator_cwd, \
            created_at_ms, updated_at_ms, timing_json, gate_script, gate_timeout_ms, expires_at_ms, \
            starts_at_ms \
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
                   ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)",
        params![
            task.id,
            task.project_id,
            task.title,
            task.prompt,
            i64::from(task.enabled),
            task.bound_thread_id,
            i64::from(task.fresh_session),
            schedule_json,
            task.notification_policy.as_str(),
            task.next_run_at_ms,
            task.last_run_status.as_str(),
            last_run_json,
            recent_runs_json,
            task.last_run_error,
            i64::try_from(task.run_count).map_err(|_| ScheduleError::InvalidRequest("run count overflow".into()))?,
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
            task.gate_timeout_ms.and_then(|value| i64::try_from(value).ok()),
            task.expires_at_ms,
            task.starts_at_ms,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn insert_delivery(tx: &Transaction<'_>, row: &WebhookDeliveryRecord) -> Result<(), ScheduleError> {
    let request = row.request.as_ref();
    let request_headers = request
        .map(|r| serde_json::to_string(&r.headers))
        .transpose()
        .map_err(de_err)?;
    tx.execute(
        "INSERT INTO webhook_deliveries (id, task_id, received_at_ms, method, content_type, body_bytes, \
         outcome, signature_verified, pending_window, firing_accepted, missing_fields_json, error, \
         request_query, request_headers_json, request_body, request_body_truncated, rendered_prompt) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            row.id,
            row.task_id,
            row.received_at_ms,
            row.method,
            row.content_type,
            i64::try_from(row.body_bytes).map_err(|_| ScheduleError::InvalidRequest("body size overflow".into()))?,
            row.outcome,
            i64::from(row.signature_verified),
            row.pending_window.map(i64::from),
            row.firing_accepted.map(i64::from),
            serde_json::to_string(&row.missing_fields).map_err(de_err)?,
            row.error,
            request.map(|r| r.query.clone()),
            request_headers,
            request.map(|r| r.body.clone()),
            request.map(|r| i64::from(r.body_truncated)),
            request.and_then(|r| r.rendered_prompt.clone()),
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn row_to_task(row: &Row<'_>) -> Result<TaskRecord, ScheduleError> {
    let schedule_json: String = row.get(7).map_err(db_err)?;
    let notification_raw: String = row.get(8).map_err(db_err)?;
    let status_raw: String = row.get(10).map_err(db_err)?;
    let last_json: Option<String> = row.get(11).map_err(db_err)?;
    let recent_json: String = row.get(12).map_err(db_err)?;
    let model_json: Option<String> = row.get(19).map_err(db_err)?;
    let runtime_raw: Option<String> = row.get(20).map_err(db_err)?;
    let timing_json: Option<String> = row.get(24).map_err(db_err)?;
    let run_count: i64 = row.get(14).map_err(db_err)?;
    let gate_timeout: Option<i64> = row.get(26).map_err(db_err)?;
    Ok(TaskRecord {
        id: row.get(0).map_err(db_err)?,
        project_id: row.get(1).map_err(db_err)?,
        title: row.get(2).map_err(db_err)?,
        prompt: row.get(3).map_err(db_err)?,
        enabled: row.get::<_, i64>(4).map_err(db_err)? != 0,
        bound_thread_id: row.get(5).map_err(db_err)?,
        fresh_session: row.get::<_, i64>(6).map_err(db_err)? != 0,
        schedule: serde_json::from_str(&schedule_json).map_err(de_err)?,
        notification_policy: StoredNotificationPolicy::parse(&notification_raw)?,
        next_run_at_ms: row.get(9).map_err(db_err)?,
        last_run_status: LastRunStatus::parse(&status_raw)?,
        last_run: last_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(de_err)?,
        recent_runs: serde_json::from_str(&recent_json).map_err(de_err)?,
        last_run_error: row.get(13).map_err(db_err)?,
        run_count: u64::try_from(run_count).unwrap_or(0),
        last_run_at_ms: row.get(15).map_err(db_err)?,
        webhook_token: row.get(16).map_err(db_err)?,
        webhook_secret_digest: row.get(17).map_err(db_err)?,
        webhook_signature_secret_ref: row.get(18).map_err(db_err)?,
        creator_model_selection: model_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(de_err)?,
        creator_runtime_mode: runtime_raw
            .map(|raw| serde_json::from_value(serde_json::Value::String(raw)))
            .transpose()
            .map_err(de_err)?,
        creator_cwd: row.get(21).map_err(db_err)?,
        creator_project_id: None,
        created_at_ms: row.get(22).map_err(db_err)?,
        updated_at_ms: row.get(23).map_err(db_err)?,
        timing: timing_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(de_err)?
            .unwrap_or_default(),
        gate_script: row.get(25).map_err(db_err)?,
        gate_timeout_ms: gate_timeout.and_then(|value| u64::try_from(value).ok()),
        expires_at_ms: row.get(27).map_err(db_err)?,
        starts_at_ms: row.get(28).map_err(db_err)?,
    })
}

fn row_to_delivery(row: &Row<'_>) -> Result<WebhookDeliveryRecord, ScheduleError> {
    let missing_json: String = row.get(10).map_err(db_err)?;
    let body_bytes: i64 = row.get(5).map_err(db_err)?;
    // The stored request, read as `ScheduleStore::get_delivery` reads it: present when a body was stored.
    let request_body: Option<String> = row.get(14).map_err(db_err)?;
    let request = match request_body {
        None => None,
        Some(body) => {
            let headers: Option<String> = row.get(13).map_err(db_err)?;
            let truncated: Option<i64> = row.get(15).map_err(db_err)?;
            Some(WebhookRequestLog {
                query: row
                    .get::<_, Option<String>>(12)
                    .map_err(db_err)?
                    .unwrap_or_default(),
                headers: headers
                    .and_then(|h| serde_json::from_str(&h).ok())
                    .unwrap_or_default(),
                body,
                body_truncated: truncated.is_some_and(|t| t != 0),
                rendered_prompt: row.get(16).map_err(db_err)?,
            })
        }
    };
    Ok(WebhookDeliveryRecord {
        id: row.get(0).map_err(db_err)?,
        task_id: row.get(1).map_err(db_err)?,
        received_at_ms: row.get(2).map_err(db_err)?,
        method: row.get(3).map_err(db_err)?,
        content_type: row.get(4).map_err(db_err)?,
        body_bytes: u64::try_from(body_bytes)
            .map_err(|_| ScheduleError::Internal("negative webhook body size".into()))?,
        outcome: row.get(6).map_err(db_err)?,
        signature_verified: row.get::<_, i64>(7).map_err(db_err)? != 0,
        pending_window: row
            .get::<_, Option<i64>>(8)
            .map_err(db_err)?
            .map(|v| v != 0),
        firing_accepted: row
            .get::<_, Option<i64>>(9)
            .map_err(db_err)?
            .map(|v| v != 0),
        missing_fields: serde_json::from_str(&missing_json).map_err(de_err)?,
        error: row.get(11).map_err(db_err)?,
        request,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskRecordWire {
    id: String,
    project_id: String,
    title: String,
    prompt: String,
    enabled: bool,
    bound_thread_id: Option<String>,
    fresh_session: bool,
    schedule: StoredSchedule,
    notification_policy: StoredNotificationPolicy,
    next_run_at_ms: Option<i64>,
    last_run_status: LastRunStatus,
    last_run: Option<LastRunRecord>,
    recent_runs: Vec<LastRunRecord>,
    last_run_error: Option<String>,
    run_count: u64,
    last_run_at_ms: Option<i64>,
    webhook_token: Option<String>,
    webhook_secret_digest: Option<String>,
    /// A non-secret external reference is preserved; the secret itself is only in the sealed gateway part.
    webhook_signature_secret_ref: Option<String>,
    creator_model_selection: Option<ModelSelection>,
    creator_runtime_mode: Option<RuntimeMode>,
    creator_cwd: Option<String>,
    gate_script: Option<String>,
    gate_timeout_ms: Option<u64>,
    timing: StoredTiming,
    /// Absent without a start, so an older machine refuses only a routine that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    starts_at_ms: Option<i64>,
    /// Absent without an end, so an older machine refuses only a routine that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl From<&TaskRecord> for TaskRecordWire {
    fn from(task: &TaskRecord) -> Self {
        Self {
            id: task.id.clone(),
            project_id: task.project_id.clone(),
            title: task.title.clone(),
            prompt: task.prompt.clone(),
            enabled: task.enabled,
            bound_thread_id: task.bound_thread_id.clone(),
            fresh_session: task.fresh_session,
            schedule: task.schedule.clone(),
            notification_policy: task.notification_policy,
            next_run_at_ms: task.next_run_at_ms,
            last_run_status: task.last_run_status,
            last_run: task.last_run.clone(),
            recent_runs: task.recent_runs.clone(),
            last_run_error: task.last_run_error.clone(),
            run_count: task.run_count,
            last_run_at_ms: task.last_run_at_ms,
            webhook_token: task.webhook_token.clone(),
            webhook_secret_digest: task.webhook_secret_digest.clone(),
            webhook_signature_secret_ref: task.webhook_signature_secret_ref.clone(),
            creator_model_selection: task.creator_model_selection.clone(),
            creator_runtime_mode: task.creator_runtime_mode.clone(),
            creator_cwd: task.creator_cwd.clone(),
            gate_script: task.gate_script.clone(),
            gate_timeout_ms: task.gate_timeout_ms,
            timing: task.timing.clone(),
            starts_at_ms: task.starts_at_ms,
            expires_at_ms: task.expires_at_ms,
            created_at_ms: task.created_at_ms,
            updated_at_ms: task.updated_at_ms,
        }
    }
}

impl From<TaskRecordWire> for TaskRecord {
    fn from(task: TaskRecordWire) -> Self {
        Self {
            id: task.id,
            project_id: task.project_id,
            title: task.title,
            prompt: task.prompt,
            enabled: task.enabled,
            bound_thread_id: task.bound_thread_id,
            fresh_session: task.fresh_session,
            schedule: task.schedule,
            notification_policy: task.notification_policy,
            next_run_at_ms: task.next_run_at_ms,
            last_run_status: task.last_run_status,
            last_run: task.last_run,
            recent_runs: task.recent_runs,
            last_run_error: task.last_run_error,
            run_count: task.run_count,
            last_run_at_ms: task.last_run_at_ms,
            webhook_token: task.webhook_token,
            webhook_secret_digest: task.webhook_secret_digest,
            webhook_signature_secret_ref: task.webhook_signature_secret_ref,
            creator_model_selection: task.creator_model_selection,
            creator_runtime_mode: task.creator_runtime_mode,
            creator_cwd: task.creator_cwd,
            // Not carried: it names a project of the machine the task was made on, and an older
            // machine refuses a field it does not know.
            creator_project_id: None,
            gate_script: task.gate_script,
            gate_timeout_ms: task.gate_timeout_ms,
            timing: task.timing,
            starts_at_ms: task.starts_at_ms,
            expires_at_ms: task.expires_at_ms,
            created_at_ms: task.created_at_ms,
            updated_at_ms: task.updated_at_ms,
        }
    }
}

mod task_wire {
    use super::*;
    pub fn serialize<S: Serializer>(task: &TaskRecord, serializer: S) -> Result<S::Ok, S::Error> {
        TaskRecordWire::from(task).serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<TaskRecord, D::Error> {
        Ok(TaskRecordWire::deserialize(deserializer)?.into())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeliveryWire {
    id: String,
    task_id: String,
    received_at_ms: i64,
    method: String,
    content_type: Option<String>,
    body_bytes: u64,
    outcome: String,
    signature_verified: bool,
    pending_window: Option<bool>,
    firing_accepted: Option<bool>,
    missing_fields: Vec<String>,
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<RequestLogWire>,
}

/// A delivery's stored request on the wire (headers were already redacted when it was stored).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestLogWire {
    query: String,
    headers: std::collections::BTreeMap<String, String>,
    body: String,
    body_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rendered_prompt: Option<String>,
}

impl From<&WebhookDeliveryRecord> for DeliveryWire {
    fn from(row: &WebhookDeliveryRecord) -> Self {
        Self {
            id: row.id.clone(),
            task_id: row.task_id.clone(),
            received_at_ms: row.received_at_ms,
            method: row.method.clone(),
            content_type: row.content_type.clone(),
            body_bytes: row.body_bytes,
            outcome: row.outcome.clone(),
            signature_verified: row.signature_verified,
            pending_window: row.pending_window,
            firing_accepted: row.firing_accepted,
            missing_fields: row.missing_fields.clone(),
            error: row.error.clone(),
            request: row.request.as_ref().map(|r| RequestLogWire {
                query: r.query.clone(),
                headers: r.headers.clone(),
                body: r.body.clone(),
                body_truncated: r.body_truncated,
                rendered_prompt: r.rendered_prompt.clone(),
            }),
        }
    }
}

impl From<DeliveryWire> for WebhookDeliveryRecord {
    fn from(row: DeliveryWire) -> Self {
        Self {
            id: row.id,
            task_id: row.task_id,
            received_at_ms: row.received_at_ms,
            method: row.method,
            content_type: row.content_type,
            body_bytes: row.body_bytes,
            outcome: row.outcome,
            signature_verified: row.signature_verified,
            pending_window: row.pending_window,
            firing_accepted: row.firing_accepted,
            missing_fields: row.missing_fields,
            error: row.error,
            request: row.request.map(|r| WebhookRequestLog {
                query: r.query,
                headers: r.headers,
                body: r.body,
                body_truncated: r.body_truncated,
                rendered_prompt: r.rendered_prompt,
            }),
        }
    }
}

mod delivery_vec_wire {
    use super::*;
    pub fn serialize<S: Serializer>(
        rows: &[WebhookDeliveryRecord],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        rows.iter()
            .map(DeliveryWire::from)
            .collect::<Vec<_>>()
            .serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<WebhookDeliveryRecord>, D::Error> {
        Ok(Vec::<DeliveryWire>::deserialize(deserializer)?
            .into_iter()
            .map(Into::into)
            .collect())
    }
}

#[cfg(test)]
#[path = "webhook_transfer_tests.rs"]
mod tests;
