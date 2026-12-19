//! SQLite side of app event routines: deduplication, the coalescing queue, the attempt history
//! and per-conversation chats. Admission of one event across every matching routine is one transaction.

use goat2_contracts::{AppEventAttemptOutcome, AppEventAttemptView, AppEventProvider};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{ScheduleError, ScheduleStore, db_err};
use crate::scheduled_tasks::app_events::{
    AppEventDecision, AppEventPlan, MAX_ATTEMPTS_PER_TASK, MAX_COALESCED_CHARS,
    MAX_COALESCED_EVENTS,
};
use crate::scheduled_tasks::time::format_rfc3339_ms;

/// Deduplication keys older than this are forgotten.
const DEDUP_RETENTION_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// One event waiting in a queued batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedAppEvent {
    pub provider: AppEventProvider,
    /// The connection and account the event arrived on (revalidated before the run).
    #[serde(default)]
    pub connection_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub event_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    pub text: String,
    pub received_at_ms: i64,
    pub dedup_key: String,
}

/// A batch of events for one routine, run as one firing (`appev-<id>`).
#[derive(Debug, Clone, PartialEq)]
pub struct AppEventBatch {
    pub id: String,
    pub task_id: String,
    pub conversation_key: Option<String>,
    pub events: Vec<QueuedAppEvent>,
    pub first_at_ms: i64,
    /// The routine's trigger as admitted (its stored schedule JSON); a changed trigger does not
    /// run events admitted under the old one.
    pub scope: String,
    /// The chat the batch was dispatched to, recorded before dispatch (crash reconciliation).
    pub target_thread_id: Option<String>,
}

impl AppEventBatch {
    pub fn firing_id(&self) -> String {
        format!("{}{}", super::super::APP_EVENT_FIRING_PREFIX, self.id)
    }
}

fn outcome_str(outcome: AppEventAttemptOutcome) -> &'static str {
    match outcome {
        AppEventAttemptOutcome::Started => "started",
        AppEventAttemptOutcome::Joined => "joined",
        AppEventAttemptOutcome::Filtered => "filtered",
        AppEventAttemptOutcome::Duplicate => "duplicate",
        AppEventAttemptOutcome::Skipped => "skipped",
        AppEventAttemptOutcome::Rejected => "rejected",
        AppEventAttemptOutcome::Failed => "failed",
    }
}

fn parse_outcome(raw: &str) -> AppEventAttemptOutcome {
    serde_json::from_value(serde_json::Value::String(raw.to_owned()))
        .unwrap_or(AppEventAttemptOutcome::Failed)
}

fn parse_provider(raw: &str) -> AppEventProvider {
    serde_json::from_value(serde_json::Value::String(raw.to_owned()))
        .unwrap_or(AppEventProvider::Connector)
}

/// Fields of one attempt row.
pub struct AttemptRecord<'a> {
    pub task_id: &'a str,
    pub provider: AppEventProvider,
    pub event_type: &'a str,
    pub received_at_ms: i64,
    pub outcome: AppEventAttemptOutcome,
    pub reason: Option<&'a str>,
    pub firing_id: Option<&'a str>,
    pub summary: Option<&'a str>,
}

fn insert_attempt(
    conn: &rusqlite::Connection,
    rec: &AttemptRecord<'_>,
) -> Result<AppEventAttemptView, ScheduleError> {
    let id = format!("aea-{}", uuid::Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO app_event_attempts (id, task_id, provider, event_type, received_at_ms, outcome, reason, firing_id, summary) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            rec.task_id,
            rec.provider.as_str(),
            rec.event_type,
            rec.received_at_ms,
            outcome_str(rec.outcome),
            rec.reason,
            rec.firing_id,
            rec.summary,
        ],
    )
    .map_err(db_err)?;
    conn.execute(
        "DELETE FROM app_event_attempts WHERE task_id = ?1 AND seq NOT IN (SELECT seq FROM app_event_attempts WHERE task_id = ?1 ORDER BY seq DESC LIMIT ?2)",
        params![rec.task_id, MAX_ATTEMPTS_PER_TASK as i64],
    )
    .map_err(db_err)?;
    Ok(AppEventAttemptView {
        id,
        task_id: rec.task_id.to_owned(),
        provider: rec.provider,
        event_type: rec.event_type.to_owned(),
        received_at: format_rfc3339_ms(rec.received_at_ms),
        outcome: rec.outcome,
        reason: rec.reason.map(str::to_owned),
        firing_id: rec.firing_id.map(str::to_owned),
        summary: rec.summary.map(str::to_owned),
    })
}

