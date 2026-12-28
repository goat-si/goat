//! Conversions from the scheduled-task API views to their wire contracts (moved out of
//! `scheduled_tasks/mod.rs` to keep it under the file-size ratchet).

use super::{RunNowOutcome, StoredWebhookDeliveryMode, TaskView};

impl From<TaskView> for goat2_contracts::ScheduledTaskView {
    fn from(value: TaskView) -> Self {
        let public_address = value.webhook_public_address.map(|address| address.0);
        let routing = value.webhook_routing;
        Self {
            routine_mode: value.routine_mode,
            scheduled_task_id: value.scheduled_task_id,
            title: value.title,
            prompt: value.prompt,
            enabled: value.enabled,
            project_id: value.project_id,
            bound_thread_id: value.bound_thread_id,
            fresh_session: value.fresh_session,
            schedule: value.schedule.into(),
            notification_policy: value.notification_policy.into(),
            next_run_at: value.next_run_at,
            last_run_status: value.last_run_status.into(),
            last_run: value.last_run.map(Into::into),
            recent_runs: value.recent_runs.into_iter().map(Into::into).collect(),
            recent_runs_incomplete: value.recent_runs_incomplete,
            last_run_error: value.last_run_error,
            run_count: value.run_count,
            last_run_at: value.last_run_at,
            webhook_url_unavailable_reason: value
                .webhook_url_unavailable_reason
                .filter(|_| public_address.is_none()),
            webhook_url: public_address.or(value.webhook_url),
            webhook_signature: value.webhook_signature,
            webhook_signature_secret_ref: value.webhook_signature_secret_ref,
            webhook_auth: value.webhook_auth,
            webhook_path: value.webhook_path.map(|p| p.0),
            capture_mode: value.capture_mode,
            gate_script: value.gate_script,
            gate_timeout_ms: value.gate_timeout_ms.and_then(|ms| u32::try_from(ms).ok()),
            starts_at: value.starts_at,
            expires_at: value.expires_at,
            delivery_mode: routing.as_ref().map(|r| match r.delivery_mode {
                StoredWebhookDeliveryMode::Run => {
                    goat2_contracts::ScheduledTaskWebhookDeliveryMode::Run
                }
                StoredWebhookDeliveryMode::Post => {
                    goat2_contracts::ScheduledTaskWebhookDeliveryMode::Post
                }
            }),
            semantic_filter: routing.and_then(|r| r.semantic_filter).map(|f| {
                goat2_contracts::ScheduledTaskSemanticFilter {
                    instruction: f.instruction,
                    min_confidence: Some(f.min_confidence),
                    model: None,
                }
            }),
            post_template: None,
            previous_secret_grace_until: None,
            public_route_active: None,
            public_route_status: None,
        }
    }
}

impl From<RunNowOutcome> for goat2_contracts::ScheduledTaskRunResult {
    fn from(value: RunNowOutcome) -> Self {
        Self {
            scheduled_task_id: value.scheduled_task_id,
            firing_id: value.firing_id,
            thread_id: value.thread_id,
            link: value.link,
            run_id: value.run_id,
            dispatch_status: value.dispatch_status,
            task: value.task.into(),
        }
    }
}
