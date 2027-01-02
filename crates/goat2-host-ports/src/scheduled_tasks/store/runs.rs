//! Scheduling, claiming, dispatch tracking, and run-settlement persistence for [`super::ScheduleStore`].

use rusqlite::{OptionalExtension, params};

use super::super::resilience::SettlementOutcome;
use super::super::time::format_rfc3339_ms;
use super::super::timing::compute_next_run_for;
use super::super::{LastRunRecord, LastRunStatus, MAX_RECENT_RUNS, ScheduleError, TaskRecord};
use super::resilience::{apply_failure_in_tx, promote_coalesced_in_tx, reset_failure_streak_in_tx};
use super::schema::{SELECT_TASK_COLUMNS, row_to_task_raw};
use super::{
    RunSettlement, ScheduleStore, TimerClaim, catch_up_grace_ms, db_err, effective_schedule,
    ser_err,
};

impl ScheduleStore {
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
    /// turn. Resets the failure streak, promotes any pending coalesced run, and records
    /// `last_run_status = Succeeded`.
    pub fn record_gate_noop(
        &mut self,
        task_id: &str,
        now_ms: i64,
        last_run: LastRunRecord,
    ) -> Result<Option<(TaskRecord, SettlementOutcome)>, ScheduleError> {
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
        reset_failure_streak_in_tx(&tx, &task.id)?;
        let coalesced_promoted = promote_coalesced_in_tx(&tx, &mut task, now_ms)?;
        let outcome = SettlementOutcome {
            consecutive_failures: 0,
            auto_disabled: false,
            coalesced_promoted,
            is_webhook: task.schedule.is_webhook(),
        };
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(Some((task, outcome)))
    }

    /// Record a firing that failed during dispatch admission (before an engine run could start).
    pub fn record_dispatch_failed(
        &mut self,
        task_id: &str,
        now_ms: i64,
        last_run: LastRunRecord,
        error: &str,
    ) -> Result<Option<(TaskRecord, SettlementOutcome)>, ScheduleError> {
        self.record_dispatch_failed_inner(task_id, now_ms, last_run, error, true)
    }

    /// Record a failed firing that is no fault of the routine, such as one that a restart of the host cut off, without altering
    /// the failure streak.
    pub fn record_uncounted_failure(
        &mut self,
        task_id: &str,
        now_ms: i64,
        last_run: LastRunRecord,
        error: &str,
    ) -> Result<Option<TaskRecord>, ScheduleError> {
        Ok(self
            .record_dispatch_failed_inner(task_id, now_ms, last_run, error, false)?
            .map(|(task, _)| task))
    }

    fn record_dispatch_failed_inner(
        &mut self,
        task_id: &str,
        now_ms: i64,
        last_run: LastRunRecord,
        error: &str,
        count_failure: bool,
    ) -> Result<Option<(TaskRecord, SettlementOutcome)>, ScheduleError> {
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
        let (consecutive_failures, auto_disabled) = if count_failure {
            apply_failure_in_tx(&tx, &mut task, now_ms)?
        } else {
            let streak = super::resilience::read_resilience_in_tx(&tx, &task.id)?
                .map_or(0, |r| r.consecutive_failures);
            (streak, false)
        };
        let coalesced_promoted = promote_coalesced_in_tx(&tx, &mut task, now_ms)?;
        let outcome = SettlementOutcome {
            consecutive_failures,
            auto_disabled,
            coalesced_promoted,
            is_webhook: task.schedule.is_webhook(),
        };
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(Some((task, outcome)))
    }

    /// Update a previously dispatched firing once its run completes or fails.
    // discipline-allow: suppression-reason moved unchanged from scheduled_tasks/store.rs during monolith split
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
                counts_as_failure: !succeeded,
            },
        )?;
        Ok(())
    }

    /// Update a previously dispatched firing once its run settles, including a silent
    /// `nothing_to_do` completion.
    pub fn record_run_settled(
        &mut self,
        task_id: &str,
        firing_id: &str,
        run_id: Option<&str>,
        settlement: RunSettlement,
    ) -> Result<SettlementOutcome, ScheduleError> {
        let RunSettlement {
            succeeded,
            nothing_to_do,
            finished_at_ms,
            error,
            notification_suppressed,
            counts_as_failure,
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
            return Ok(SettlementOutcome::default());
        };

        let finished_iso = format_rfc3339_ms(finished_at_ms);
        let run_status = if succeeded { "completed" } else { "failed" };
        let mut matched_running = false;

        if let Some(entry) = task
            .recent_runs
            .iter_mut()
            .find(|r| r.firing_id == firing_id)
        {
            if entry.status == "running" {
                matched_running = true;
            }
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
            if last.status == "running" {
                matched_running = true;
            }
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

        if !matched_running {
            return Ok(SettlementOutcome::default());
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

        let (consecutive_failures, auto_disabled) = if succeeded {
            reset_failure_streak_in_tx(&tx, &task.id)?;
            (0, false)
        } else if counts_as_failure {
            apply_failure_in_tx(&tx, &mut task, finished_at_ms)?
        } else {
            let streak = super::resilience::read_resilience_in_tx(&tx, &task.id)?
                .map_or(0, |r| r.consecutive_failures);
            (streak, false)
        };
        let coalesced_promoted = promote_coalesced_in_tx(&tx, &mut task, finished_at_ms)?;
        let outcome = SettlementOutcome {
            consecutive_failures,
            auto_disabled,
            coalesced_promoted,
            is_webhook: task.schedule.is_webhook(),
        };
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(outcome)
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
            let _ = promote_coalesced_in_tx(&tx, &mut task, now_ms)?;
        }
        // Promote or clear any remaining coalesced catch-up left behind if the host crashed
        // mid-dispatch (e.g. during a gate script or team routine before `running` was stored).
        let stranded_sql = format!(
            "SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE coalesced_pending_at_ms IS NOT NULL"
        );
        let stranded: Vec<TaskRecord> = {
            let mut stmt = tx.prepare(&stranded_sql).map_err(db_err)?;
            let mapped = stmt
                .query_map([], |r| Ok(row_to_task_raw(r)))
                .map_err(db_err)?;
            let mut out = Vec::new();
            for item in mapped {
                out.push(item.map_err(db_err)??);
            }
            out
        };
        for mut task in stranded {
            let _ = promote_coalesced_in_tx(&tx, &mut task, now_ms)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(count)
    }
}
