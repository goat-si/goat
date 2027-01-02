//! SQLite persistence for routine failure streaks, auto-disable owner-notice throttling, and
//! periodic overrun policies (`skip_next_run` vs `coalesce_one`).

use rusqlite::{OptionalExtension, Transaction, params};

use super::super::resilience::{
    DISABLED_OWNER_NOTICE_INTERVAL_MS, FAILURE_STREAK_AUTO_DISABLE_THRESHOLD, OverrunDecision,
    OverrunPolicy, OverrunSkipRecord, RoutineResilience,
};
use super::super::time::format_rfc3339_ms;
use super::super::{ScheduleError, StoredSchedule, TaskRecord};
use super::schema::{SELECT_TASK_COLUMNS, row_to_task_raw};
use super::{ScheduleStore, db_err, de_err, ser_err, transfer_unlocked};

pub(super) const SELECT_RESILIENCE_COLUMNS: &str = "
    consecutive_failures,
    auto_disabled_at_ms,
    last_failure_notice_at_ms,
    overrun_policy,
    coalesced_pending_at_ms,
    skipped_overrun_count,
    last_overrun_skip_json
";

fn decode_resilience_at(
    row: &rusqlite::Row<'_>,
    offset: usize,
) -> Result<RoutineResilience, ScheduleError> {
    let consecutive_raw: i64 = row.get(offset).map_err(db_err)?;
    let auto_disabled_at_ms: Option<i64> = row.get(offset + 1).map_err(db_err)?;
    let last_failure_notice_at_ms: Option<i64> = row.get(offset + 2).map_err(db_err)?;
    let overrun_raw: Option<String> = row.get(offset + 3).map_err(db_err)?;
    let coalesced_pending_at_ms: Option<i64> = row.get(offset + 4).map_err(db_err)?;
    let skipped_raw: i64 = row.get(offset + 5).map_err(db_err)?;
    let last_skip_json: Option<String> = row.get(offset + 6).map_err(db_err)?;

    let overrun_policy = match overrun_raw.as_deref() {
        Some(raw) => OverrunPolicy::parse(raw)?,
        None => OverrunPolicy::SkipNextRun,
    };
    let last_overrun_skip: Option<OverrunSkipRecord> = last_skip_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(de_err)?;

    Ok(RoutineResilience {
        consecutive_failures: u32::try_from(consecutive_raw).unwrap_or(0),
        auto_disabled_at_ms,
        last_failure_notice_at_ms,
        overrun_policy,
        coalesced_pending_at_ms,
        skipped_overrun_count: u64::try_from(skipped_raw).unwrap_or(0),
        last_overrun_skip,
    })
}

