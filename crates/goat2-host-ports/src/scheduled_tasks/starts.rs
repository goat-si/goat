//! The start of a routine (`startsAt`), the counterpart of its end ([super::expiry]): before that time only a manual
//! run starts it.
//!
//! A timer's next run is never put before the start ([super::compute_next_run_from]), and [TaskRecord::live_at] holds back
//! webhooks and events. A webhook endpoint is held until the start, as a paused routine's is, and the ticker then opens it
//! ([ScheduledTaskService::open_started]).

use std::sync::atomic::Ordering;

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

impl ScheduleStore {
    /// The enabled webhook routines whose start lies in `(after_ms, now_ms]`.
    fn webhooks_started_between(
        &self,
        after_ms: i64,
        now_ms: i64,
    ) -> Result<Vec<String>, ScheduleError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM scheduled_tasks WHERE enabled = 1 AND webhook_token IS NOT NULL
                   AND starts_at_ms > ?1 AND starts_at_ms <= ?2",
            )
            .map_err(db_err)?;
        let ids = stmt
            .query_map(params![after_ms, now_ms], |r| r.get(0))
            .and_then(Iterator::collect)
            .map_err(db_err)?;
        Ok(ids)
    }
}

impl ScheduledTaskService {
    /// Opens the webhook endpoints of the routines whose start came since the last call. Returns how many. The boot
    /// reconcile opens those that started while the host was off.
    pub fn open_started(&self) -> Result<usize, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let now_ms = self.now_ms();
        let started = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .webhooks_started_between(self.starts_opened_ms.load(Ordering::SeqCst), now_ms)?;
        self.starts_opened_ms.store(now_ms, Ordering::SeqCst);
        self.sync_webhook_endpoints_logged(&started);
        Ok(started.len())
    }
}

#[cfg(test)]
#[path = "starts_tests.rs"]
mod tests;
