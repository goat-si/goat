//! The task.create MCP handler and its placement admission.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// `task.create` MCP handler: local tasks delegate to `thread.start`, remote `target.host` / `host`
/// / `machine` tasks route over Pen 2 peer RPC.
/// `tools` is the MCP surface the call came in on: a local task starts through its `thread.start`.
pub async fn task_create(
    host: &Host,
    tools: &dyn crate::api::McpHost,
    caller: &Caller,
    args: TaskCreateArgs,
) -> SurfaceResult {
    if args.interaction_mode == Some(goat2_contracts::ChildInteractionMode::Plan)
        && !host.inner.opts.plan_mode_enabled
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Plan mode is not enabled",
            false,
        );
    }
    if let Err(err) = precheck_task_create(caller, &args) {
        return err;
    }
    let target_host = args.target.as_ref().and_then(|t| t.host.as_deref());
    let requested_host = args.host.as_deref().or(target_host);
    let remote_host = if requested_host.is_some() {
        match resolve_target_host(host, requested_host) {
            Ok(h) => h,
            Err(e) => return e,
        }
    } else if let Some(machine) = &args.machine {
        resolve_target_machine(host, machine)
    } else {
        None
    };

    if let Some(peer_host) = remote_host {
        if let Some(why) = crate::bot::tools::remote_refusal(host, &caller.thread_id) {
            return SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", why, false);
        }
        // A keyed task's receipt on this machine decides first, as a launch's (SentLaunch).
        let sent = match SentLaunch::check(host, caller, args.client_request_id.as_deref(), {
            let mut unkeyed = args.clone();
            unkeyed.client_request_id = None;
            args_fingerprint(&unkeyed)
        }) {
            Ok(sent) => sent,
            Err(answer) => return answer,
        };
        // Attachments (lane AT): this machine's files, admitted against this thread's boundary
        // and carried to the peer before the launch.
        let admitted = if args.attachments.as_ref().is_some_and(|a| !a.is_empty()) {
            Some(
                crate::mcp::agent_attachments::admit_for_caller(
                    host,
                    caller,
                    args.attachments.as_deref(),
                )
                .await,
            )
        } else {
            None
        };
        if args.continue_from.is_some() {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot target a remote host",
                false,
            );
        }
        if args.mode == Some(StartMode::Wait) {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "mode 'wait' is not available for remote task.create; remote completion wakes this thread asynchronously",
                false,
            );
        }
        let Some(caller_card) = host.inner.store.card(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
                false,
            );
        };
        let requires_session_caps =
            requires_remote_session_capabilities(host, Some(&caller_card), args.capabilities);
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&caller_card.engine.runtime_mode, mode)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Child runtime mode {} is broader than parent mode {}.",
                    mode.as_str(),
                    caller_card.engine.runtime_mode.as_str()
                ),
                false,
            );
        }
        if args.model.is_some()
            && args
                .target
                .as_ref()
                .and_then(|t| t.model.as_ref())
                .is_some()
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Name the model once: target.model or model",
                false,
            );
        }
        let requested_model = args
            .target
            .as_ref()
            .and_then(|t| t.model.clone())
            .or(args.model);
        let requested_instance = args
            .target
            .as_ref()
            .and_then(|t| t.provider_instance_id.clone());
        let requested_options = args
            .target
            .as_ref()
            .and_then(|t| t.options.as_ref())
            .map(options_to_vec);
        if let Some(options) = &requested_options
            && let Err(reason) = crate::bot::models::validate_persistence_options(options)
        {
            return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", reason, false);
        }
        let caller_is_plan = host.is_thread_in_plan_mode(&caller.thread_id);
        let child_interaction_mode = match crate::core::child_interaction_mode(
            caller_is_plan,
            args.interaction_mode,
            "Remote task",
        ) {
            Ok(mode) => mode,
            Err(error) => return *error,
        };
        if caller_is_plan && args.isolation == Some(ThreadStartMcpIsolation::Worktree) {
            return crate::core::plan_mode_read_only_error("task.create (worktree)");
        }
        if caller_is_plan {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "A thread in Plan mode cannot delegate work to another machine.",
                false,
            );
        }
        if caller_is_plan
            && requested_options
                .as_ref()
                .is_some_and(|opts| opts.is_empty() || crate::core::options_drop_plan_mode(opts))
        {
            return crate::core::interaction_mode_escalation_denied_error("Remote task");
        }
        let mut model_selection = crate::api::child_options::remote_child_selection(
            &caller_card.engine.model_selection,
            requested_instance,
            requested_model,
            requested_options,
        );
        if caller_is_plan {
            let effective_runtime_mode = start_runtime_mode(
                args.runtime_mode.clone(),
                Some(&caller_card.engine.runtime_mode),
            );
            let sel = model_selection
                .get_or_insert_with(|| caller_card.engine.model_selection.without_persistence());
            if !crate::core::is_plan_mode_selection(&effective_runtime_mode, sel) {
                let plan_opts = crate::core::plan_mode_options_of(&caller_card);
                if plan_opts.is_empty() {
                    return crate::core::interaction_mode_escalation_denied_error("Remote task");
                }
                let mut merged = sel.options.clone().unwrap_or_default();
                for opt in plan_opts {
                    merged.retain(|existing| existing.id != opt.id);
                    merged.push(opt);
                }
                sel.options = Some(merged);
            }
            if !crate::core::is_plan_mode_selection(&effective_runtime_mode, sel) {
                return crate::core::interaction_mode_escalation_denied_error("Remote task");
            }
        }
        let bot_work_kind = match crate::core::commands::bot_work_kind_for(
            crate::core::commands::is_bot_work_caller(host, &caller_card),
            args.bot_work_kind,
            args.isolation == Some(ThreadStartMcpIsolation::Worktree),
        ) {
            Ok(kind) => kind,
            Err(message) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    message,
                    false,
                );
            }
        };
        let workspace_strategy = match args.isolation {
            Some(ThreadStartMcpIsolation::Worktree) => Some(WorkspaceStrategy::Worktree {
                base_ref: Some(GitRefName::parse("HEAD").expect("HEAD is a valid git ref")),
                branch: None,
                start_from_origin: Some(false),
                submodules: None,
                repo_url: None,
                github_repo: None,
            }),
            Some(ThreadStartMcpIsolation::Shared) | None => None,
        };
        let title = args
            .title
            .unwrap_or_else(|| clamp_chars(args.task.lines().next().unwrap_or("Task").trim(), 80));
        let remote_task = crate::core::peer_exec::task_with_role_prefix(&args.task, args.role);
        let forwarded_runtime_mode = if caller_is_plan {
            Some(start_runtime_mode(
                args.runtime_mode.clone(),
                Some(&caller_card.engine.runtime_mode),
            ))
        } else {
            args.runtime_mode
        };
        // A bot's own delegation to another machine: its work ledger decides first (maxLanes
        // FIFO, STOPPED_AGAIN, JOINED_NOTE, fan-out pause), and the lane it holds is settled by
        // the launch's answer and then by the peer's reports (bot::work_ledger::RemoteLaneHold).
        let lane = match crate::bot::work_ledger::admit_remote_start(
            host,
            &caller.thread_id,
            &title,
            &args.task,
            args.client_request_id.as_deref(),
            &peer_host,
        ) {
            Ok(lane) => lane,
            Err(answer) => return *answer,
        };
        if let Some(sent) = &sent
            && !matches!(admitted, Some(Err(_)))
            && let Err(refused) = sent.reserve(host)
        {
            return refused;
        }
        let model_selection = match SentLaunch::pinned(sent.as_ref(), host, model_selection) {
            Ok(selection) => selection,
            Err(refused) => return refused,
        };
        let result = launch_on_remote_peer(
            host,
            caller,
            Some(&caller_card),
            caller_card.engine.runtime_mode.clone(),
            &peer_host,
            RemoteWorkKind::Task,
            title,
            None,
            args.cwd,
            None,
            model_selection,
            forwarded_runtime_mode,
            child_interaction_mode,
            workspace_strategy,
            Some(remote_task),
            true,
            ReportDeliveryMode::Wake,
            args.client_request_id,
            bot_work_kind,
            lane,
            requires_session_caps,
            admitted,
        )
        .await;
        if let Some(sent) = &sent {
            sent.record(host, &result);
        }
        return result;
    }

    // Local task.create -> delegate to existing thread_start.
    let target = args.target.map(|t| ThreadStartMcpTarget {
        provider_instance_id: t.provider_instance_id,
        model: t.model,
        options: t.options,
    });
    let role = args.role;
    let input = ThreadStartMcpInput {
        capabilities: args.capabilities,
        interaction_mode: args.interaction_mode,
        task: args.task,
        title: args.title,
        cwd: args.cwd,
        model: args.model,
        target,
        runtime_mode: args.runtime_mode,
        role,
        continue_from: args.continue_from,
        isolation: args.isolation,
        mode: args.mode.or(Some(StartMode::Async)),
        timeout_ms: args.timeout_ms,
        client_request_id: args.client_request_id,
        machine: args.machine,
        bot_work_kind: args.bot_work_kind,
        attachments: args.attachments,
    };
    let result = tools.thread_start(caller, input).await;
    let mut result = local_task_result(result, role);
    if let SurfaceResult::Ok {
        value: Value::Object(ref mut out),
        ..
    } = result
        && out.get("deduplicated").and_then(Value::as_bool) == Some(true)
        && out.get("released").is_none()
        && out.get("wait").is_none()
        && let Some(id) = out
            .get("childThreadId")
            .and_then(Value::as_str)
            .map(ThreadId::new)
        && !host.runtime_of(&id).is_some_and(|rt| rt.busy)
        && let Some(card) = host.inner.store.card(&id)
        && !matches!(card.status, ThreadStatus::Running | ThreadStatus::Queued)
        && let Some(outcome) = card.latest_run_outcome
    {
        let status = match outcome {
            // v1 records a tools-change stop as task.cancelled too (channelBotToolRevocation.ts:30).
            goat2_contracts::LatestRunOutcome::StoppedByPerson
            | goat2_contracts::LatestRunOutcome::ToolsChanged => json!("cancelled"),
            other => json!(other),
        };
        out.insert("status".into(), status);
        out.remove("next");
    }
    result
}