const BATCH_COLUMNS: &str =
    "id, task_id, conversation_key, events_json, first_at_ms, scope, target_thread_id";

fn read_batch(row: &rusqlite::Row<'_>) -> rusqlite::Result<AppEventBatch> {
    let events_json: String = row.get(3)?;
    Ok(AppEventBatch {
        id: row.get(0)?,
        task_id: row.get(1)?,
        conversation_key: row.get(2)?,
        events: serde_json::from_str(&events_json).unwrap_or_default(),
        first_at_ms: row.get(4)?,
        scope: row.get(5)?,
        target_thread_id: row.get(6)?,
    })
}

impl ScheduleStore {
    /// Admits one event for every planned routine in ONE transaction: deduplication per
    /// (routine, key), the queue (coalescing into an open batch while it holds fewer than 20
    /// events and at most 48,000 characters) and the attempt history. Any error rolls the whole
    /// event back, so a retry deduplicates every routine the same way.
    pub fn accept_app_event_tx(
        &mut self,
        event: &QueuedAppEvent,
        plans: &[AppEventPlan],
        now_ms: i64,
    ) -> Result<Vec<AppEventAttemptView>, ScheduleError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let mut views = Vec::with_capacity(plans.len());
        for plan in plans {
            tx.execute(
                "DELETE FROM app_event_dedup WHERE task_id = ?1 AND created_at_ms < ?2",
                params![plan.task_id, now_ms.saturating_sub(DEDUP_RETENTION_MS)],
            )
            .map_err(db_err)?;
            let fresh = tx
                .execute(
                    "INSERT OR IGNORE INTO app_event_dedup (task_id, dedup_key, created_at_ms) VALUES (?1, ?2, ?3)",
                    params![plan.task_id, event.dedup_key, now_ms],
                )
                .map_err(db_err)?
                == 1;
            let mut rec = AttemptRecord {
                task_id: &plan.task_id,
                provider: event.provider,
                event_type: &event.event_type,
                received_at_ms: event.received_at_ms,
                outcome: AppEventAttemptOutcome::Duplicate,
                reason: None,
                firing_id: None,
                summary: plan.summary.as_deref(),
            };
            if !fresh {
                views.push(insert_attempt(&tx, &rec)?);
                continue;
            }
            let queued_text = match &plan.decision {
                AppEventDecision::Filtered(reason) => {
                    rec.outcome = AppEventAttemptOutcome::Filtered;
                    rec.reason = Some(reason);
                    views.push(insert_attempt(&tx, &rec)?);
                    continue;
                }
                AppEventDecision::Rejected(reason) => {
                    rec.outcome = AppEventAttemptOutcome::Rejected;
                    rec.reason = Some(reason);
                    views.push(insert_attempt(&tx, &rec)?);
                    continue;
                }
                AppEventDecision::Queue { text } => text,
            };
            let mut queued = event.clone();
            queued.text.clone_from(queued_text);
            let chars = queued.text.chars().count() as i64;
            let open: Option<(String, i64, i64, String)> = if plan.coalesce_ms > 0 {
                tx.query_row(
                    "SELECT id, event_count, chars, events_json FROM app_event_queue WHERE task_id = ?1 AND state = 'open' AND conversation_key IS ?2 AND due_at_ms > ?3 AND scope = ?4 ORDER BY first_at_ms DESC LIMIT 1",
                    params![plan.task_id, plan.conversation_key, now_ms, plan.scope],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(db_err)?
            } else {
                None
            };
            let joined = match open {
                Some((id, count, used, json))
                    if (count as usize) < MAX_COALESCED_EVENTS
                        && (used + chars) as usize <= MAX_COALESCED_CHARS =>
                {
                    let mut events: Vec<QueuedAppEvent> =
                        serde_json::from_str(&json).unwrap_or_default();
                    events.push(queued.clone());
                    let json = serde_json::to_string(&events)
                        .map_err(|e| ScheduleError::Internal(e.to_string()))?;
                    tx.execute(
                        "UPDATE app_event_queue SET event_count = event_count + 1, chars = chars + ?2, events_json = ?3 WHERE id = ?1",
                        params![id, chars, json],
                    )
                    .map_err(db_err)?;
                    Some(id)
                }
                _ => None,
            };
            let (batch_id, outcome) = match joined {
                Some(id) => (id, AppEventAttemptOutcome::Joined),
                None => {
                    let id = uuid::Uuid::new_v4().simple().to_string();
                    let json = serde_json::to_string(&vec![queued])
                        .map_err(|e| ScheduleError::Internal(e.to_string()))?;
                    tx.execute(
                        "INSERT INTO app_event_queue (id, task_id, conversation_key, state, first_at_ms, due_at_ms, event_count, chars, events_json, claim_epoch, scope) VALUES (?1, ?2, ?3, 'open', ?4, ?5, 1, ?6, ?7, NULL, ?8)",
                        params![
                            id,
                            plan.task_id,
                            plan.conversation_key,
                            now_ms,
                            now_ms.saturating_add(plan.coalesce_ms),
                            chars,
                            json,
                            plan.scope
                        ],
                    )
                    .map_err(db_err)?;
                    (id, AppEventAttemptOutcome::Started)
                }
            };
            let firing = format!("{}{batch_id}", super::super::APP_EVENT_FIRING_PREFIX);
            rec.outcome = outcome;
            rec.firing_id = Some(&firing);
            views.push(insert_attempt(&tx, &rec)?);
        }
        tx.commit().map_err(db_err)?;
        Ok(views)
    }