pub(super) fn read_resilience_in_tx(
    tx: &Transaction<'_>,
    task_id: &str,
) -> Result<Option<RoutineResilience>, ScheduleError> {
    let sql = format!("SELECT {SELECT_RESILIENCE_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
    tx.query_row(&sql, params![task_id], |r| Ok(decode_resilience_at(r, 0)))
        .optional()
        .map_err(db_err)?
        .transpose()
}

/// Increment a routine's failure streak inside an open settlement transaction and auto-disable
/// when the streak reaches [`FAILURE_STREAK_AUTO_DISABLE_THRESHOLD`].
pub(super) fn apply_failure_in_tx(
    tx: &Transaction<'_>,
    task: &mut TaskRecord,
    now_ms: i64,
) -> Result<(u32, bool), ScheduleError> {
    let current = read_resilience_in_tx(tx, &task.id)?.unwrap_or_default();
    let next_streak = current.consecutive_failures.saturating_add(1);
    let auto_disabled = task.enabled && next_streak >= FAILURE_STREAK_AUTO_DISABLE_THRESHOLD;
    if auto_disabled {
        task.enabled = false;
        task.next_run_at_ms = None;
        tx.execute(
            "UPDATE scheduled_tasks SET
                consecutive_failures = ?2,
                enabled = 0,
                next_run_at_ms = NULL,
                auto_disabled_at_ms = ?3,
                coalesced_pending_at_ms = NULL,
                updated_at_ms = ?3
             WHERE id = ?1",
            params![task.id, i64::from(next_streak), now_ms],
        )
        .map_err(db_err)?;
    } else {
        tx.execute(
            "UPDATE scheduled_tasks SET consecutive_failures = ?2 WHERE id = ?1",
            params![task.id, i64::from(next_streak)],
        )
        .map_err(db_err)?;
    }
    Ok((next_streak, auto_disabled))
}

/// Reset the persisted failure streak and clear disabled-notice metadata on an eligible completion
/// or quiet check.
pub(super) fn reset_failure_streak_in_tx(
    tx: &Transaction<'_>,
    task_id: &str,
) -> Result<(), ScheduleError> {
    tx.execute(
        "UPDATE scheduled_tasks SET
            consecutive_failures = 0,
            auto_disabled_at_ms = NULL,
            last_failure_notice_at_ms = NULL
         WHERE id = ?1",
        params![task_id],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Consume any pending `coalesce_one` catch-up marker after an in-flight run ends.
/// When the routine is still live and periodic, marks it immediately due (`next_run_at_ms = now_ms`).
pub(super) fn promote_coalesced_in_tx(
    tx: &Transaction<'_>,
    task: &mut TaskRecord,
    now_ms: i64,
) -> Result<bool, ScheduleError> {
    let pending: Option<i64> = tx
        .query_row(
            "SELECT coalesced_pending_at_ms FROM scheduled_tasks WHERE id = ?1",
            params![task.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .flatten();
    if pending.is_none() {
        return Ok(false);
    }
    let promote = task.live_at(now_ms) && task.schedule.is_periodic();
    if promote {
        task.next_run_at_ms = Some(now_ms);
        tx.execute(
            "UPDATE scheduled_tasks SET
                coalesced_pending_at_ms = NULL,
                next_run_at_ms = ?2,
                updated_at_ms = ?2
             WHERE id = ?1",
            params![task.id, now_ms],
        )
        .map_err(db_err)?;
    } else {
        tx.execute(
            "UPDATE scheduled_tasks SET coalesced_pending_at_ms = NULL WHERE id = ?1",
            params![task.id],
        )
        .map_err(db_err)?;
    }
    Ok(promote)
}

impl ScheduleStore {
    /// Read the persisted failure-streak and overrun state for `task_id`.
    pub fn resilience_state(
        &self,
        task_id: &str,
    ) -> Result<Option<RoutineResilience>, ScheduleError> {
        let sql = format!("SELECT {SELECT_RESILIENCE_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
        self.conn
            .query_row(&sql, params![task_id], |r| Ok(decode_resilience_at(r, 0)))
            .optional()
            .map_err(db_err)?
            .transpose()
    }

    /// Persist `overrun_policy` inside an existing transaction or savepoint.
    pub(super) fn set_overrun_policy_in_conn(
        &self,
        task_id: &str,
        policy: OverrunPolicy,
        now_ms: i64,
    ) -> Result<(), ScheduleError> {
        let schedule_json: Option<String> = self
            .conn
            .query_row(
                "SELECT schedule_json FROM scheduled_tasks WHERE id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(schedule_json) = schedule_json else {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{task_id}' not found"
            )));
        };
        let schedule: StoredSchedule = serde_json::from_str(&schedule_json).map_err(de_err)?;
        if !schedule.is_periodic() {
            return Err(ScheduleError::InvalidRequest(
                "overrunPolicy applies only to periodic (interval or fixed_time) schedules"
                    .to_owned(),
            ));
        }
        transfer_unlocked(&self.conn, task_id)?;
        let clear_coalesced = matches!(policy, OverrunPolicy::SkipNextRun);
        self.conn
            .execute(
                "UPDATE scheduled_tasks SET
                    overrun_policy = ?2,
                    coalesced_pending_at_ms = CASE WHEN ?3 THEN NULL ELSE coalesced_pending_at_ms END,
                    updated_at_ms = ?4
                 WHERE id = ?1",
                params![task_id, policy.as_str(), clear_coalesced, now_ms],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Persist `overrun_policy` for a periodic routine. Event-triggered routines do not use
    /// periodic overrun policies.
    pub fn set_overrun_policy(
        &mut self,
        task_id: &str,
        policy: OverrunPolicy,
        now_ms: i64,
    ) -> Result<(), ScheduleError> {
        self.conn
            .execute_batch("SAVEPOINT set_overrun_policy")
            .map_err(db_err)?;
        match self.set_overrun_policy_in_conn(task_id, policy, now_ms) {
            Ok(()) => {
                self.conn
                    .execute_batch("RELEASE set_overrun_policy")
                    .map_err(db_err)?;
                self.record_write();
                Ok(())
            }
            Err(err) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO set_overrun_policy; RELEASE set_overrun_policy");
                Err(err)
            }
        }
    }

    /// Promote or clear any pending `coalesce_one` marker once a task is no longer running.
    pub fn promote_coalesced_if_not_running(
        &mut self,
        task_id: &str,
        now_ms: i64,
    ) -> Result<bool, ScheduleError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let sql = format!("SELECT {SELECT_TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1");
        let existing = tx
            .query_row(&sql, params![task_id], |r| Ok(row_to_task_raw(r)))
            .optional()
            .map_err(db_err)?
            .transpose()?;
        let Some(mut task) = existing else {
            return Ok(false);
        };
        if task.last_run_status == super::super::LastRunStatus::Running {
            return Ok(false);
        }
        let promoted = promote_coalesced_in_tx(&tx, &mut task, now_ms)?;
        tx.commit().map_err(db_err)?;
        if promoted {
            self.record_write();
        }
        Ok(promoted)
    }

    /// Apply the persisted periodic `overrun_policy` atomically when a due tick overlaps an
    /// in-flight run. When `!still_dispatching` and SQLite already settled the prior run
    /// (`last_run_status != 'running'`), returns [`OverrunDecision::NotRunning`] so the caller
    /// proceeds with normal dispatch without losing a wake.
    pub fn record_overrun(
        &mut self,
        task_id: &str,
        now_ms: i64,
        scheduled_for_ms: Option<i64>,
        active_firing_id: Option<&str>,
        still_dispatching: bool,
    ) -> Result<OverrunDecision, ScheduleError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let row: Option<(String, Option<String>, Option<i64>, i64)> = tx
            .query_row(
                "SELECT last_run_status, overrun_policy, coalesced_pending_at_ms, skipped_overrun_count
                 FROM scheduled_tasks WHERE id = ?1",
                params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(db_err)?;
        let Some((last_status, policy_raw, pending_at_ms, skipped_raw)) = row else {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{task_id}' not found"
            )));
        };
        if !still_dispatching && last_status != "running" {
            return Ok(OverrunDecision::NotRunning);
        }
        let policy = match policy_raw.as_deref() {
            Some(raw) => OverrunPolicy::parse(raw)?,
            None => OverrunPolicy::SkipNextRun,
        };
        let decision = match policy {
            OverrunPolicy::CoalesceOne if pending_at_ms.is_none() => {
                tx.execute(
                    "UPDATE scheduled_tasks SET
                        coalesced_pending_at_ms = ?2,
                        updated_at_ms = ?2
                     WHERE id = ?1",
                    params![task_id, now_ms],
                )
                .map_err(db_err)?;
                OverrunDecision::Coalesced {
                    pending_at_ms: now_ms,
                }
            }
            OverrunPolicy::SkipNextRun | OverrunPolicy::CoalesceOne => {
                let count = u64::try_from(skipped_raw).unwrap_or(0).saturating_add(1);
                let reason = match policy {
                    OverrunPolicy::SkipNextRun => "in_flight_run_active",
                    OverrunPolicy::CoalesceOne => "coalesce_one_slot_occupied",
                };
                let record = OverrunSkipRecord {
                    skipped_at: format_rfc3339_ms(now_ms),
                    skipped_at_ms: now_ms,
                    scheduled_for_ms,
                    policy,
                    active_firing_id: active_firing_id.map(str::to_owned),
                    reason: reason.to_owned(),
                };
                let record_json = serde_json::to_string(&record).map_err(ser_err)?;
                tx.execute(
                    "UPDATE scheduled_tasks SET
                        skipped_overrun_count = ?2,
                        last_overrun_skip_json = ?3,
                        updated_at_ms = ?4
                     WHERE id = ?1",
                    params![task_id, count as i64, record_json, now_ms],
                )
                .map_err(db_err)?;
                OverrunDecision::Skipped { count, record }
            }
        };
        tx.commit().map_err(db_err)?;
        self.record_write();
        Ok(decision)
    }

    /// Auto-disabled routines that have not yet emitted an owner notice within the last 24 hours.
    pub fn auto_disabled_tasks_needing_notice(
        &self,
        now_ms: i64,
    ) -> Result<Vec<(TaskRecord, RoutineResilience)>, ScheduleError> {
        let cutoff = now_ms.saturating_sub(DISABLED_OWNER_NOTICE_INTERVAL_MS);
        let sql = format!(
            "SELECT {SELECT_TASK_COLUMNS}, {SELECT_RESILIENCE_COLUMNS}
             FROM scheduled_tasks
             WHERE enabled = 0
               AND auto_disabled_at_ms IS NOT NULL
               AND (last_failure_notice_at_ms IS NULL OR last_failure_notice_at_ms <= ?1)
             ORDER BY auto_disabled_at_ms ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![cutoff], |r| {
                let task = row_to_task_raw(r);
                let resilience = decode_resilience_at(r, 30);
                Ok((task, resilience))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (task, resilience) = row.map_err(db_err)?;
            out.push((task?, resilience?));
        }
        Ok(out)
    }

    /// Atomically claim the daily owner-notice slot for an auto-disabled routine. Returns `true`
    /// iff no notice was sent in the last 24 hours and the timestamp was updated to `now_ms`.
    pub fn claim_daily_failure_notice(
        &mut self,
        task_id: &str,
        now_ms: i64,
    ) -> Result<bool, ScheduleError> {
        let cutoff = now_ms.saturating_sub(DISABLED_OWNER_NOTICE_INTERVAL_MS);
        let changed = self
            .conn
            .execute(
                "UPDATE scheduled_tasks
                 SET last_failure_notice_at_ms = ?2, updated_at_ms = ?2
                 WHERE id = ?1
                   AND enabled = 0
                   AND auto_disabled_at_ms IS NOT NULL
                   AND (last_failure_notice_at_ms IS NULL OR last_failure_notice_at_ms <= ?3)",
                params![task_id, now_ms, cutoff],
            )
            .map_err(db_err)?;
        if changed > 0 {
            self.record_write();
        }
        Ok(changed > 0)
    }
}
