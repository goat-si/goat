//! The start of a routine (`startsAt`), the counterpart of its end ([super::expiry]): before that time only a manual
//! run starts it.
//!
//! A timer's next run is never put before the start ([super::compute_next_run_from]), and [TaskRecord::live_at] holds back
//! webhooks and events. A webhook endpoint is held until the start, as a paused routine's is, and the ticker then opens it
//! ([ScheduledTaskService::open_started]).

use std::collections::HashMap;

use rusqlite::params;

use super::store::{ScheduleStore, db_err};
use super::{ScheduleError, ScheduledTaskService, TaskRecord};

impl TaskRecord {
    /// Whether the routine's start has come.
    pub fn started_at(&self, now_ms: i64) -> bool {
        self.starts_at_ms.is_none_or(|start| start <= now_ms)
    }
}

/// An RFC 3339 time with an offset, as milliseconds.
pub fn parse_starts_at(raw: &str) -> Result<i64, String> {
    super::expiry::parse_time("startsAt", raw)
}

/// Refuses a start that leaves no time before the end. A run may fall on the start but not on the end.
pub fn check_window(starts_at_ms: Option<i64>, expires_at_ms: Option<i64>) -> Result<(), String> {
    match (starts_at_ms, expires_at_ms) {
        (Some(start), Some(end)) if start >= end => {
            Err("startsAt must be before expiresAt".to_owned())
        }
        _ => Ok(()),
    }
}

/// Why nothing but a manual run starts the routine.
pub const NOT_STARTED: &str = "the scheduled task has not reached its startsAt";

/// Refuses a test event or a replay before the start: like the event it stands for, it would run nothing.
pub(super) fn check_started(task: &TaskRecord, now_ms: i64) -> Result<(), ScheduleError> {
    if task.started_at(now_ms) {
        return Ok(());
    }
    Err(ScheduleError::InvalidRequest(NOT_STARTED.to_owned()))
}

/// Per webhook routine, the start its endpoint was opened for, and whether that worked.
pub type OpenedStarts = HashMap<String, (i64, bool)>;

impl ScheduleStore {
    /// The enabled webhook routines whose start has come, with that start. One held by a transfer waits until the
    /// transfer lets it go.
    fn started_webhooks(&self, now_ms: i64) -> Result<Vec<(String, i64)>, ScheduleError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, starts_at_ms FROM scheduled_tasks
                 WHERE enabled = 1 AND webhook_token IS NOT NULL AND starts_at_ms <= ?1
                   AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = scheduled_tasks.id)",
            )
            .map_err(db_err)?;
        let started = stmt
            .query_map(params![now_ms], |r| Ok((r.get(0)?, r.get(1)?)))
            .and_then(Iterator::collect)
            .map_err(db_err)?;
        Ok(started)
    }
}

impl ScheduledTaskService {
    /// Opens the webhook endpoint of every routine whose start has come, once per start, and returns how many it
    /// opened. One that fails is tried again on the next call.
    pub fn open_started(&self) -> Result<usize, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let started = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .started_webhooks(self.now_ms())?;
        let mut opened = self.opened_starts.lock().unwrap_or_else(|p| p.into_inner());
        let before = std::mem::take(&mut *opened);
        let mut count = 0;
        for (id, start) in started {
            let earlier = before.get(&id).filter(|(at, _)| *at == start);
            let mut open = earlier.is_some_and(|(_, open)| *open);
            if !open {
                match self.sync_webhook_endpoints(std::slice::from_ref(&id), None) {
                    Ok(()) => {
                        open = true;
                        count += 1;
                    }
                    // The ticker asks every few seconds: one warning per start is enough.
                    Err(err) if earlier.is_none() => {
                        tracing::warn!(task_id = %id, %err, "webhook endpoint not opened at the routine's start");
                    }
                    Err(_) => {}
                }
            }
            opened.insert(id, (start, open));
        }
        Ok(count)
    }
}

#[cfg(test)]
#[path = "starts_tests.rs"]
mod tests;
