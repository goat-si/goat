//! report_result and the schedule writes: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl Host {
    /// The [McpHost::report_result] effect.
    pub(super) async fn mcp_report_result(
        &self,
        caller: &Caller,
        args: ReportResultArgs,
    ) -> SurfaceResult {
        if caller.kind != ThreadKind::Worker {
            return err(
                ErrorCode::FailedPrecondition,
                "not_a_worker",
                "only a worker thread reports a result to its parent",
            );
        }
        if let Some(ref target_run) = args.run_id {
            if target_run.as_str().trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "runId must not be empty",
                );
            }
            if target_run != &caller.run_id {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_run",
                    format!(
                        "runId '{}' does not match active run '{}'",
                        target_run, caller.run_id
                    ),
                );
            }
        }
        let branch = if let Some(ref raw) = args.branch {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 512 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "branch must be 1 to 512 characters",
                );
            }
            Some(trimmed.to_owned())
        } else {
            None
        };
        let commits = if let Some(ref raw_commits) = args.commits {
            if raw_commits.len() > 100 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "commits accepts at most 100 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_commits.len());
            for c in raw_commits {
                let trimmed = c.trim();
                if !(4..=64).contains(&trimmed.len())
                    || !trimmed.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid commit SHA '{c}'"),
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let pull_requests = if let Some(ref raw_prs) = args.pull_requests {
            if raw_prs.len() > 20 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "pullRequests accepts at most 20 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_prs.len());
            for pr in raw_prs {
                let trimmed = pr.trim();
                let Ok(parsed) = url::Url::parse(trimmed) else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid pull request URL '{pr}'"),
                    );
                };
                if !matches!(parsed.scheme(), "http" | "https")
                    || parsed.host_str().is_none_or(str::is_empty)
                {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("pull request URL must use http or https: '{pr}'"),
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let tests = if let Some(ref raw_tests) = args.tests {
            if raw_tests.len() > 100 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "tests accepts at most 100 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_tests.len());
            for t in raw_tests {
                let trimmed = t.trim();
                if trimmed.is_empty() {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "test entries must not be empty",
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let mut full_summary = args.summary;
        if let Some(ref b) = branch {
            full_summary.push_str(&format!("\nBranch: {b}"));
        }
        if let Some(ref c) = commits
            && !c.is_empty()
        {
            full_summary.push_str(&format!("\nCommits: {}", c.join(", ")));
        }
        if let Some(ref prs) = pull_requests
            && !prs.is_empty()
        {
            full_summary.push_str(&format!("\nPull requests: {}", prs.join(", ")));
        }
        if let Some(ref ts) = tests
            && !ts.is_empty()
        {
            full_summary.push_str(&format!("\nTests: {}", ts.join("; ")));
        }
        let summary = goat2_contracts::text::clamp_bytes(
            &full_summary,
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        );
        let outcome = match args.outcome {
            crate::api::ReportOutcome::Succeeded => goat2_contracts::ThreadReportOutcome::Succeeded,
            crate::api::ReportOutcome::Failed => goat2_contracts::ThreadReportOutcome::Failed,
            crate::api::ReportOutcome::Blocked => goat2_contracts::ThreadReportOutcome::Blocked,
            crate::api::ReportOutcome::Cancelled => goat2_contracts::ThreadReportOutcome::Cancelled,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    report: Some(Some(goat2_contracts::ThreadReport {
                        run_id: caller.run_id.clone(),
                        outcome,
                        summary: summary.clone(),
                    })),
                    ..Default::default()
                },
            ))],
        ) {
            return internal(e);
        }
        self.runtime_update(&caller.thread_id, |rt| {
            rt.report = Some((args.outcome, summary))
        });
        let mut out = json!({
            "recorded": true,
            "runId": caller.run_id,
            "next": "The parent receives it when this run ends.",
        });
        if let Some(b) = branch {
            out["branch"] = json!(b);
        }
        if let Some(c) = commits {
            out["commits"] = json!(c);
        }
        if let Some(prs) = pull_requests {
            out["pullRequests"] = json!(prs);
        }
        if let Some(ts) = tests {
            out["tests"] = json!(ts);
        }
        SurfaceResult::ok(out)
    }

    /// The [McpHost::schedule_create] effect.
    pub(super) async fn mcp_schedule_create(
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
            && let Ok(projects) = self.inner.forge.projects()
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
                Some(c.resolved_cwd().to_owned()),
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
        match self.inner.bot.scheduled_tasks().create_task(req) {
            Ok(view) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::schedule_created(self, &caller.run_id);
                }
                SurfaceResult::ok(view)
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// The [McpHost::schedule_update] effect.
    pub(super) async fn mcp_schedule_update(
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
        let existing = match self
            .inner
            .bot
            .scheduled_tasks()
            .get_task(&args.scheduled_task_id)
        {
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
        match self.inner.bot.scheduled_tasks().update_task(req) {
            Ok(view) => SurfaceResult::ok(view),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// The [McpHost::schedule_delete] effect.
    pub(super) async fn mcp_schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delete(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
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

        let deleted = (self.inner.bot.scheduled_tasks())
            .delete_task_with_wakes(&args.scheduled_task_id, Some(&caller_project_id));
        // The fence goes first: a purge asks the bound thread's actor, which may be this caller.
        drop(fenced);
        match deleted {
            Ok(Some(wakes)) => {
                (self.inner.bot.scheduled_tasks())
                    .purge_wakes(self, &args.scheduled_task_id, wakes)
                    .await;
                SurfaceResult::ok(json!({
                    "scheduledTaskId": args.scheduled_task_id,
                    "deleted": true,
                }))
            }
            Ok(None) => err(
                ErrorCode::NotFound,
                "scheduled_task_not_found",
                format!("scheduled task '{}' not found", args.scheduled_task_id),
            ),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// The [McpHost::schedule_run] effect.
    pub(super) async fn mcp_schedule_run(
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
            .bot
            .scheduled_tasks()
            .run_now(self, &args.task_id, Some(&caller_project_id))
            .await
        {
            Ok(outcome) => SurfaceResult::ok(outcome.to_mcp_json()),
            Err(e) => schedule_error_to_surface(e),
        }
    }
}
