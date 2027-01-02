//! Task CRUD, query, and bound-thread lifecycle operations for [`super::ScheduleStore`].

use goat2_contracts::RuntimeMode;
use rusqlite::{OptionalExtension, params};

use super::super::{ScheduleError, TaskRecord};
use super::schema::{SELECT_TASK_COLUMNS, row_to_task_raw, serialize_bool, serialize_task_fields};
use super::{ScheduleStore, db_err, transfer_conflict, transfer_unlocked};

impl ScheduleStore {
    pub fn insert_task(&mut self, task: &TaskRecord) -> Result<(), ScheduleError> {
        self.insert_task_row(task)?;
        self.note_capture_arm(&task.id, false, task)
    }

    /// When capture mode turns on, remember that moment: only requests received from then on
    /// may become the sample (dispatching other requests moves `updated_at_ms`, never this).
    pub(super) fn note_capture_arm(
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
        let fields = serialize_task_fields(task)?;
        let runtime_mode = task.creator_runtime_mode.as_ref().map(RuntimeMode::as_str);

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
                    serialize_bool(task.enabled),
                    task.bound_thread_id,
                    serialize_bool(task.fresh_session),
                    fields.schedule_json,
                    task.notification_policy.as_str(),
                    task.next_run_at_ms,
                    task.last_run_status.as_str(),
                    fields.last_run_json,
                    fields.recent_runs_json,
                    task.last_run_error,
                    task.run_count as i64,
                    task.last_run_at_ms,
                    task.webhook_token,
                    task.webhook_secret_digest,
                    task.webhook_signature_secret_ref,
                    fields.model_json,
                    runtime_mode,
                    task.creator_cwd,
                    task.created_at_ms,
                    task.updated_at_ms,
                    fields.timing_json,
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

    pub(super) fn update_task_row(&mut self, task: &TaskRecord) -> Result<(), ScheduleError> {
        let fields = serialize_task_fields(task)?;
        let runtime_mode = task.creator_runtime_mode.as_ref().map(RuntimeMode::as_str);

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
                    starts_at_ms = ?29,
                    auto_disabled_at_ms = CASE WHEN ?5 != 0 THEN NULL ELSE auto_disabled_at_ms END,
                    last_failure_notice_at_ms = CASE WHEN ?5 != 0 THEN NULL ELSE last_failure_notice_at_ms END,
                    coalesced_pending_at_ms = CASE WHEN ?5 = 0 OR ?30 = 0 THEN NULL ELSE coalesced_pending_at_ms END
                 WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = ?1)",
                params![
                    task.id,
                    task.project_id,
                    task.title,
                    task.prompt,
                    serialize_bool(task.enabled),
                    task.bound_thread_id,
                    serialize_bool(task.fresh_session),
                    fields.schedule_json,
                    task.notification_policy.as_str(),
                    task.next_run_at_ms,
                    task.last_run_status.as_str(),
                    fields.last_run_json,
                    fields.recent_runs_json,
                    task.last_run_error,
                    task.run_count as i64,
                    task.last_run_at_ms,
                    task.webhook_token,
                    task.webhook_secret_digest,
                    task.webhook_signature_secret_ref,
                    fields.model_json,
                    runtime_mode,
                    task.creator_cwd,
                    task.updated_at_ms,
                    fields.timing_json,
                    task.gate_script,
                    task.gate_timeout_ms.and_then(|v| i64::try_from(v).ok()),
                    task.expires_at_ms,
                    task.creator_project_id,
                    task.starts_at_ms,
                    serialize_bool(task.schedule.is_periodic()),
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

    /// Notes whether what this task runs, or what this thread began with, is the owner's or somebody else's.
    pub fn set_outside_origin(&mut self, id: &str, is_outside: bool) -> Result<(), ScheduleError> {
        let sql = match is_outside {
            true => "INSERT OR IGNORE INTO outside_origins (id) VALUES (?1)",
            false => "DELETE FROM outside_origins WHERE id = ?1",
        };
        self.conn.execute(sql, params![id]).map_err(db_err)?;
        Ok(())
    }

    /// A thread that this task begins has the origin of the task, as it was when the run started or is now.
    pub fn pass_on_origin(
        &mut self,
        task_id: &str,
        was_outside: bool,
        thread_id: &str,
    ) -> Result<(), ScheduleError> {
        if was_outside || self.has_outside_origin(task_id)? {
            self.set_outside_origin(thread_id, true)?;
        }
        Ok(())
    }

    /// Whether what this task runs is not the owner's, or what the task that began this thread ran then.
    pub fn has_outside_origin(&self, id: &str) -> Result<bool, ScheduleError> {
        let sql = "SELECT EXISTS (SELECT 1 FROM outside_origins WHERE id = ?1)";
        (self.conn.query_row(sql, params![id], |row| row.get(0))).map_err(db_err)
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
    pub(in crate::scheduled_tasks) fn pause_tasks_by_bound_thread(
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
                "UPDATE scheduled_tasks SET enabled = 0, next_run_at_ms = NULL, coalesced_pending_at_ms = NULL, updated_at_ms = ?2 WHERE id = ?1",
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
}
