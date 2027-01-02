//! Webhook delivery ledger, routing, capture-mode, and token operations for [`super::ScheduleStore`].

use rusqlite::{OptionalExtension, params};

use super::super::{
    ScheduleError, StoredSchedule, StoredWebhookRouting, TaskRecord, WebhookDeliveryRecord,
    WebhookRequestLog,
};
use super::schema::{row_to_delivery_raw, serialize_bool};
use super::{ScheduleStore, db_err, de_err, ser_err, transfer_unlocked};

/// Recorded deliveries kept per task (GOAT 1 parity): filtered requests have their own, smaller
/// bucket so a noisy filter cannot push real runs out of the history.
const WEBHOOK_DELIVERY_RETENTION: i64 = 50;
const WEBHOOK_FILTERED_DELIVERY_RETENTION: i64 = 20;

impl ScheduleStore {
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
                    serialize_bool(delivery.signature_verified),
                    delivery.pending_window.map(serialize_bool),
                    delivery.firing_accepted.map(serialize_bool),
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
        tx.execute("INSERT OR IGNORE INTO webhook_deliveries (id, task_id, received_at_ms, method, content_type, body_bytes, outcome, signature_verified, pending_window, firing_accepted, missing_fields_json, error) VALUES (?1, ?2, ?3, 'POST', NULL, ?4, 'pending', ?5, 1, 0, '[]', NULL)", params![delivery.id, delivery.task_id, delivery.received_at_ms, delivery.body_bytes as i64, serialize_bool(delivery.signature_verified)]).map_err(db_err)?;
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
        tx.execute("UPDATE webhook_deliveries SET outcome = ?2, pending_window = 0, firing_accepted = ?3, error = ?4 WHERE id = ?1", params![id, if accepted { "accepted" } else { "dispatch_failed" }, serialize_bool(accepted), error]).map_err(db_err)?;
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
    ) -> Result<Option<StoredWebhookRouting>, ScheduleError> {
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
        routing: Option<&StoredWebhookRouting>,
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
        routing: Option<Option<&StoredWebhookRouting>>,
    ) -> Result<(), ScheduleError> {
        self.write_task_with_routing_and_policy(task, insert, routing, None)
    }

    pub fn write_task_with_routing_and_policy(
        &mut self,
        task: &TaskRecord,
        insert: bool,
        routing: Option<Option<&StoredWebhookRouting>>,
        overrun_policy: Option<super::super::OverrunPolicy>,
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
        })
        .and_then(|()| match overrun_policy {
            Some(policy) => self.set_overrun_policy_in_conn(&task.id, policy, task.updated_at_ms),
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
                    serialize_bool(request.body_truncated),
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
                serialize_bool(request.body_truncated),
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
