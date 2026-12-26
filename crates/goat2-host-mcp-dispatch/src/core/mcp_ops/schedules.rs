//! report_result and the schedule writes: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;
use crate::bot::runtime::RoutineChange;
use crate::core::scope_ceiling::{self, TaskReach};
use crate::scheduled_tasks::scope::creator_folder;

impl McpSurface {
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

    /// Spend a webhook signature's `secretRef` (from `goat_handoff_create`) into the inline
    /// secret the save registers with the gateway: the ref is used once, by this save, and the
    /// value never reaches the model or the schedule database.
    async fn spend_schedule_secret_ref(
        &self,
        caller: &Caller,
        trigger: Option<&mut crate::mcp::schedule::ScheduleTriggerInput>,
    ) -> Result<(), SurfaceResult> {
        let Some(Some(sig)) = trigger
            .and_then(|t| t.signature.as_mut())
            .map(Option::as_mut)
        else {
            return Ok(());
        };
        let Some(secret_ref) = sig.secret_ref.take().filter(|r| !r.trim().is_empty()) else {
            return Ok(());
        };
        let Some(secrets) = self.secret_requests() else {
            return Err(err(
                ErrorCode::Unavailable,
                "secrets_unavailable",
                "SecretRequests service is not available on this host.",
            ));
        };
        let secret_ref = goat2_host_secrets::requests::SecretRef::new(secret_ref);
        match secrets
            .consume_provider_auth_secret_if(&secret_ref, &caller.thread_id, false, |val| {
                let t = val.trim();
                if t.is_empty() || t.encode_utf16().count() > 1024 {
                    Err("the webhook signing secret is empty or longer than 1024 characters")
                } else {
                    Ok(t.to_owned())
                }
            })
            .await
        {
            Ok(value) => {
                sig.secret = Some(value);
                sig.secret_set = Some(true);
                Ok(())
            }
            Err(goat2_host_secrets::requests::UseError::Fill(msg)) => {
                Err(err(ErrorCode::InvalidRequest, "invalid_secret_value", msg))
            }
            Err(goat2_host_secrets::requests::UseError::Secret(_)) => Err(err(
                ErrorCode::InvalidRequest,
                "invalid_secret_ref",
                "signature.secretRef is unavailable, expired, or not this thread's.",
            )),
        }
    }