// v1 apps/server/src/mcp/OrchestratorMcpService.ts:1280-1294,1337-1340;
// packages/contracts/src/orchestratorMcp.ts:246-248. A local task is keyed by child thread ID.
pub(super) fn local_task_result(
    mut result: SurfaceResult,
    role: Option<goat2_contracts::ThreadStartMcpRole>,
) -> SurfaceResult {
    if let SurfaceResult::Ok {
        value: Value::Object(ref mut out),
        ..
    } = result
        && let Some(started) = out.get("started").and_then(Value::as_object).cloned()
        && let Some(id) = started.get("childThreadId").cloned()
    {
        out.insert("taskId".into(), id.clone());
        out.insert("childThreadId".into(), id);
        for key in ["link", "providerInstanceId", "model", "options"] {
            if let Some(value) = started.get(key) {
                out.insert(key.into(), value.clone());
            }
        }
        if let Some(role) = role {
            out.insert("role".into(), json!(role));
        }
        let wait = out.get("wait").unwrap_or(&Value::Null);
        let released = out
            .get("released")
            .or_else(|| wait.get("released"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let child_result = out.get("result").or_else(|| wait.get("result"));
        let status = match released.as_deref() {
            Some("completed") => child_result
                .and_then(|r| r.get("status"))
                .cloned()
                .unwrap_or(json!("completed")),
            Some("cancelled") => json!("cancelled"),
            _ => json!("running"),
        };
        if let Some(run_id) = child_result.and_then(|r| r.get("childRunId")).cloned() {
            out.insert("childRunId".into(), run_id);
        }
        out.insert("status".into(), status);
        if !matches!(released.as_deref(), Some("completed" | "cancelled")) {
            out.insert("next".into(), json!("Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left."));
        }
    }
    result
}

pub(super) fn options_to_vec(opts: &ThreadStartMcpOptions) -> Vec<ProviderOptionSelection> {
    match opts {
        ThreadStartMcpOptions::List(list) => list.clone(),
        ThreadStartMcpOptions::Map(map) => map
            .iter()
            .map(|(id, value)| ProviderOptionSelection {
                id: id.clone(),
                value: value.clone(),
            })
            .collect(),
    }
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn check_target_placement_admission(
    host: &Host,
    target_node_id: &str,
    placer: &str,
    correlation_id: &str,
) -> Result<(), SurfaceResult> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let key = goat2_fleet::admission::PlacementKey {
        owner_key: format!("placement:{placer}:{correlation_id}"),
        attempt: 1,
        issued_at_ms: now_ms,
        fence: 1,
    };
    let ctx = goat2_fleet::admission::AdmitContext {
        now_ms,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    if let goat2_fleet::admission::AdmitDecision::RefusedFenced(row) =
        crate::control::machine::admit_placement_for_host(
            host,
            target_node_id,
            None,
            key,
            placer,
            correlation_id,
            &ctx,
        )
        && let Some(refused) = row.refused
    {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            refused.classification(),
            refused.message(),
            false,
        ));
    }
    Ok(())
}
