//! A signed webhook routine's signing-secret rotation (W2-B09,
//! `rotate_scheduled_task_webhook_token`), under the routine write lock every routine write takes.

use super::ScheduledTaskService;
use crate::scheduled_tasks::{ScheduleError, TaskRecord, TaskView};

/// What [ScheduledTaskService::rotate_webhook_secret] did.
pub enum WebhookSecretRotation {
    /// This request had already rotated the routine: nothing was minted (no secret to show).
    Applied(TaskView),
    /// A new secret: on the live gateway and stored (as a digest) with the request as applied.
    Rotated { view: TaskView, secret: String },
}

impl std::fmt::Debug for WebhookSecretRotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Applied(_) => "WebhookSecretRotation::Applied",
            Self::Rotated { .. } => "WebhookSecretRotation::Rotated",
        })
    }
}

impl ScheduledTaskService {
    /// Rotate a signed webhook routine's signing secret for request `request_id`
    /// (`rotate_scheduled_task_webhook_token`, W2-B09), all under the routine write lock that every
    /// routine write takes. `prepare` sees the routine and the request id of the rotation last applied
    /// to it: `None` means this request already rotated it ([WebhookSecretRotation::Applied]);
    /// `Some(secret)` is the new secret, journalled by the caller. The live gateway takes it first,
    /// then one transaction stores its digest with `request_id` as the applied rotation, so a rotation
    /// that reports success never leaves the gateway on the old secret, and a later desktop secret
    /// change never makes this request's retry rotate again. The URL token stays as it is
    /// ([Self::rotate_webhook_token] rotates it). Refuses a routine without a signature.
    pub fn rotate_webhook_secret<E: From<ScheduleError>>(
        &self,
        id: &str,
        request_id: &str,
        prepare: impl FnOnce(&TaskRecord, Option<&str>) -> Result<Option<String>, E>,
    ) -> Result<WebhookSecretRotation, E> {
        let _writes = self.webhook_write_guard();
        let task = self.owned_webhook_task(id, None)?;
        if task.schedule.webhook_signature().is_none() {
            return Err(ScheduleError::InvalidRequest(format!(
                "scheduled task '{id}' authenticates with its URL token; it has no signing secret to rotate"
            ))
            .into());
        }
        let applied = self
            .store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .applied_webhook_secret_rotation(id)?;
        let Some(new_secret) = prepare(&task, applied.as_deref())? else {
            return Ok(WebhookSecretRotation::Applied(task.to_view()));
        };
        if let Some(sync) = self.webhook_sync.get() {
            sync.sync(&task.id, Some(&task), Some(&new_secret))
                .map_err(|reason| {
                    ScheduleError::Internal(format!(
                        "the webhook endpoint did not take the new secret ({reason}); rotate it again"
                    ))
                })?;
        }
        // The scheduler may have written the row since (capture, dispatch): the store patches the
        // current row inside its transaction and returns it.
        let rotated = self
            .store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .apply_webhook_secret_rotation(
                id,
                &crate::scheduled_tasks::digest_webhook_secret(&new_secret),
                self.now_ms(),
                request_id,
            )?;
        Ok(WebhookSecretRotation::Rotated {
            view: rotated.to_view(),
            secret: new_secret,
        })
    }
}
