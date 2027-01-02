//! The end of a routine (`expiresAt`): from that time on it does not start again, whatever triggers it.
//!
//! [TaskRecord::live_at] is asked at every start, so nothing starts between the end and the ticker's next pass.
//! The ticker then turns the routine off ([ScheduledTaskService::expire_due]), which also holds its webhook
//! endpoint. An expired routine stays listed. It runs again once it has a later end, or none, and is turned on.

use rusqlite::params;

use super::store::ScheduleStore;
use super::{ScheduleError, ScheduledTaskService, TaskRecord};

/// Why a start was refused.
pub const EXPIRED: &str = "the scheduled task has reached its expiresAt";

impl TaskRecord {
    /// Whether the routine's end has come.
    pub fn expired_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms.is_some_and(|end| end <= now_ms)
    }

    /// Whether the routine may start by itself: turned on, past its start and not past its end.
    pub fn live_at(&self, now_ms: i64) -> bool {
        self.enabled && self.started_at(now_ms) && !self.expired_at(now_ms)
    }
}

/// An RFC 3339 time with an offset, as milliseconds.
pub fn parse_expires_at(raw: &str) -> Result<i64, String> {
    parse_time("expiresAt", raw)
}

pub(super) fn parse_time(field: &str, raw: &str) -> Result<i64, String> {
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .map(|at| at.timestamp_millis())
        .map_err(|_| {
            format!("{field} must be a time with an offset, such as 2026-12-31T18:00:00+09:00")
        })
}

/// Refuses to save a routine that is on but could never start.
pub(super) fn check_expiry(task: &TaskRecord, now_ms: i64) -> Result<(), ScheduleError> {
    if task.enabled && task.expired_at(now_ms) {
        return Err(ScheduleError::InvalidRequest(
            "expiresAt has passed; give a later time, or null for no end".into(),
        ));
    }
    Ok(())
}

impl ScheduleStore {
    /// The earliest end of a routine that [Self::expire_tasks] can turn off, so the ticker wakes for it.
    pub fn earliest_expiry_ms(&self) -> Result<Option<i64>, ScheduleError> {
        self.conn
            .query_row(
                "SELECT MIN(expires_at_ms) FROM scheduled_tasks WHERE enabled = 1
                   AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = scheduled_tasks.id)",
                [],
                |r| r.get(0),
            )
            .map_err(super::store::db_err)
    }

    /// Turns every routine off whose end has come, and returns their ids. One held by a transfer is left to
    /// the machine that finishes the transfer.
    pub fn expire_tasks(&mut self, now_ms: i64) -> Result<Vec<String>, ScheduleError> {
        let mut stmt = self
            .conn
            .prepare(
                "UPDATE scheduled_tasks SET enabled = 0, next_run_at_ms = NULL, coalesced_pending_at_ms = NULL, updated_at_ms = ?1
                 WHERE enabled = 1 AND expires_at_ms <= ?1
                   AND NOT EXISTS (SELECT 1 FROM webhook_transfer_locks WHERE task_id = scheduled_tasks.id)
                 RETURNING id",
            )
            .map_err(super::store::db_err)?;
        let ids = stmt
            .query_map(params![now_ms], |r| r.get(0))
            .and_then(Iterator::collect)
            .map_err(super::store::db_err)?;
        Ok(ids)
    }
}

impl ScheduledTaskService {
    /// Turns expired routines off and holds their webhook endpoints. Returns how many.
    pub fn expire_due(&self) -> Result<usize, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let now_ms = self.now_ms();
        let expired = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .expire_tasks(now_ms)?;
        self.sync_webhook_endpoints_logged(&expired);
        Ok(expired.len())
    }
}

#[cfg(test)]
#[path = "expiry_tests.rs"]
mod tests;
