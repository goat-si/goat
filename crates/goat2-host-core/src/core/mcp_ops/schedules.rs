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
        if let Some(refused) = schedule_create_refusal(&args) {
            return refused;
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

        let creator = match card.as_ref() {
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
        match self.schedule_create_as(args, target_project_id, bound_thread_id, creator) {
            Ok(view) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::schedule_created(self, &caller.run_id);
                }
                SurfaceResult::ok(view)
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// Stores a scheduled task of `project_id` whose runs use `creator` (model, runtime mode,
    /// folder), bound to `bound_thread_id` or a fresh thread per run: the local `schedule.create`
    /// and a full peer's ([Host::peer_schedule_write]) build the same request.
    fn schedule_create_as(
        &self,
        args: crate::mcp::schedule::ScheduleCreateArgs,
        project_id: String,
        bound_thread_id: Option<String>,
        creator: ScheduleCreator,
    ) -> Result<goat2_host_ports::scheduled_tasks::TaskView, crate::scheduled_tasks::ScheduleError>
    {
        let (creator_model_selection, creator_runtime_mode, creator_cwd) = creator;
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

        let req = crate::scheduled_tasks::CreateTaskRequest {
            project_id,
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
        self.inner.bot.scheduled_tasks().create_task(req)
    }

    /// The [McpHost::schedule_update] effect.
    pub(super) async fn mcp_schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        if let Some(refused) = schedule_update_refusal(&args) {
            return refused;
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
        self.schedule_update_as(
            args,
            Some(caller_project_id),
            caller_mode,
            Some(&caller.thread_id),
        )
    }

    /// Changes a scheduled task for a caller in `caller_mode`: the local `schedule.update` (its
    /// `project` and its thread to bind) or a full peer's (any project, nothing to bind).
    fn schedule_update_as(
        &self,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
        project: Option<String>,
        caller_mode: goat2_contracts::RuntimeMode,
        bind_to: Option<&ThreadId>,
    ) -> SurfaceResult {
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
        if project.as_ref().is_some_and(|p| &existing.project_id != p) {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                format!(
                    "scheduled task '{}' belongs to a different project",
                    args.scheduled_task_id
                ),
            );
        }
        let caller_project_id = project.unwrap_or_else(|| existing.project_id.clone());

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

        let bound_thread_id = match (args.bind_to_current_thread, bind_to) {
            (None, _) => None,
            (Some(true), Some(thread)) => Some(Some(thread.as_str().to_owned())),
            (Some(true), None) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "bindToCurrentThread cannot be true on another machine: the calling thread is not there",
                );
            }
            (Some(false), _) => Some(None),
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
        self.schedule_deleted(&args.scheduled_task_id, deleted)
            .await
    }

    /// The answer to a scheduled task's deletion; wakes its open runs' threads.
    async fn schedule_deleted(
        &self,
        id: &str,
        deleted: Result<
            Option<crate::scheduled_tasks::runner::ScheduleWakes>,
            crate::scheduled_tasks::ScheduleError,
        >,
    ) -> SurfaceResult {
        match deleted {
            Ok(Some(wakes)) => {
                (self.inner.bot.scheduled_tasks())
                    .purge_wakes(self, id, wakes)
                    .await;
                SurfaceResult::ok(json!({ "scheduledTaskId": id, "deleted": true }))
            }
            Ok(None) => err(
                ErrorCode::NotFound,
                "scheduled_task_not_found",
                format!("scheduled task '{id}' not found"),
            ),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// A full peer's schedule read here (remote host MCP parity Slice 2): `schedule.list` of
    /// `projectId` or of every project, `schedule.delivery_list` of any task, `scheduler.status`.
    pub(crate) async fn peer_schedule_read(
        &self,
        path: &str,
        args: serde_json::Value,
    ) -> SurfaceResult {
        use crate::mcp::schedule as s;
        let tasks = self.inner.bot.scheduled_tasks();
        match path {
            "schedule.list" => match serde_json::from_value::<s::ScheduleListArgs>(args) {
                Ok(a) => match s::validate_list(&a)
                    .map(|()| tasks.list_tasks(a.project_id.as_deref().map(str::trim)))
                {
                    Ok(Ok(tasks)) => SurfaceResult::ok(json!({ "tasks": tasks })),
                    Ok(Err(e)) => schedule_error_to_surface(e),
                    Err(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
                },
                Err(e) => err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
            },
            "schedule.delivery_list" => {
                match serde_json::from_value::<s::ScheduleDeliveryListArgs>(args) {
                    Ok(a) => match s::validate_delivery_list(&a)
                        .map(|()| tasks.list_deliveries(&a.scheduled_task_id, None))
                    {
                        Ok(Ok(deliveries)) => {
                            SurfaceResult::ok(json!({ "deliveries": deliveries }))
                        }
                        Ok(Err(e)) => schedule_error_to_surface(e),
                        Err(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
                    },
                    Err(e) => err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
                }
            }
            // This machine's scheduler only: a peer's read never fans out to this machine's peers.
            "scheduler.status" => match serde_json::from_value::<s::SchedulerStatusArgs>(args) {
                Ok(a) => {
                    let local = Some(true);
                    s::execute_scheduler_status(self, s::SchedulerStatusArgs { local, ..a }).await
                }
                Err(e) => err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
            },
            other => err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("{other} is not a schedule read"),
            ),
        }
    }

    /// A full peer's schedule write here, its caller in runtime mode `ceiling` (remote host MCP
    /// parity Slice 2). `schedule.create` needs a project of this machine: each run is a fresh
    /// thread in its folder with its default model, at `ceiling` (what a `thread.launch` with
    /// `host` runs under). `schedule.update` keeps the local privilege rule with `ceiling` as the
    /// caller's mode; `schedule.delete` reaches any project, as a full peer reads them all.
    pub(crate) async fn peer_schedule_write(
        &self,
        path: &str,
        args: serde_json::Value,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> SurfaceResult {
        use crate::mcp::schedule as s;
        let ceiling = normalize_runtime_mode(&ceiling);
        let invalid =
            |e: serde_json::Error| err(ErrorCode::InvalidRequest, "invalid_params", e.to_string());
        match path {
            "schedule.create" => {
                let a: s::ScheduleCreateArgs = match serde_json::from_value(args) {
                    Ok(a) => a,
                    Err(e) => return invalid(e),
                };
                if let Some(refused) = schedule_create_refusal(&a) {
                    return refused;
                }
                let id = a
                    .project_id
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let project = self
                    .inner
                    .forge
                    .projects()
                    .as_ref()
                    .ok()
                    .and_then(|p| p.get(&goat2_contracts::ProjectId::new(id.as_str()), false));
                let Some(project) = project else {
                    return err(
                        ErrorCode::NotFound,
                        "project_not_found",
                        format!("project '{id}' not found"),
                    );
                };
                let creator = (
                    project.default_model_selection.clone(),
                    Some(ceiling),
                    Some(project.workspace_root.as_str().to_owned()),
                );
                match self.schedule_create_as(a, id, None, creator) {
                    Ok(view) => SurfaceResult::ok(view),
                    Err(e) => schedule_error_to_surface(e),
                }
            }
            "schedule.update" => match serde_json::from_value::<s::ScheduleUpdateArgs>(args) {
                Ok(a) => match schedule_update_refusal(&a) {
                    Some(refused) => refused,
                    None => self.schedule_update_as(a, None, ceiling, None),
                },
                Err(e) => invalid(e),
            },
            "schedule.delete" => match serde_json::from_value::<s::ScheduleDeleteArgs>(args) {
                Ok(a) => match s::validate_delete(&a) {
                    Ok(()) => {
                        let deleted = (self.inner.bot.scheduled_tasks())
                            .delete_task_with_wakes(&a.scheduled_task_id, None);
                        self.schedule_deleted(&a.scheduled_task_id, deleted).await
                    }
                    Err(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
                },
                Err(e) => invalid(e),
            },
            other => err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("{other} is not a schedule write"),
            ),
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

/// The model, runtime mode and folder a scheduled task's runs use.
type ScheduleCreator = (
    Option<goat2_contracts::ModelSelection>,
    Option<goat2_contracts::RuntimeMode>,
    Option<String>,
);

/// What `schedule.create` refuses before any gate, here and from another machine.
fn schedule_create_refusal(
    args: &crate::mcp::schedule::ScheduleCreateArgs,
) -> Option<SurfaceResult> {
    if let Err(msg) = crate::mcp::schedule::validate_create(args) {
        return Some(err(ErrorCode::InvalidRequest, "invalid_params", msg));
    }
    if args.fresh_session == Some(true) {
        return Some(err(
            ErrorCode::Unavailable,
            "not_available",
            "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
        ));
    }
    (args.schedule.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook)
        .then(webhook_unavailable)
}

/// What `schedule.update` refuses before any gate, here and from another machine.
fn schedule_update_refusal(
    args: &crate::mcp::schedule::ScheduleUpdateArgs,
) -> Option<SurfaceResult> {
    if let Err(msg) = crate::mcp::schedule::validate_update(args) {
        return Some(err(ErrorCode::InvalidRequest, "invalid_params", msg));
    }
    if args.fresh_session == Some(true) {
        return Some(err(
            ErrorCode::Unavailable,
            "not_available",
            "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
        ));
    }
    args.schedule
        .as_ref()
        .is_some_and(|s| s.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook)
        .then(webhook_unavailable)
}

fn webhook_unavailable() -> SurfaceResult {
    err(
        ErrorCode::Unavailable,
        "not_available",
        "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
    )
}
