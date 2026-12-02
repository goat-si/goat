//! MCP `schedule.*` and `scheduler.status` handlers and schedule conversion helpers.

use goat2_contracts::ThreadId;
use goat2_contracts::text::clamp_chars;
use serde_json::json;

use super::helpers::err;
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

fn schedule_error_to_surface(error: crate::scheduled_tasks::ScheduleError) -> SurfaceResult {
    use crate::scheduled_tasks::ScheduleError;
    match error {
        ScheduleError::NotFound(msg) => err(ErrorCode::NotFound, "scheduled_task_not_found", msg),
        ScheduleError::InvalidRequest(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
        ScheduleError::PermissionDenied(msg) => {
            err(ErrorCode::PermissionDenied, "not_allowed", msg)
        }
        ScheduleError::Conflict(msg) => err(ErrorCode::Conflict, "conflict", msg),
        ScheduleError::Internal(msg) => err(ErrorCode::Internal, "internal", msg),
    }
}

fn convert_notification_policy(
    policy: crate::mcp::schedule::NotificationPolicy,
) -> crate::scheduled_tasks::StoredNotificationPolicy {
    use crate::mcp::schedule::NotificationPolicy;
    use crate::scheduled_tasks::StoredNotificationPolicy;
    match policy {
        NotificationPolicy::AllRuns => StoredNotificationPolicy::AllRuns,
        NotificationPolicy::FailedRunsOnly => StoredNotificationPolicy::FailedRunsOnly,
        NotificationPolicy::ImportantUpdates => StoredNotificationPolicy::ImportantUpdates,
    }
}

fn convert_schedule_trigger(
    trigger: &crate::mcp::schedule::ScheduleTriggerInput,
) -> (
    crate::scheduled_tasks::StoredSchedule,
    Option<String>,
    Option<String>,
) {
    use crate::mcp::schedule::{ScheduleTriggerKind, WebhookFilterOp};
    use crate::scheduled_tasks::{
        StoredSchedule, StoredWebhookDedupe, StoredWebhookFilter, StoredWebhookFilterOp,
        StoredWebhookSignature,
    };
    match trigger.kind {
        ScheduleTriggerKind::Interval => (
            StoredSchedule::Interval {
                every_ms: trigger.every_ms.unwrap_or(60_000),
            },
            None,
            None,
        ),
        ScheduleTriggerKind::FixedTime => (
            StoredSchedule::FixedTime {
                time_of_day: trigger.time_of_day.clone().unwrap_or_default(),
                weekdays: trigger.weekdays.clone().flatten(),
            },
            None,
            None,
        ),
        ScheduleTriggerKind::Webhook => {
            let sig_input = trigger.signature.as_ref().and_then(|o| o.as_ref());
            let secret = sig_input.and_then(|s| s.secret.clone());
            let secret_ref = sig_input.and_then(|s| s.secret_ref.clone());
            let signature = sig_input.map(|s| StoredWebhookSignature {
                header: s.header.clone(),
                prefix: s.prefix.clone(),
                encoding: s.encoding.clone(),
                required: s.required,
                secret_set: s.secret_set.unwrap_or(false)
                    || s.secret.as_deref().is_some_and(|v| !v.is_empty())
                    || s.secret_ref
                        .as_deref()
                        .is_some_and(|v| !v.trim().is_empty()),
                secret_ref: s.secret_ref.clone(),
            });
            let dedupe =
                trigger
                    .dedupe
                    .as_ref()
                    .and_then(|o| o.as_ref())
                    .map(|d| StoredWebhookDedupe {
                        replay_key: d.replay_key.clone(),
                        coalesce_key: d.coalesce_key.clone(),
                        coalesce_window_seconds: d.coalesce_window_seconds,
                    });
            let filters = trigger
                .filters
                .as_ref()
                .and_then(|o| o.as_ref())
                .map(|list| {
                    list.iter()
                        .map(|f| StoredWebhookFilter {
                            path: f.path.clone(),
                            op: match f.op {
                                WebhookFilterOp::Equals => StoredWebhookFilterOp::Equals,
                                WebhookFilterOp::NotEquals => StoredWebhookFilterOp::NotEquals,
                                WebhookFilterOp::StartsWith => StoredWebhookFilterOp::StartsWith,
                                WebhookFilterOp::In => StoredWebhookFilterOp::In,
                                WebhookFilterOp::Exists => StoredWebhookFilterOp::Exists,
                            },
                            value: f.value.clone(),
                        })
                        .collect()
                });
            (
                StoredSchedule::Webhook {
                    signature,
                    max_delivery_age_minutes: trigger.max_delivery_age_minutes.flatten(),
                    dedupe,
                    filters,
                    allow_checks_without_pull_request: trigger
                        .allow_checks_without_pull_request
                        .flatten(),
                },
                secret,
                secret_ref,
            )
        }
    }
}

fn derive_schedule_title(prompt: &str) -> String {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Scheduled task");
    clamp_chars(first, 80)
}

fn runtime_mode_rank(mode: &goat2_contracts::RuntimeMode) -> u8 {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

fn normalize_runtime_mode(mode: &goat2_contracts::RuntimeMode) -> goat2_contracts::RuntimeMode {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other.clone(),
    }
}

impl Host {
    pub(super) async fn op_authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
    ) -> Result<(), SurfaceResult> {
        crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            path,
            target_task_id,
            mutates_execution,
        )
        .await
        .map(|_fenced| ())
    }

    pub(super) async fn op_schedule_create(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_create(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        if args.fresh_session == Some(true) {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
            );
        }
        if args.schedule.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
            );
        }
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.create",
            None,
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let card = self.inner.store.card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let target_project_id = args
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or_else(|| caller_project_id.clone());

        if let Some(explicit_pid) = args.project_id.as_deref().map(str::trim)
            && explicit_pid != caller_project_id
            && let Ok(projects) = &self.inner.projects
        {
            let listed = projects.list(false);
            if !listed.is_empty() && !listed.iter().any(|p| p.id.as_str() == explicit_pid) {
                return err(
                    ErrorCode::NotFound,
                    "project_not_found",
                    format!("project '{explicit_pid}' not found"),
                );
            }
        }

        let same_project = target_project_id == caller_project_id;
        if !same_project && args.bind_to_current_thread == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "bindToCurrentThread cannot be true when targeting another project",
            );
        }
        let bind = args.bind_to_current_thread.unwrap_or(same_project);
        let bound_thread_id = if bind {
            Some(caller.thread_id.as_str().to_owned())
        } else {
            None
        };

        let title = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| derive_schedule_title(&args.prompt));

        let (schedule, webhook_secret, webhook_signature_secret_ref) =
            convert_schedule_trigger(&args.schedule);

        let policy = args
            .notification_policy
            .map(convert_notification_policy)
            .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns);

        let (creator_model_selection, creator_runtime_mode, creator_cwd) = match card.as_ref() {
            Some(c) => (
                Some(c.engine.model_selection.clone()),
                Some(normalize_runtime_mode(&c.engine.runtime_mode)),
                Some(c.engine.cwd.clone()),
            ),
            None => (
                None,
                Some(goat2_contracts::RuntimeMode::ApprovalRequired),
                None,
            ),
        };

        let req = crate::scheduled_tasks::CreateTaskRequest {
            project_id: target_project_id,
            title,
            prompt: args.prompt,
            enabled: args.enabled.unwrap_or(true),
            bound_thread_id,
            fresh_session: false,
            schedule,
            notification_policy: policy,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_model_selection,
            creator_runtime_mode,
            creator_cwd,
        };
        match self.inner.scheduled_tasks.create_task(req) {
            Ok(view) => SurfaceResult::ok(view),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn op_schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let card = self.inner.store.card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let filter_project = args
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or(caller_project_id);

        match self
            .inner
            .scheduled_tasks
            .list_tasks(Some(filter_project.as_str()))
        {
            Ok(tasks) => SurfaceResult::ok(json!({ "tasks": tasks })),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn op_schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_update(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        if args.fresh_session == Some(true) {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
            );
        }
        if args
            .schedule
            .as_ref()
            .is_some_and(|s| s.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook)
        {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
            );
        }
        let mutates_execution = args.prompt.is_some()
            || args.schedule.is_some()
            || args.bind_to_current_thread.is_some()
            || args.enabled == Some(true);
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.update",
            Some(&args.scheduled_task_id),
            mutates_execution,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let caller_project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let caller_mode = normalize_runtime_mode(&card.engine.runtime_mode);

        // Enforce privilege ceiling before modifying prompt, schedule, binding, or enabling:
        // a restricted thread must never escalate by editing a higher-privilege task.
        let existing = match self.inner.scheduled_tasks.get_task(&args.scheduled_task_id) {
            Ok(Some(task)) => task,
            Ok(None) => {
                return err(
                    ErrorCode::NotFound,
                    "scheduled_task_not_found",
                    format!("scheduled task '{}' not found", args.scheduled_task_id),
                );
            }
            Err(e) => return schedule_error_to_surface(e),
        };
        if existing.project_id != caller_project_id {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                format!(
                    "scheduled task '{}' belongs to a different project",
                    args.scheduled_task_id
                ),
            );
        }

        let effective_mode = if let Some(bound_id) = existing.bound_thread_id.as_deref() {
            self.inner
                .store
                .card(&ThreadId::new(bound_id.to_owned()))
                .map(|c| normalize_runtime_mode(&c.engine.runtime_mode))
                .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
        } else {
            existing
                .creator_runtime_mode
                .as_ref()
                .map(normalize_runtime_mode)
                .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
        };

        let mutates_execution = args.prompt.is_some()
            || args.schedule.is_some()
            || args.bind_to_current_thread.is_some()
            || args.enabled == Some(true);
        if mutates_execution && runtime_mode_rank(&caller_mode) < runtime_mode_rank(&effective_mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "caller runtime mode cannot modify a higher-privilege scheduled task",
            );
        }

        let title = match args.title {
            None => None,
            Some(Some(t)) => Some(t),
            Some(None) => {
                // Explicit null title: re-derive from updated or existing prompt.
                let base_prompt = args
                    .prompt
                    .as_deref()
                    .unwrap_or(&existing.prompt)
                    .to_owned();
                Some(derive_schedule_title(&base_prompt))
            }
        };

        let bound_thread_id = match args.bind_to_current_thread {
            None => None,
            Some(true) => Some(Some(caller.thread_id.as_str().to_owned())),
            Some(false) => Some(None),
        };

        // When unbinding to fresh-thread mode, never exceed the caller's or existing task's mode.
        let updated_creator_runtime_mode = if args.bind_to_current_thread == Some(false) {
            let capped = if runtime_mode_rank(&caller_mode) <= runtime_mode_rank(&effective_mode) {
                caller_mode
            } else {
                effective_mode
            };
            Some(capped)
        } else {
            None
        };

        let (
            schedule,
            preserve_webhook_filters,
            preserve_webhook_dedupe,
            webhook_secret,
            webhook_signature_secret_ref,
        ) = match &args.schedule {
            None => (None, false, false, None, None),
            Some(trigger) => {
                let (sched, secret, secret_ref) = convert_schedule_trigger(trigger);
                let is_wh = matches!(
                    trigger.kind,
                    crate::mcp::schedule::ScheduleTriggerKind::Webhook
                );
                let preserve_filters = is_wh && trigger.filters.is_none();
                let preserve_dedupe = is_wh && trigger.dedupe.is_none();
                let sig_cleared = is_wh
                    && match &trigger.signature {
                        None | Some(None) => true,
                        Some(Some(_)) => false,
                    };
                let (wh_secret, wh_secret_ref) = if sig_cleared {
                    (Some(None), Some(None))
                } else {
                    (secret.map(Some), secret_ref.map(Some))
                };
                (
                    Some(sched),
                    preserve_filters,
                    preserve_dedupe,
                    wh_secret,
                    wh_secret_ref,
                )
            }
        };

        let req = crate::scheduled_tasks::UpdateTaskRequest {
            id: args.scheduled_task_id,
            caller_project_id: Some(caller_project_id),
            title,
            prompt: args.prompt,
            enabled: args.enabled,
            bound_thread_id,
            fresh_session: args.fresh_session,
            schedule,
            notification_policy: args.notification_policy.map(convert_notification_policy),
            webhook_filters: None,
            preserve_webhook_filters,
            preserve_webhook_dedupe,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_runtime_mode: updated_creator_runtime_mode,
        };
        match self.inner.scheduled_tasks.update_task(req) {
            Ok(view) => SurfaceResult::ok(view),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn op_schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delete(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.delete",
            Some(&args.scheduled_task_id),
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let caller_project_id = self
            .inner
            .store
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .inner
            .scheduled_tasks
            .delete_task(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(true) => SurfaceResult::ok(json!({
                "scheduledTaskId": args.scheduled_task_id,
                "deleted": true,
            })),
            Ok(false) => err(
                ErrorCode::NotFound,
                "scheduled_task_not_found",
                format!("scheduled task '{}' not found", args.scheduled_task_id),
            ),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn op_schedule_run(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleRunArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_run(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        // Fence and authorize before dispatching; drop the fence guard BEFORE awaiting `run_now`
        // so dispatching into a task bound to `caller.thread_id` can never deadlock with the
        // calling thread's actor (which acquires `fence_lock` when finishing runs).
        let fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.run",
            Some(&args.task_id),
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        ) {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "schedule.run requires full-access runtime mode",
            );
        }
        let caller_project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        drop(fenced);

        match self
            .inner
            .scheduled_tasks
            .run_now(self, &args.task_id, Some(&caller_project_id))
            .await
        {
            Ok(outcome) => SurfaceResult::ok(outcome.to_mcp_json()),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn op_schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delivery_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let caller_project_id = self
            .inner
            .store
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .inner
            .scheduled_tasks
            .list_deliveries(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(deliveries) => SurfaceResult::ok(json!({ "deliveries": deliveries })),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    pub(super) async fn op_scheduler_status(
        &self,
        _caller: &Caller,
        args: crate::mcp::schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        crate::mcp::schedule::execute_scheduler_status(self, args).await
    }
}
