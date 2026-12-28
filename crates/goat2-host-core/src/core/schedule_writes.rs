//! Scheduled-task writes shared by the schedule.* MCP tools and a peer's schedule reads and writes on this
//! machine (remote dispatch): create, update and delete as a given creator, and their refusals.

use goat2_contracts::ThreadId;
use serde_json::json;

use crate::api::{ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::core::peer_exec::err;
use goat2_host_ports::core::mcp_ops::{
    convert_notification_policy, convert_schedule_trigger, normalize_runtime_mode,
    runtime_mode_rank, schedule_error_to_surface,
};
pub use goat2_host_ports::core::mcp_ops::{
    peer_schedule_webhook_refusal, schedule_create_refusal, schedule_update_refusal,
};
use goat2_host_ports::core::mcp_ops::{schedule_update_trigger, webhook_routing_patch};
use goat2_host_ports::scheduled_tasks::derive_schedule_title;

impl Host {
    fn bot_binding(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| self.is_bot_conversation(&ThreadId::new(id.trim())))
    }

    // Synchronous schedule effects from MCP hold the calling run's fence. A
    // bot's own run already holds the transfer guard. A peer owns an outer
    // write for the same operation before calling into the synchronous path.
    fn schedule_ticket(
        &self,
        protected: bool,
        caller: Option<&ThreadId>,
    ) -> Result<Option<crate::bot::runtime::BotWrite>, crate::scheduled_tasks::ScheduleError> {
        use crate::bot::runtime::BotWrite;
        use crate::scheduled_tasks::ScheduleError;
        if !protected {
            return Ok(None);
        }
        if let Some(write) = BotWrite::current(self) {
            return Ok(Some(write));
        }
        let ticket = BotWrite::admit(self).map_err(ScheduleError::PermissionDenied)?;
        if self.hub_managed() {
            let thread = caller
                .filter(|thread| {
                    self.is_bot_conversation(thread)
                        && self
                            .runtime_of(thread)
                            .is_some_and(|rt| rt.active_run.is_some())
                })
                .ok_or_else(|| {
                    ScheduleError::PermissionDenied(
                        "Bot schedules require an admitted Hub write".into(),
                    )
                })?;
            crate::bot::output_still_valid(self, thread)
                .map_err(ScheduleError::PermissionDenied)?;
        }
        Ok(Some(ticket))
    }

    async fn peer_schedule_effect(
        &self,
        id: &str,
        effect: impl std::future::Future<Output = SurfaceResult>,
    ) -> SurfaceResult {
        let task = match self.scheduled_tasks().get_task(id) {
            Ok(task) => task,
            Err(error) => return schedule_error_to_surface(error),
        };
        if !self.bot_binding(task.as_ref().and_then(|t| t.bound_thread_id.as_deref())) {
            return effect.await;
        }
        let write = match self.bot_runtime().begin_bot_write(self).await {
            Ok(write) => write,
            Err(why) => return err(ErrorCode::FailedPrecondition, "brain_fenced", why),
        };
        let outcome = write.scope(self, effect).await;
        match write.finish(self).await {
            Ok(()) => outcome,
            Err(why) => err(ErrorCode::Unavailable, "unknown_outcome", why),
        }
    }

    /// A full peer's schedule read here (remote host MCP parity Slice 2): `schedule.list` of
    /// `projectId` or of every project, `schedule.delivery_list` of any task, `scheduler.status`.
    pub async fn peer_schedule_read(&self, path: &str, args: serde_json::Value) -> SurfaceResult {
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
                            let seen: Vec<_> =
                                deliveries.into_iter().map(|d| d.for_agent()).collect();
                            SurfaceResult::ok(json!({ "deliveries": seen }))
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
    /// caller's mode; `schedule.delete` and `schedule.run` (full access only) reach any project, as a full peer
    /// reads them all.
    pub async fn peer_schedule_write(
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
                if let Some(refused) = schedule_create_refusal(&a)
                    .or_else(|| peer_schedule_webhook_refusal(Some(&a.schedule)))
                {
                    return refused;
                }
                let id = a
                    .project_id
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let project = match self.schedule_project(&id) {
                    Ok(project) => project,
                    Err(refused) => return *refused,
                };
                let creator = ScheduleCreator {
                    model_selection: project.default_model_selection,
                    runtime_mode: Some(ceiling),
                    ..Default::default()
                };
                match self.schedule_create_as(a, id, None, creator) {
                    Ok(view) => SurfaceResult::ok(view),
                    Err(e) => schedule_error_to_surface(e),
                }
            }
            "schedule.update" => match serde_json::from_value::<s::ScheduleUpdateArgs>(args) {
                Ok(a) => match schedule_update_refusal(&a)
                    .or_else(|| peer_schedule_webhook_refusal(a.schedule.as_ref()))
                {
                    Some(refused) => refused,
                    None => {
                        self.peer_schedule_effect(&a.scheduled_task_id.clone(), async {
                            self.schedule_update_as(a, None, ceiling, None, false)
                        })
                        .await
                    }
                },
                Err(e) => invalid(e),
            },
            "schedule.delete" => match serde_json::from_value::<s::ScheduleDeleteArgs>(args) {
                Ok(a) => match s::validate_delete(&a) {
                    Ok(()) => {
                        self.peer_schedule_effect(&a.scheduled_task_id, async {
                            let deleted = (self.inner.bot.scheduled_tasks())
                                .delete_task_with_wakes(&a.scheduled_task_id, None, |task| {
                                    allow_agent_delete(task, false)
                                });
                            self.schedule_deleted(&a.scheduled_task_id, deleted).await
                        })
                        .await
                    }
                    Err(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
                },
                Err(e) => invalid(e),
            },
            // As `schedule.run` here: full access only, any project (a full peer reads them all). The run itself
            // keeps the mode the task was made with.
            "schedule.run" => match serde_json::from_value::<s::ScheduleRunArgs>(args) {
                Ok(a) => match s::validate_run(&a) {
                    Ok(()) if ceiling != goat2_contracts::RuntimeMode::FullAccess => err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "schedule.run requires full-access runtime mode",
                    ),
                    Ok(()) => match self.run_scheduled_task_now(&a.task_id, None).await {
                        Ok(outcome) => SurfaceResult::ok(outcome.to_mcp_json()),
                        Err(e) => schedule_error_to_surface(e),
                    },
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

    /// The project a schedule names, as registered on this machine.
    pub fn schedule_project(
        &self,
        id: &str,
    ) -> Result<goat2_contracts::Project, Box<SurfaceResult>> {
        let projects = (self.inner.forge.projects().as_ref())
            .map_err(|why| Box::new(crate::mcp::remote_dispatch::projects_unavailable(why)))?;
        (projects.get(&goat2_contracts::ProjectId::new(id), false)).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "project_not_found",
                format!("project '{id}' not found"),
            ))
        })
    }

    /// Stores a scheduled task of `project_id` whose runs use `creator` (model, runtime mode,
    /// folder), bound to `bound_thread_id` or a fresh thread per run: the local `schedule.create`
    /// and a full peer's ([Host::peer_schedule_write]) build the same request.
    pub fn schedule_create_as(
        &self,
        args: goat2_host_ports::mcp::schedule::ScheduleCreateArgs,
        project_id: String,
        bound_thread_id: Option<String>,
        creator: ScheduleCreator,
    ) -> Result<goat2_host_ports::scheduled_tasks::TaskView, crate::scheduled_tasks::ScheduleError>
    {
        args.require_gate_script_mode(creator.runtime_mode.as_ref())?;
        let title = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| derive_schedule_title(&args.prompt));
        let (schedule, webhook_secret, webhook_signature_secret_ref) =
            convert_schedule_trigger(&args.schedule);
        let webhook_routing = webhook_routing_patch(&args.schedule).and_then(|p| p.apply(None));
        let expires_at_ms = args.expires_at_ms();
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
            fresh_session: args.fresh_session == Some(true),
            schedule,
            notification_policy: policy,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_model_selection: creator.model_selection,
            creator_runtime_mode: creator.runtime_mode,
            creator_cwd: creator.cwd,
            creator_project_id: creator.project_id,
            gate_script: args.gate_script,
            gate_timeout_ms: args.gate_timeout_ms,
            webhook_routing,
            expires_at_ms,
        };
        let thread = req.bound_thread_id.as_deref().map(ThreadId::new);
        let _ticket = self.schedule_ticket(
            self.bot_binding(req.bound_thread_id.as_deref()),
            thread.as_ref(),
        )?;
        self.inner.bot.scheduled_tasks().create_task(req)
    }

    /// Changes a scheduled task for a caller in `caller_mode`: the local `schedule.update` (its
    /// `project` and its thread to bind) or a full peer's (any project, nothing to bind).
    /// `person_asked`: the person asked for it in the main bot's chat, which a routine started by a
    /// webhook or an app event needs.
    pub fn schedule_update_as(
        &self,
        args: goat2_host_ports::mcp::schedule::ScheduleUpdateArgs,
        project: Option<String>,
        caller_mode: goat2_contracts::RuntimeMode,
        bind_to: Option<&ThreadId>,
        person_asked: bool,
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
        if let Err(e) = existing.check_caller(project.as_deref()) {
            return schedule_error_to_surface(e);
        }
        if args.bind_to_current_thread == Some(true)
            && project.as_ref().is_some_and(|p| &existing.project_id != p)
        {
            return bind_across_projects_refusal();
        }
        if args.prompt.is_some()
            && let Some(author) = bind_to
            && args.bind_to_current_thread != Some(true)
            && existing.bound_thread_id.as_deref() != Some(author.as_str())
            && let Some(refused) = self.routine_text_refusal(author)
        {
            return refused;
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

        if let Err(msg) = args.check_gate_script_mode(&caller_mode) {
            return err(ErrorCode::PermissionDenied, "not_allowed", msg);
        }
        if args.mutates_execution()
            && runtime_mode_rank(&caller_mode) < runtime_mode_rank(&effective_mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "caller runtime mode cannot modify a higher-privilege scheduled task",
            );
        }

        let expires_at_ms = args.expires_at_ms();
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

        let trigger = schedule_update_trigger(args.schedule.as_ref(), &existing.schedule);
        let req = crate::scheduled_tasks::UpdateTaskRequest {
            id: args.scheduled_task_id,
            caller_project_id: Some(caller_project_id),
            title,
            prompt: args.prompt,
            enabled: args.enabled,
            bound_thread_id,
            fresh_session: args.fresh_session,
            schedule: trigger.schedule,
            notification_policy: args.notification_policy.map(convert_notification_policy),
            preserve_webhook_filters: trigger.preserve_webhook_filters,
            preserve_webhook_dedupe: trigger.preserve_webhook_dedupe,
            webhook_secret: trigger.webhook_secret,
            webhook_signature_secret_ref: trigger.webhook_signature_secret_ref,
            creator_runtime_mode: updated_creator_runtime_mode,
            gate_script: args.gate_script,
            gate_timeout_ms: args.gate_timeout_ms,
            webhook_routing_patch: trigger.webhook_routing_patch,
            expires_at_ms,
            ..Default::default()
        };
        let protected = self.bot_binding(existing.bound_thread_id.as_deref())
            || self.bot_binding(req.bound_thread_id.as_ref().and_then(|id| id.as_deref()));
        let _ticket = match self.schedule_ticket(protected, bind_to) {
            Ok(ticket) => ticket,
            Err(error) => return schedule_error_to_surface(error),
        };
        // The stored kind is read under the store lock: it may have changed since the caller was checked.
        let saved = (self.inner.bot.scheduled_tasks()).update_task_checked(req, |stored, req| {
            allow_agent_update(stored, req, person_asked)
        });
        match saved {
            Ok(view) => SurfaceResult::ok(view),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    /// The answer to a scheduled task's deletion; wakes its open runs' threads.
    pub async fn schedule_deleted(
        &self,
        id: &str,
        deleted: Result<
            Option<crate::scheduled_tasks::runner::ScheduleWakes>,
            crate::scheduled_tasks::ScheduleError,
        >,
    ) -> SurfaceResult {
        match deleted {
            Ok(Some(wakes)) => {
                self.purge_scheduled_task_wakes(id, wakes).await;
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
}

pub use goat2_host_ports::scheduled_tasks::agent_rules::*;

/// A task of one project never posts into the calling thread of another, at creation or by a change.
pub fn bind_across_projects_refusal() -> SurfaceResult {
    err(
        ErrorCode::InvalidRequest,
        "invalid_params",
        "bindToCurrentThread cannot be true when targeting another project",
    )
}

/// What a scheduled task keeps of who makes it: the model, runtime mode and folder of its runs
/// (no folder: the project's), and the project it is made from.
#[derive(Default)]
pub struct ScheduleCreator {
    pub model_selection: Option<goat2_contracts::ModelSelection>,
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    pub cwd: Option<String>,
    pub project_id: Option<String>,
}
