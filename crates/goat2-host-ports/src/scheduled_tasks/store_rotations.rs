//! The signing-secret rotation last applied to each webhook routine (W2-B09,
//! `rotate_scheduled_task_webhook_token`). Stored in the same transaction as the routine's new
//! secret digest, so a request's retry can tell whether that request rotated the routine even after
//! a later desktop save changed the secret again.

use rusqlite::{OptionalExtension, params};

use super::{ScheduleStore, db_err};
use crate::scheduled_tasks::{ScheduleError, TaskRecord};

impl ScheduleStore {
    /// Give webhook routine `id` the new secret digest `digest` (marking its signature's secret set)
    /// and record `request_id` as the rotation applied to it, in one transaction: both land or
    /// neither does. The row is read again inside the transaction and only these fields change, so a
    /// scheduler write that landed meanwhile (a consumed capture, a dispatched firing) is kept.
    /// Skips the capture-arm bookkeeping of [ScheduleStore::update_task]; a rotation never changes
    /// the schedule's capture state. Returns the stored row.
    pub fn apply_webhook_secret_rotation(
        &mut self,
        id: &str,
        digest: &str,
        now_ms: i64,
        request_id: &str,
    ) -> Result<TaskRecord, ScheduleError> {
        self.conn.execute_batch("BEGIN IMMEDIATE").map_err(db_err)?;
        let applied = self.rotate_row(id, digest, now_ms, request_id);
        let committed = applied.and_then(|task| {
            self.conn
                .execute_batch("COMMIT")
                .map_err(db_err)
                .map(|()| task)
        });
        if committed.is_err() && !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        committed
    }

    fn rotate_row(
        &mut self,
        id: &str,
        digest: &str,
        now_ms: i64,
        request_id: &str,
    ) -> Result<TaskRecord, ScheduleError> {
        let mut task = self
            .get_task(id)?
            .ok_or_else(|| ScheduleError::NotFound(format!("scheduled task '{id}' not found")))?;
        task.webhook_secret_digest = Some(digest.to_owned());
        if let Some(sig) = task.schedule.webhook_signature_mut() {
            sig.secret_set = true;
        }
        task.updated_at_ms = now_ms;
        self.update_task_row(&task)?;
        self.conn
            .execute(
                "INSERT INTO webhook_secret_rotations (task_id, request_id) VALUES (?1, ?2)
                 ON CONFLICT(task_id) DO UPDATE SET request_id = excluded.request_id",
                params![task.id, request_id],
            )
            .map_err(db_err)?;
        Ok(task)
    }

    /// The request id of the rotation last applied to webhook routine `task_id`, if any.
    pub fn applied_webhook_secret_rotation(
        &self,
        task_id: &str,
    ) -> Result<Option<String>, ScheduleError> {
        self.conn
            .query_row(
                "SELECT request_id FROM webhook_secret_rotations WHERE task_id = ?1",
                params![task_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)
    }
}