    /// Claims open batches whose window closed for this process (`epoch`).
    pub fn claim_due_app_event_batches(
        &mut self,
        now_ms: i64,
        epoch: &str,
        limit: usize,
    ) -> Result<Vec<AppEventBatch>, ScheduleError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let rows = {
            let mut stmt = tx
                .prepare(&format!("SELECT {BATCH_COLUMNS} FROM app_event_queue WHERE state = 'open' AND due_at_ms <= ?1 ORDER BY due_at_ms, id LIMIT ?2"))
                .map_err(db_err)?;
            stmt.query_map(params![now_ms, limit as i64], read_batch)
                .map_err(db_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        for row in &rows {
            tx.execute(
                "UPDATE app_event_queue SET state = 'dispatching', claim_epoch = ?2 WHERE id = ?1",
                params![row.id, epoch],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(rows)
    }

    /// Takes over batches a previous process claimed and never finished (it stopped mid-way).
    /// Batches claimed by this process are never returned, so a live dispatch is not repeated.
    pub fn take_orphaned_app_event_batches(
        &mut self,
        epoch: &str,
    ) -> Result<Vec<AppEventBatch>, ScheduleError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let rows = {
            let mut stmt = tx
                .prepare(&format!("SELECT {BATCH_COLUMNS} FROM app_event_queue WHERE state = 'dispatching' AND (claim_epoch IS NULL OR claim_epoch <> ?1) ORDER BY first_at_ms, id"))
                .map_err(db_err)?;
            stmt.query_map(params![epoch], read_batch)
                .map_err(db_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        for row in &rows {
            tx.execute(
                "UPDATE app_event_queue SET claim_epoch = ?2 WHERE id = ?1",
                params![row.id, epoch],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(rows)
    }

    /// Records the chat a batch is about to be dispatched to (before the dispatch).
    pub fn set_app_event_batch_target(
        &mut self,
        id: &str,
        thread_id: &str,
    ) -> Result<(), ScheduleError> {
        self.conn
            .execute(
                "UPDATE app_event_queue SET target_thread_id = ?2 WHERE id = ?1",
                params![id, thread_id],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Removes a batch after its firing was recorded.
    pub fn finish_app_event_batch(&mut self, id: &str) -> Result<(), ScheduleError> {
        self.conn
            .execute("DELETE FROM app_event_queue WHERE id = ?1", params![id])
            .map_err(db_err)?;
        Ok(())
    }

    /// Puts a claimed batch back for a later attempt (the routine was busy or the host stopped).
    pub fn retry_app_event_batch(&mut self, id: &str, due_at_ms: i64) -> Result<(), ScheduleError> {
        self.conn
            .execute(
                "UPDATE app_event_queue SET state = 'open', claim_epoch = NULL, due_at_ms = ?2 WHERE id = ?1",
                params![id, due_at_ms],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Earliest time an open batch is due, for the drain loop's sleep.
    pub fn earliest_app_event_due(&self) -> Result<Option<i64>, ScheduleError> {
        self.conn
            .query_row(
                "SELECT MIN(due_at_ms) FROM app_event_queue WHERE state = 'open'",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)
    }

    /// Records one attempt outside admission (dispatch results, test refusals, source skips).
    pub fn record_app_event_attempt(
        &mut self,
        rec: &AttemptRecord<'_>,
    ) -> Result<AppEventAttemptView, ScheduleError> {
        insert_attempt(&self.conn, rec)
    }

    /// Newest attempts of a routine first.
    pub fn list_app_event_attempts(
        &self,
        task_id: &str,
        limit: usize,
    ) -> Result<Vec<AppEventAttemptView>, ScheduleError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, task_id, provider, event_type, received_at_ms, outcome, reason, firing_id, summary FROM app_event_attempts WHERE task_id = ?1 ORDER BY seq DESC LIMIT ?2")
            .map_err(db_err)?;
        stmt.query_map(
            params![task_id, limit.min(MAX_ATTEMPTS_PER_TASK) as i64],
            |r| {
                Ok(AppEventAttemptView {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    provider: parse_provider(&r.get::<_, String>(2)?),
                    event_type: r.get(3)?,
                    received_at: format_rfc3339_ms(r.get(4)?),
                    outcome: parse_outcome(&r.get::<_, String>(5)?),
                    reason: r.get(6)?,
                    firing_id: r.get(7)?,
                    summary: r.get(8)?,
                })
            },
        )
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)
    }

    /// The chat a `sameConversation` routine keeps for one source conversation.
    pub fn app_event_thread(
        &self,
        task_id: &str,
        conversation_key: &str,
    ) -> Result<Option<String>, ScheduleError> {
        self.conn
            .query_row(
                "SELECT thread_id FROM app_event_threads WHERE task_id = ?1 AND conversation_key = ?2",
                params![task_id, conversation_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    pub fn set_app_event_thread(
        &mut self,
        task_id: &str,
        conversation_key: &str,
        thread_id: &str,
    ) -> Result<(), ScheduleError> {
        self.conn
            .execute(
                "INSERT INTO app_event_threads (task_id, conversation_key, thread_id) VALUES (?1, ?2, ?3) ON CONFLICT(task_id, conversation_key) DO UPDATE SET thread_id = excluded.thread_id",
                params![task_id, conversation_key, thread_id],
            )
            .map_err(db_err)?;
        Ok(())
    }
}
