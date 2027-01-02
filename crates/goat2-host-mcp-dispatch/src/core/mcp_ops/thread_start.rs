//! thread.start: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;
use crate::mcp::remote_dispatch::local_depth;

impl McpSurface {
    /// The [McpHost::thread_start] effect.
    pub(super) async fn mcp_thread_start(
        &self,
        caller: &Caller,
        args: ThreadStartMcpInput,
    ) -> SurfaceResult {
        if args.interaction_mode == Some(goat2_contracts::ChildInteractionMode::Plan)
            && !self.options().plan_mode_enabled
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Plan mode is not enabled",
            );
        }
        if args.mode == Some(StartMode::Wait)
            && crate::mcp::code_run::current_active_code_cell().is_some()
        {
            return err(
                ErrorCode::InvalidRequest,
                "wait_forbidden",
                "mode 'wait' is forbidden for thread.start inside an active goat_run code cell; use mode 'async' and let GOAT wake you.",
            );
        }
        if caller.kind == ThreadKind::Worker {
            return err(
                ErrorCode::PermissionDenied,
                "depth_limit",
                "a worker thread cannot start children (depth 1)",
            );
        }
        if crate::bot::registry::bot_of_thread(self, &caller.thread_id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before starting a thread",
            );
        }
        if args.task.trim().is_empty() {
            return err(ErrorCode::InvalidRequest, "invalid_params", "task is empty");
        }
        if args.task.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB",
            );
        }
        // The parent's `child.started` and the child's first input each carry the task as one
        // JSON log line: a task the log cannot take is refused before anything is made, where it
        // used to leave a child half made (GOAT 1 #3599, P0-03.3 orphaned children).
        let first_text = task_with_role_prefix(&args.task, args.role);
        // The key names the child in `child.started` (`by_item_id`), escaped like the task.
        let key_room = args.client_request_id.as_deref().map_or(0, |key| {
            serde_json::to_vec(key).map_or(BLOB_THRESHOLD_BYTES, |line| line.len())
        });
        if [args.task.as_str(), first_text.as_str()]
            .into_iter()
            .any(|text| {
                serde_json::to_vec(text).map_or(true, |line| {
                    line.len() + key_room + TASK_LOG_LINE_ROOM > BLOB_THRESHOLD_BYTES
                })
            })
        {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB once written to the log (quotes, backslashes and control characters count twice or more)",
            );
        }
        // S1b: refuse a kind from a caller that is not a bot's thread before anything starts.
        // A continued round keeps the kind its child recorded when it was created.
        let caller_card = self.store().card(&caller.thread_id);
        let bot_work_kind = match crate::core::commands::bot_work_kind_for(
            caller_card
                .as_ref()
                .is_some_and(|card| crate::core::commands::is_bot_work_caller(self, card)),
            args.bot_work_kind,
            args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree),
        ) {
            Ok(kind) => kind,
            Err(message) => return err(ErrorCode::InvalidRequest, "invalid_params", message),
        };
        if let Some(continue_from) = args.continue_from.clone() {
            return self.continue_child_round(caller, args, continue_from).await;
        }
        if let Some(machine) = args.machine.as_ref()
            && let Some(peer_host) =
                crate::mcp::remote_dispatch::resolve_target_machine(self, machine)
        {
            let target = args.target.map(|t| crate::api::TaskCreateTarget {
                host: None,
                provider_instance_id: t.provider_instance_id,
                driver: t.driver,
                model: t.model,
                options: t.options,
            });
            return crate::mcp::remote_dispatch::task_create(
                self,
                self,
                caller,
                crate::api::TaskCreateArgs {
                    capabilities: args.capabilities,
                    interaction_mode: args.interaction_mode,
                    task: args.task,
                    title: args.title,
                    cwd: args.cwd,
                    host: Some(peer_host),
                    model: args.model,
                    target,
                    runtime_mode: args.runtime_mode,
                    role: args.role,
                    continue_from: None,
                    isolation: args.isolation,
                    workspace_strategy: None,
                    mode: args.mode,
                    timeout_ms: args.timeout_ms,
                    client_request_id: args.client_request_id,
                    machine: args.machine,
                    bot_work_kind: args.bot_work_kind,
                    attachments: args.attachments,
                },
            )
            .await;
        }
        // Every attachment is admitted before anything is made (lane AT).
        // A refusal waits until a first input must be sent: a replay of a start that already sent
        // its task answers as before even when a file has moved since.
        let mut admitted = Some(
            crate::mcp::agent_attachments::admit_for_caller(
                self,
                caller,
                args.attachments.as_deref(),
            )
            .await,
        );
        // Probe outside the run fence; resolve and validate the selection again inside it.
        if let Some(parent) = self.store().card(&caller.thread_id)
            && let Ok(mode) = crate::core::child_interaction_mode(
                self.is_thread_in_plan_mode(&parent.id),
                args.interaction_mode,
                "Child task",
            )
            && let Ok(selection) = child_selection(self, &parent, &args, false)
        {
            let _ = crate::core::check_child_plan_support(self, &selection, &mode).await;
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // A key names the child: a retry, also after a host restart, finds the same thread.
        let child_id = args.client_request_id.as_deref().map(|key| {
            ThreadId::new(format!(
                "thr_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "thread.start", key])
            ))
        });
        if let Some(existing) = child_id.as_ref().and_then(|id| self.store().card(id)) {
            if let Some(requested) = args.capabilities {
                let saved = crate::bot::capabilities::stored_spawn_ceiling(self, &existing.id)
                    .unwrap_or(goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES);
                if !saved.is_subset_of(requested) {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_conflict",
                        "The existing child has a wider capability ceiling than this request.",
                    );
                }
            }
            let Some(parent) = self.store().card(&caller.thread_id) else {
                return internal("caller thread missing");
            };
            let parent_is_plan = self.is_thread_in_plan_mode(&parent.id);
            if parent_is_plan {
                if !crate::core::is_plan_mode_card(&existing) {
                    return crate::core::interaction_mode_escalation_denied_error("Child task");
                }
                if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree) {
                    return crate::core::plan_mode_read_only_error("thread.start (worktree)");
                }
            }
            if let Err(e) = crate::core::child_interaction_mode(
                parent_is_plan,
                args.interaction_mode,
                "Child task",
            ) {
                return *e;
            }
            // A crash may have stopped an earlier attempt between its steps (child created,
            // workspace bound, parent `child.started`, child's first input). Finish the missing
            // ones before answering, so a retry never reports a start that did not happen.
            //
            // A child slot of this parent is held while deciding: the orphan watchdog leaves a
            // child alone while its parent has a start in flight, so it cannot settle this child
            // between the reads below and the first input (P0-03.3). A full budget only refuses
            // when the input still has to be sent.
            let held = self.reserve_child(&caller.thread_id);
            let parent_log = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines,
                Err(e) => return *e,
            };
            #[cfg(test)]
            crate::core::commands::pause_test_memory(&format!(
                "thread-start-replay:{}",
                existing.id
            ))
            .await;
            let recorded = parent_log.iter().any(|l| {
                matches!(&l.event, LogEvent::ChildStarted(c) if c.child_thread_id == existing.id)
            });
            let start_key = format!("mcp:{}:start", existing.id);
            let input = match self.input_with_key(&existing.id, &start_key).await {
                Ok(input) => input,
                Err(e) => return *e,
            };
            // A child that never got its task and was settled `not_started` (by the parent's
            // report, or by its own failed preparation with no input ever accepted: the orphan
            // watchdog, a restart) is dead: the replay answers that and sends nothing into it
            // (GOAT 1 records the failed attempt, `Orchestrator.ts:9160-9253`).
            if input.is_none()
                && let Some(answer) = settled_not_started(self, &parent_log, &existing.id)
            {
                return SurfaceResult::ok(json!({
                    "started": started_json(&existing, None),
                    "deduplicated": true,
                    "released": "completed",
                    "result": outcome_json(&answer),
                }));
            }
            // A bot's child that still has to get its task takes a lane of the bot's work ledger
            // first (GOAT2_BOT_WATCHDOG), unless it holds one: a replay never bypasses it.
            let mut lane = if input.is_none() {
                match crate::bot::work_ledger::admit_replayed_child(
                    self,
                    &caller.thread_id,
                    &existing,
                    &args.task,
                    args.client_request_id.as_deref(),
                ) {
                    Ok(lane) => lane,
                    Err(answer) => return *answer,
                }
            } else {
                None
            };
            // A child slot is held before anything is written: a full budget refuses the retry
            // with nothing registered, never a registered child with no task.
            let reservation = if input.is_none() {
                let Some(reservation) = held else {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                };
                Some(reservation)
            } else {
                drop(held);
                None
            };
            let mut completed = Vec::new();
            if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
                && existing.workspace.is_none()
            {
                let parent_card = self.store().card(&caller.thread_id);
                let strategy = child_worktree_strategy(parent_card.as_ref());
                if let Err(e) = crate::worktree::wiring::record_workspace(self, &existing, strategy)
                {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return internal(e);
                }
            }
            if !recorded {
                let by_item_id = existing
                    .parent
                    .as_ref()
                    .map(|p| p.by_item_id.clone())
                    .unwrap_or_else(|| ItemId::new(format!("mcp:{}:thread.start", caller.run_id)));
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::ChildStarted(ChildStarted {
                        child_thread_id: existing.id.clone(),
                        task: args.task.clone(),
                        by_item_id,
                    })],
                ) {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return internal(e);
                }
                completed.push("child.started");
            }
            if input.is_none() {
                let _reservation = reservation;
                let first = NewInput {
                    context_records: Vec::new(),
                    caller_run: None,
                    from: InputSource::System,
                    created_by: Some(goat2_contracts::Actor::Agent),
                    sender_thread_id: Some(caller.thread_id.clone()),
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    text: task_with_role_prefix(&args.task, args.role),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: start_key,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                };
                if let Some(lane) = lane.as_mut() {
                    lane.sending();
                }
                let files = match admitted.take() {
                    Some(Ok(files)) => files,
                    Some(Err(refusal)) => {
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return refusal;
                    }
                    None => Vec::new(),
                };
                let attachments =
                    match upload_start_attachments(self, caller, &existing.id, files).await {
                        Ok(attachments) => attachments,
                        Err(refusal) => {
                            if let Some(lane) = lane {
                                lane.failed();
                            }
                            return refusal;
                        }
                    };
                self.screen_state().record_pending_dispatched_input(
                    &existing.id,
                    &first.client_request_id,
                    &caller.thread_id,
                    &caller.run_id,
                    self.store().last_seq(&caller.thread_id),
                );
                match crate::mcp::agent_attachments::deliver(
                    self,
                    &existing.id,
                    first,
                    attachments,
                    crate::mcp::agent_attachments::Delivery::Input,
                )
                .await
                {
                    Ok(_) => {}
                    Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return refusal;
                    }
                    Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                        record_child_not_started(self, &caller.thread_id, &existing, &r.message);
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return internal(r.message);
                    }
                }
                if let Some(lane) = lane {
                    lane.started();
                }
                completed.push("first input");
            }
            // The child's own engine, as a new start reports it (C5-41 started metadata).
            let started = started_json(&existing, None);
            if args.mode != Some(StartMode::Wait) {
                return SurfaceResult::ok(json!({
                    "started": started,
                    "deduplicated": true,
                    "completedSteps": completed,
                }));
            }
            // A wait-mode retry keeps wait-mode semantics: this run owns the child (Stop
            // cascades to it) and the call waits for its result like the first attempt.
            self.record_wait_mode(&caller.run_id, &existing.id);
            drop(fenced);
            // Clamped like a new start's wait (C5-41).
            let waited = self
                .wait_child(
                    caller,
                    &existing.id,
                    args.timeout_ms.map(|ms| ms.min(60_000)),
                )
                .await;
            return match waited {
                SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                    value: json!({
                        "started": started,
                        "deduplicated": true,
                        "completedSteps": completed,
                        "wait": value,
                    }),
                    meta,
                    images: Vec::new(),
                },
                other => other,
            };
        }
        // Held until the child's first input made it busy, so parallel starts cannot pass the cap.
        let Some(parent_card) = self.store().card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let Some(depth) = local_depth::child_depth(self, &parent_card) else {
            return local_depth::refusal();
        };
        let parent_is_plan = self.is_thread_in_plan_mode(&parent_card.id);
        // A new child: an attachment that cannot be sent refuses the start before it is made.
        if let Some(Err(refusal)) = admitted.take_if(|a| a.is_err()) {
            return refusal;
        }
        let child_interaction_mode = match crate::core::child_interaction_mode(
            parent_is_plan,
            args.interaction_mode,
            "Child task",
        ) {
            Ok(mode) => mode,
            Err(e) => return *e,
        };
        if parent_is_plan
            && args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
        {
            return crate::core::plan_mode_read_only_error("thread.start (worktree)");
        }
        let selection = match child_selection(self, &parent_card, &args, false) {
            Ok(selection) => selection,
            Err(e) => return *e,
        };
        let instance = selection.instance_id.as_str();
        if let Err(held) = self.provider_registry().check_not_held(instance).await {
            return crate::mcp::remote_dispatch::account_refused(held);
        }
        // v1 task.create runtimeMode: a child never runs above this thread (an unknown mode on
        // either side counts as above). v1 resolveRuntimeMode, OrchestratorMcpService.ts:409-440.
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&parent_card.engine.runtime_mode, mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Child runtime mode {} is broader than parent mode {}.",
                    mode.as_str(),
                    parent_card.engine.runtime_mode.as_str()
                ),
            );
        }
        if let Err(error) =
            crate::core::check_child_plan_support_now(self, &selection, &child_interaction_mode)
        {
            return *error;
        }
        let is_named = args.cwd.is_some();
        let child_cwd = match args.cwd.clone() {
            Some(explicit) => explicit,
            None => match crate::worktree::wiring::resolve_thread_cwd(&parent_card).await {
                Ok(cwd) => cwd,
                Err(e) => return err(ErrorCode::Unavailable, "worktree_missing", e.to_string()),
            },
        };
        let guarded = crate::mcp::fenced_paths::fenced(caller);
        let checked =
            crate::mcp::fenced_paths::new_work_folder(guarded.as_ref(), child_cwd.clone()).await;
        let child_cwd = match checked {
            Ok(real) if is_named => real,
            // The parent's own folder keeps its name.
            Ok(_) => child_cwd,
            Err(refused) => return *refused,
        };
        if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree) {
            let root = goat2_host_worktree::home_path::expand_home_path(&child_cwd);
            if let Err(e) = crate::worktree::preflight::check_repository(
                &crate::worktree::git::Git::default(),
                &root,
                "workspace",
            )
            .await
            {
                return goat2_host_ports::core::worktree_folder::worktree_task_repository_refusal(
                    e, &root,
                );
            }
        }
        if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
            return refused;
        }
        let title = args
            .title
            .clone()
            .unwrap_or_else(|| clamp_chars(args.task.lines().next().unwrap_or("Task").trim(), 80));
        // A bot's own delegation (GOAT2_BOT_WATCHDOG, on by default): its work ledger decides first
        // (STOPPED_AGAIN, JOINED_NOTE, fan-out pause). The lane is freed on any
        // return before the child accepted its task.
        let mut lane = match crate::bot::work_ledger::admit_child_start(
            self,
            &caller.thread_id,
            &title,
            &args.task,
            args.client_request_id.as_deref(),
        ) {
            Ok(lane) => lane,
            Err(answer) => return *answer,
        };
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                format!(
                    "this thread already runs {} children; wait for one to finish",
                    self.options().max_children
                ),
                true,
            );
        };
        let Some(parent) = self.store().card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.start:{}",
            caller.run_id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        let child_root = goat2_host_worktree::home_path::expand_home_path(&child_cwd);
        // An explicit cwd files the child under the project that holds it (MCP-T3 S6).
        let child_project =
            match crate::mcp::remote_dispatch::place_project(self, None, args.cwd.as_deref()) {
                Ok(None) if args.cwd.is_none() => parent.project_id.clone(),
                Ok(placed) => placed,
                Err(refused) => return *refused,
            };
        let child_strategy = (args.isolation
            == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree))
        .then(|| (child_root.as_path(), child_worktree_strategy(Some(&parent))));
        let capability_fence = self.secrets_state().memory().send_fence_read().await;
        // Detaching an idle worker promotes it to a user thread. Keep its
        // creation depth even after its visible parent link is gone.
        let child_id = child_id.unwrap_or_else(|| ThreadId::new(new_id("thr")));
        let depth_reservation = match local_depth::reserve(self, &child_id, depth) {
            Ok(guard) => guard,
            Err(error) => return *error,
        };
        let child = match crate::core::commands::create_thread_with_workspace_and_capabilities(
            self,
            Some(child_id),
            NewThread {
                project_id: child_project,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title,
                bot_id: parent.bot_id.clone(),
                parent: Some(ParentRef::new(caller.thread_id.clone(), by_item_id.clone())),
                launched_by: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: Some(child_interaction_mode),
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection,
                    runtime_mode: crate::core::commands::start_runtime_mode(
                        args.runtime_mode.clone(),
                        Some(&parent.engine.runtime_mode),
                    ),
                    cwd: child_cwd,
                },
                bot_work_kind,
            },
            child_strategy,
            args.capabilities,
        ) {
            Ok(card) => card,
            Err(e) => return internal(e),
        };
        drop(depth_reservation);
        drop(capability_fence);
        if let Some(lane) = lane.as_mut() {
            lane.bind(&child.id);
        }
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.id.clone(),
                task: args.task.clone(),
                by_item_id,
            })],
        ) {
            if let Some(lane) = lane {
                lane.failed();
            }
            return internal(e);
        }
        if self
            .bot_state()
            .scheduled_tasks()
            .is_scheduled_task_origin(&self.0, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.bot_state()
                .scheduled_tasks()
                .mark_scheduled_descendant(child.id.clone());
        }
        let wait = args.mode == Some(StartMode::Wait);
        // Register the waiter before the child can finish; the run owns this child as a
        // wait-mode child until it ends, even if the wait times out.
        let rx = wait.then(|| {
            self.record_wait_mode(&caller.run_id, &child.id);
            let (guard, promotion) = self.register_inflight_wait(
                &caller.thread_id,
                &caller.run_id,
                crate::core::wait_promotion::InflightWaitKind::StartWait,
                Some(&child.id),
            );
            (
                self.add_waiter_with_detached(
                    &child.id,
                    &caller.thread_id,
                    caller.run_id.clone(),
                    guard.detached_flag(),
                    false,
                ),
                guard,
                promotion,
            )
        });
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: task_with_role_prefix(&args.task, args.role),
            attachments: Vec::new(),
            mode: None,
            client_request_id: format!("mcp:{}:start", child.id),
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        // Never fires for a child made above: bot_of_thread matches a bot's session thread
        // (bot/registry.rs), and a new Worker child is none. Kept as is (coordinator).
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            if let Some(lane) = lane {
                lane.failed();
            }
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if let Some(lane) = lane.as_mut() {
            lane.sending();
        }
        let attachments = match upload_start_attachments(
            self,
            caller,
            &child.id,
            match admitted.take() {
                Some(Ok(files)) => files,
                _ => Vec::new(),
            },
        )
        .await
        {
            Ok(attachments) => attachments,
            Err(refusal) => {
                // Left unstarted: a retry with the same key replays the start and sends again.
                if let Some(lane) = lane {
                    lane.failed();
                }
                return refusal;
            }
        };
        self.screen_state().record_pending_dispatched_input(
            &child.id,
            &input.client_request_id,
            &caller.thread_id,
            &caller.run_id,
            self.store().last_seq(&caller.thread_id),
        );
        match crate::mcp::agent_attachments::deliver(
            self,
            &child.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::Input,
        )
        .await
        {
            Ok(_) => {}
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                // Left unstarted: a retry with the same key replays the start and sends again.
                if let Some(lane) = lane {
                    lane.failed();
                }
                return refusal;
            }
            Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                record_child_not_started(self, &caller.thread_id, &child, &r.message);
                if let Some(lane) = lane {
                    lane.failed();
                }
                return internal(r.message);
            }
        }
        if let Some(lane) = lane {
            lane.started();
        }
        drop(reservation);
        drop(fenced);
        let started = started_json(
            &child,
            Some(if wait {
                StartMode::Wait
            } else {
                StartMode::Async
            }),
        );
        let Some((rx, _guard, promotion)) = rx else {
            return SurfaceResult::ok(json!({
                "started": started,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.options().max_wait;
        // C5-41: a wait above 60000 ms is clamped, never refused.
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms.min(60_000)).min(max));
        let mut result = self
            .wait_started_child(caller, &child.id, timeout, rx, promotion)
            .await;
        if let SurfaceResult::Ok { value, .. } = &mut result {
            value["started"] = started;
        }
        result
    }
}