    /// The [McpHost::schedule_create] effect.
    pub(super) async fn mcp_schedule_create(
        &self,
        caller: &Caller,
        mut args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        if let Some(refused) = schedule_create_refusal(&args)
            .or_else(|| event_routines::inline_secret_refusal(Some(&args.schedule)))
        {
            return refused;
        }
        let event_driven = args.schedule.kind.is_event_driven();
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.create",
            None,
            true,
            event_driven,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let card = self.store().card(&caller.thread_id);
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

        let same_project = target_project_id == caller_project_id;
        // "default" is a thread without a project naming its own scope: there is no project folder.
        let project_named =
            args.project_id.is_some() && !(same_project && caller_project_id == "default");
        if project_named && let Err(refused) = self.schedule_project(&target_project_id) {
            return *refused;
        }
        if !same_project && args.bind_to_current_thread == Some(true) {
            return bind_across_projects_refusal();
        }
        let bind = args.bind_to_current_thread.unwrap_or(same_project);
        let bound_thread_id = if bind {
            Some(caller.thread_id.as_str().to_owned())
        } else {
            None
        };
        if bound_thread_id.is_none()
            && let Some(refused) = self.routine_text_refusal(&caller.thread_id)
        {
            return refused;
        }

        if let Err(refused) = scope_ceiling::refuse_wider_task(
            self,
            caller,
            TaskReach {
                bound_thread: bound_thread_id.as_deref(),
                prompt: &args.prompt,
            },
        ) {
            return refused.into();
        }

        let thread_cwd = card.as_ref().map(|c| c.resolved_cwd().to_owned());
        let creator = ScheduleCreator {
            model_selection: card.as_ref().map(|c| c.engine.model_selection.clone()),
            runtime_mode: Some(
                card.as_ref()
                    .map_or(goat2_contracts::RuntimeMode::ApprovalRequired, |c| {
                        normalize_runtime_mode(&c.engine.runtime_mode)
                    }),
            ),
            cwd: creator_folder(project_named, bind, thread_cwd),
            project_id: Some(caller_project_id),
        };
        if let Err(refused) = self
            .spend_schedule_secret_ref(caller, Some(&mut args.schedule))
            .await
        {
            return refused;
        }
        if let Some(refused) = event_routines::unknown_connection(self, Some(&args.schedule)) {
            return refused;
        }
        // Again right before the write: a message can join the run while the secret is fetched.
        if event_driven && let Err(refused) = event_routines::person_asked(self, caller) {
            return *refused;
        }
        match self.schedule_create_as(args, target_project_id, bound_thread_id, creator) {
            Ok(view) => {
                self.routine_changed(caller, &view.scheduled_task_id, RoutineChange::Created);
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::schedule_created(self, &caller.run_id);
                }
                SurfaceResult::ok(event_routines::with_notice(view))
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// The [McpHost::schedule_update] effect.
    pub(super) async fn mcp_schedule_update(
        &self,
        caller: &Caller,
        mut args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        if let Some(refused) = schedule_update_refusal(&args)
            .or_else(|| event_routines::inline_secret_refusal(args.schedule.as_ref()))
        {
            return refused;
        }
        let event_driven = (args.schedule.as_ref()).is_some_and(|t| t.kind.is_event_driven());
        let mutates_execution = args.mutates_execution();
        let change = match args.schedule {
            Some(_) => RoutineChange::Schedule,
            None => RoutineChange::Other,
        };
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.update",
            Some(&args.scheduled_task_id),
            mutates_execution,
            event_driven,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.store().card(&caller.thread_id) else {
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
        // The gate checked the task as it is; this is the task as the write leaves it.
        let bind = args.bind_to_current_thread;
        let (task_id, new_prompt) = (args.scheduled_task_id.clone(), args.prompt.clone());
        let within_limits = || {
            let task = match self.scheduled_tasks().get_task(&task_id) {
                Ok(Some(task)) => task,
                Ok(None) => return Ok(()),
                Err(_) => return scope_ceiling::refuse_unread_task(self, caller),
            };
            let stored = TaskReach::stored(&task);
            let left = TaskReach {
                bound_thread: match bind {
                    Some(true) => Some(caller.thread_id.as_str()),
                    Some(false) => None,
                    None => stored.bound_thread,
                },
                prompt: new_prompt.as_deref().unwrap_or(stored.prompt),
            };
            scope_ceiling::refuse_wider_task(self, caller, left)
        };
        if let Err(refused) = within_limits() {
            return refused.into();
        }
        if let Err(refused) = self
            .spend_schedule_secret_ref(caller, args.schedule.as_mut())
            .await
        {
            return refused;
        }
        if let Some(refused) = event_routines::unknown_connection(self, args.schedule.as_ref()) {
            return refused;
        }
        // Again right before the write: a message can join the run while the secret is fetched.
        let person_asked = event_routines::person_asked(self, caller);
        let asked = person_asked.is_ok();
        if event_driven && let Err(refused) = person_asked {
            return *refused;
        }
        // The person may have changed the task while the secret was fetched.
        if let Err(refused) = within_limits() {
            return refused.into();
        }
        let changed = self.schedule_update_as(
            args,
            Some(caller_project_id),
            caller_mode,
            Some(&caller.thread_id),
            asked,
        );
        if mutates_execution && matches!(changed, SurfaceResult::Ok { .. }) {
            self.routine_changed(caller, &task_id, change);
        }
        changed
    }

    /// What a routine sends other bots counts with the run that set it up.
    fn routine_changed(&self, caller: &Caller, task: &str, change: RoutineChange) {
        if outside_client_for_caller(caller).is_none() {
            let (thread, run) = (&caller.thread_id, &caller.run_id);
            goat2_host_bot::bot::board_collab::routine_changed(self, thread, run, task, change);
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
            false,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let caller_project_id = self
            .store()
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        let person_asked = event_routines::person_asked(self, caller).is_ok();
        let deleted = (self.bot_state().scheduled_tasks()).delete_task_with_wakes(
            &args.scheduled_task_id,
            Some(&caller_project_id),
            |task| allow_agent_delete(task, person_asked),
        );
        // The fence goes first: a purge asks the bound thread's actor, which may be this caller.
        drop(fenced);
        self.schedule_deleted(&args.scheduled_task_id, deleted)
            .await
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
            false,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.store().card(&caller.thread_id) else {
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
        self.routine_changed(caller, &args.task_id, RoutineChange::RunNow);
        drop(fenced);

        let ran = self
            .run_scheduled_task_now(&args.task_id, Some(&caller_project_id))
            .await;
        goat2_host_bot::bot::board_collab::routine_ran(self, &args.task_id);
        match ran {
            Ok(outcome) => SurfaceResult::ok(outcome.to_mcp_json()),
            Err(e) => schedule_error_to_surface(e),
        }
    }
}
