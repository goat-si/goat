//! The thread.launch MCP handler.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

pub async fn thread_launch(
    host: &Host,
    caller: &Caller,
    mut args: ThreadLaunchArgs,
) -> SurfaceResult {
    // A keyed local launch answers its first launch again (catalog: idempotency "key"); the
    // fingerprint is every argument but the key, attachment paths included.
    let launch_fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        // Display only, so it never makes a retry another launch.
        unkeyed.agent = None;
        args_fingerprint(&unkeyed)
    };
    if args.interaction_mode == Some(goat2_contracts::LaunchInteractionMode::Plan)
        && !host.options().plan_mode_enabled
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Plan mode is not enabled",
            false,
        );
    }
    if let Err(err) = precheck_thread_launch(caller, &args) {
        return err;
    }
    let title = args.title.trim().to_owned();
    let outside_client = goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller);
    let (caller_card, caller_runtime_mode, caller_is_plan) = if let Some(ref client) =
        outside_client
    {
        let Some(ceiling) = client.runtime_mode_ceiling() else {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This tool changes the environment, and this MCP client was approved for read-only access.",
                false,
            );
        };
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&ceiling, mode)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Requested runtime mode {} is broader than client mode {}.",
                    mode.as_str(),
                    client.mode.as_str()
                ),
                false,
            );
        }
        (None, ceiling, false)
    } else {
        let Some(card) = host.store().card(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
                false,
            );
        };
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&card.engine.runtime_mode, mode)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Requested runtime mode {} is broader than caller mode {}.",
                    mode.as_str(),
                    card.engine.runtime_mode.as_str()
                ),
                false,
            );
        }
        let is_plan = host.is_thread_in_plan_mode(&caller.thread_id);
        if is_plan
            && (args.workspace_strategy.as_ref()).is_some_and(WorkspaceStrategy::makes_worktree)
        {
            return crate::core::plan_mode_read_only_error("thread.launch (worktree)");
        }
        let mode = card.engine.runtime_mode.clone();
        (Some(card), mode, is_plan)
    };
    let effective_runtime_mode =
        start_runtime_mode(args.runtime_mode.clone(), Some(&caller_runtime_mode));
    let child_interaction_mode = match crate::core::child_interaction_mode(
        caller_is_plan,
        args.interaction_mode.map(|mode| match mode {
            goat2_contracts::LaunchInteractionMode::Default => {
                goat2_contracts::ChildInteractionMode::Default
            }
            goat2_contracts::LaunchInteractionMode::Plan => {
                goat2_contracts::ChildInteractionMode::Plan
            }
        }),
        "thread.launch",
    ) {
        Ok(mode) => mode,
        Err(error) => return *error,
    };
    // What the launch inherits: the caller's selection, or an outside client's configured default.
    let asked = args.model_selection.clone();
    let inherited = caller_card
        .as_ref()
        .map(|card| card.engine.model_selection.without_persistence())
        .or_else(|| resolve_outside_client_model_selection(host, args.project_id.as_ref()));
    let start = match (inherited, asked.clone()) {
        (Some(base), asked) => Some(asked_start(host.provider_registry(), &base, asked)),
        // Without a default a client still can name an account or a provider.
        (None, Some(asked)) if asked.instance_id.is_some() || asked.driver.is_some() => {
            let nothing = ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new(""),
                model: "default".to_owned(),
                options: None,
            };
            Some(asked_start(host.provider_registry(), &nothing, Some(asked)))
        }
        (None, _) => None,
    };
    let forwarded_model_selection = start
        .as_ref()
        .filter(|_| asked.is_some())
        .map(|start| start.selection.clone());
    if caller_is_plan
        && forwarded_model_selection
            .as_ref()
            .and_then(|s| s.options.as_ref())
            .is_some_and(|options| crate::core::options_drop_plan_mode(options))
    {
        return crate::core::interaction_mode_escalation_denied_error("thread.launch");
    }
    let remote_host = match resolve_target_host(host, args.host.as_deref()) {
        Ok(h) => h,
        Err(e) => return e,
    };
    // Without a calling thread there is nothing to link: an outside client's launch is as asked.
    let unlinked = args.linked == Some(false);
    if unlinked
        && outside_client.is_none()
        && let Some(refused) =
            unlinked_launch_refusal(host, caller, &args, remote_host.is_some()).await
    {
        return refused;
    }
    let requires_session_caps =
        requires_remote_session_capabilities(host, caller_card.as_ref(), args.capabilities);
    let notify_on_completion = if outside_client.is_some() || unlinked {
        false
    } else {
        args.notify_on_completion.unwrap_or(true)
    };
    let report_delivery = if outside_client.is_some() {
        ReportDeliveryMode::default()
    } else {
        args.report_delivery.unwrap_or_default()
    };

    // S1b: what a bot launched this for (an outside client is never a bot's thread). A worktree
    // in Scratch runs in its root, so it is not coding by GOAT 1's rule.
    let launches_worktree = args.scratch != Some(true)
        && (args.workspace_strategy.as_ref()).is_some_and(|s| {
            s.makes_worktree() || matches!(s, WorkspaceStrategy::ExistingWorktree { .. })
        });
    let bot_work_kind = match crate::core::commands::bot_work_kind_for(
        caller_card
            .as_ref()
            .is_some_and(|card| crate::core::commands::is_bot_work_caller(host, card)),
        args.bot_work_kind,
        launches_worktree,
    ) {
        Ok(kind) => kind,
        Err(message) => {
            return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false);
        }
    };

    if let Some(peer_host) = remote_host {
        if let Some(why) = crate::bot::tools::remote_refusal(host, &caller.thread_id) {
            return SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", why, false);
        }
        // A keyed launch's receipt on this machine decides first (a finished one answers before
        // its files are read).
        let sent = match SentLaunch::check(
            host,
            caller,
            args.client_request_id.as_deref(),
            launch_fingerprint.clone(),
        ) {
            Ok(sent) => sent,
            Err(answer) => return answer,
        };
        let job_plan = match crate::mcp::external_jobs::plan(host, caller, &args, true, false).await
        {
            Ok(plan) => plan,
            Err(refused) => return refused,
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
        // A peer cannot be trusted to keep Plan (older peers ignore it), so a Plan caller launches
        // nothing remote; the caller's runtime mode travels as the peer's ceiling.
        if caller_is_plan {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "A thread in Plan mode cannot launch work on another machine.",
                false,
            );
        }
        // A reservation from before this check is reconciled as it was sent (the peer may hold it),
        // while a pending retry that has not yet pinned a workspaceStrategy still runs inference.
        let is_pending_retry = sent.as_ref().is_some_and(|sent| sent.pending(host));
        let pinned_strategy = sent
            .as_ref()
            .and_then(|s| s.pinned_workspace_strategy(host));
        let mut workspace_strategy = pinned_strategy.clone().or(args.workspace_strategy);
        if pinned_strategy.is_none()
            && should_infer_remote_launch_repo(
                args.project_id.as_ref(),
                args.cwd.as_deref(),
                args.scratch,
                workspace_strategy.as_ref(),
            )
            && let Some(card) = caller_card.as_ref()
            && let Ok(caller_cwd) = crate::worktree::wiring::resolve_thread_cwd(card).await
        {
            let inferred =
                infer_caller_remote_repo(&host.options().data_dir, Path::new(&caller_cwd)).await;
            workspace_strategy = apply_inferred_worktree_strategy(workspace_strategy, inferred);
        }
        if !is_pending_retry
            && let Err(refusal) = require_remote_launch_folder(
                args.project_id.as_ref(),
                args.cwd.as_deref(),
                args.scratch,
                workspace_strategy.as_ref(),
            )
        {
            return refusal;
        }
        let forwarded_runtime_mode = if caller_is_plan {
            Some(effective_runtime_mode.clone())
        } else {
            args.runtime_mode
        };
        // Files refused here reserve nothing: the call can be made again with others.
        if let Some(sent) = &sent
            && !matches!(admitted, Some(Err(_)))
            && let Err(refused) = sent.reserve(host)
        {
            return refused;
        }
        let forwarded_model_selection =
            match SentLaunch::pinned(sent.as_ref(), host, forwarded_model_selection) {
                Ok(selection) => selection,
                Err(refused) => return refused,
            };
        let workspace_strategy =
            match SentLaunch::pin_workspace_strategy(sent.as_ref(), host, workspace_strategy) {
                Ok(strategy) => strategy,
                Err(refused) => return refused,
            };
        let mut result = launch_on_remote_peer(
            host,
            caller,
            caller_card.as_ref(),
            caller_runtime_mode,
            &peer_host,
            RemoteWorkKind::Launch,
            title,
            args.project_id,
            args.cwd,
            args.scratch,
            forwarded_model_selection,
            start.and_then(|start| start.selector),
            sent.as_ref(),
            forwarded_runtime_mode,
            child_interaction_mode,
            workspace_strategy,
            args.message,
            notify_on_completion,
            report_delivery,
            args.client_request_id,
            bot_work_kind,
            None,
            requires_session_caps,
            admitted,
        )
        .await;
        if let SurfaceResult::Ok { value, .. } = &mut result {
            // Jobs are this host's own: what the peer says of one is not passed on.
            if let Some(answer) = value.as_object_mut() {
                answer.remove("job");
                answer.remove("parentRefused");
            }
            if let Some(plan) = &job_plan {
                plan.place_remote(host, value).describe(value);
            }
        }
        if let Some(sent) = &sent {
            sent.record(host, &result);
        }
        return result;
    }

    // Wait for the provider's Plan status before taking the fence; it is re-read under the fence.
    // The account is resolved again below, since it can close meanwhile.
    let runs = args
        .message
        .as_deref()
        .is_some_and(|m| !m.trim().is_empty())
        || args.attachments.as_ref().is_some_and(|a| !a.is_empty());
    let mut prewarmed = None;
    if let Some(start) = &start {
        accounts_ready(host, start).await;
        if let Ok(selection) = resolve_start(host.provider_registry(), start.clone(), runs) {
            let _ =
                crate::core::check_child_plan_support(host, &selection, &child_interaction_mode)
                    .await;
            prewarmed = Some(selection.instance_id);
        }
    }

    // Every attachment is admitted before anything is created (lane AT); a refusal is answered
    // after the keyed receipt below, so a retry of a launch that went through answers as before.
    let admitted =
        crate::mcp::agent_attachments::admit_for_caller(host, caller, args.attachments.as_deref())
            .await;
    let launch_key = args
        .client_request_id
        .as_deref()
        .map(|k| format!("local:{}:{k}", caller.thread_id));
    let _launch_guard = match &launch_key {
        Some(key) => match crate::mcp::agent_attachments::guard(host, key) {
            Ok(guard) => Some(guard),
            Err(refusal) => return refusal,
        },
        None => None,
    };
    if let Some(key) = &launch_key {
        let guard = host
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.persisted.launch_receipts.get(key)
            && existing.fingerprint != launch_fingerprint
        {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "idempotency_mismatch",
                "clientRequestId already used with different launch arguments",
                false,
            );
        }
        if let Some(existing) = guard
            .persisted
            .launch_receipts
            .get(key)
            .filter(|r| !receipt_pending(r))
        {
            let mut value = existing.response.clone();
            if let Some(obj) = value.as_object_mut() {
                obj.insert("deduplicated".to_owned(), json!(true));
            }
            return SurfaceResult::ok(value);
        }
    }
    let admitted = match admitted {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    // A keyed launch has a thread id of its key: a retry after a crash, a lost answer or a refused first input finds
    // the same thread and finishes what is missing, never a second thread (PR 1 review r2), on the account it has.
    let launch_id = launch_key.as_ref().map(|key| {
        let digest: String = Sha256::digest(format!("local-launch\n{key}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        ThreadId::new(format!("thr_{}", &digest[..32]))
    });
    let made = launch_id
        .as_ref()
        .is_some_and(|id| host.store().card(id).is_some());
    if !made
        && let Some(refusal) = caller_card
            .as_ref()
            .and_then(|c| local_nesting_refusal(host, c))
    {
        return refusal;
    }
    let job_plan = match crate::mcp::external_jobs::plan(host, caller, &args, false, made).await {
        Ok(plan) => plan,
        Err(refused) => return refused,
    };
    // Uploaded before the thread exists (drafts its first input binds), so a failed upload makes
    // no thread.
    let attachments = if admitted.is_empty() {
        Vec::new()
    } else {
        let scope = format!(
            "agent:{}:launch:{}",
            caller.thread_id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        );
        match crate::mcp::agent_attachments::upload_into(host, None, admitted, &scope).await {
            Ok(attachments) => attachments,
            Err(refusal) => return refusal,
        }
    };

    // Local thread.launch: hold fence only for local creation/start (never across network I/O).
    let _fenced = match fence_caller(host, caller).await {
        Ok(g) => g,
        Err(e) => return e,
    };
    if let Some(ref caller_card) = caller_card {
        let Some(current_caller) = host.store().card(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
                false,
            );
        };
        if host.is_thread_in_plan_mode(&caller.thread_id) != caller_is_plan
            || current_caller.engine != caller_card.engine
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "The calling thread's modes changed during launch; retry the request.",
                false,
            );
        }
    }
    let managed_repo_root =
        match resolve_managed_repo_root(&host.options().data_dir, args.workspace_strategy.as_ref())
        {
            Ok(root) => root,
            Err(refusal) => return refusal,
        };
    if outside_client.is_some()
        && managed_repo_root.is_none()
        && args.project_id.is_none()
        && args.cwd.is_none()
        && args.scratch != Some(true)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "target_required",
            "Pass projectId: this MCP client is not running inside a GOAT thread.",
            false,
        );
    }
    let explicit_project = args.project_id.is_some();
    // An explicit cwd files the thread under the project that holds it; the caller's project
    // applies only without one (docs/lanes/MCP-T3.md S6).
    let scratch = args.scratch == Some(true);
    let placed = match scratch || managed_repo_root.is_some() {
        true => Ok(None),
        false => place_project(host, args.project_id, args.cwd.as_deref()),
    };
    let project_id = match placed {
        Ok(None) if args.cwd.is_none() && !scratch && managed_repo_root.is_none() => {
            caller_card.as_ref().and_then(|c| c.project_id.clone())
        }
        Ok(placed) => placed,
        Err(refused) => return *refused,
    };
    let has_managed_repo = managed_repo_root.is_some();
    let is_named = args.cwd.is_some() && managed_repo_root.is_none();
    let mut cwd = managed_repo_root
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| args.cwd.clone());
    if let Some(pid) = &project_id
        && let Ok(projects) = host.forge_state().projects()
    {
        match projects.get(pid, false) {
            Some(p) => {
                cwd.get_or_insert_with(|| p.workspace_root.as_str().to_owned());
            }
            None if explicit_project => {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "project_not_found",
                    format!("project {} not found", pid.as_str()),
                    false,
                );
            }
            None => {}
        }
    }
    let cwd = match cwd {
        Some(path) => path,
        None => match caller_card.as_ref() {
            Some(card) => match crate::worktree::wiring::resolve_thread_cwd(card).await {
                Ok(path) => path,
                Err(err) => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "worktree_missing",
                        err.to_string(),
                        false,
                    );
                }
            },
            None => host.options().default_cwd.clone(),
        },
    };
    let fenced = crate::mcp::fenced_paths::fenced(caller);
    let cwd = match crate::mcp::fenced_paths::new_work_folder(fenced.as_ref(), cwd.clone()).await {
        Ok(real) if is_named => real,
        // A folder that GOAT chose keeps its name.
        Ok(_) => cwd,
        Err(refused) => return *refused,
    };
    if let Some(WorkspaceStrategy::ExistingWorktree { worktree_path, .. }) =
        &mut args.workspace_strategy
    {
        let named = worktree_path.clone();
        match crate::mcp::fenced_paths::new_work_folder(fenced.as_ref(), named).await {
            Ok(real) => *worktree_path = real,
            Err(refused) => return *refused,
        }
    }
    let started = launch_id
        .as_ref()
        .and_then(|id| host.store().card(id))
        .map(|card| card.engine.model_selection);
    let selection = match (started, start) {
        (Some(selection), _) => selection,
        (None, Some(start)) => match resolve_start(host.provider_registry(), start, runs) {
            Ok(selection) => selection,
            Err(refused) => return refused,
        },
        (None, None) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "model_required",
                "No default provider/model is configured; pass modelSelection explicitly.",
                false,
            );
        }
    };
    if let Err(r) = goat2_host_ports::control::settings::check_provider_allowed_surface(
        host.provider_registry(),
        selection.instance_id.as_str(),
    ) {
        return *r;
    }
    let plan_support = if prewarmed.as_ref() == Some(&selection.instance_id) {
        crate::core::check_child_plan_support_now(host, &selection, &child_interaction_mode)
    } else {
        // An outside client's default model is known only here; the probe wait is bounded.
        crate::core::check_child_plan_support(host, &selection, &child_interaction_mode).await
    };
    if let Err(error) = plan_support {
        return *error;
    }
    let runtime_mode = effective_runtime_mode;

    let correlation_id = new_id("corr");
    let launched_by = caller_card.as_ref().filter(|_| !unlinked).and_then(|card| {
        ProjectText::parse(caller.thread_id.as_str())
            .ok()
            .map(|thread_id| LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id,
                environment_id: None,
                environment_label: None,
                thread_title: normalized_launcher_title(&card.title),
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: ProjectText::parse(caller.run_id.as_str()).ok(),
            })
    });
    if (args.workspace_strategy.as_ref()).is_some_and(WorkspaceStrategy::makes_worktree)
        && !has_managed_repo
        && launch_id
            .as_ref()
            .and_then(|id| host.store().card(id))
            .is_none()
        && let Some(refusal) = check_worktree_repository_refusal(
            &goat2_host_worktree::home_path::expand_home_path(&cwd),
        )
        .await
    {
        return refusal;
    }
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    if let Some(key) = &launch_key {
        let mut guard = host
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !guard.persisted.launch_receipts.contains_key(key) {
            guard.persisted.launch_receipts.insert(
                key.clone(),
                LaunchReceipt {
                    fingerprint: launch_fingerprint.clone(),
                    response: json!({ "pending": true }),
                    attachments: None,
                },
            );
            if let Err(error) = host
                .mesh_state()
                .remote_dispatch()
                .persist_checked(&guard.persisted)
            {
                guard.persisted.launch_receipts.remove(key);
                tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", %error, "keyed launch not recorded");
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "This machine could not record the launch, so nothing was made; try again.",
                    true,
                );
            }
        }
    }
    let recovered = launch_id.as_ref().and_then(|id| host.store().card(id));
    let is_recovered = recovered.is_some();
    let workspace_root = std::path::PathBuf::from(&cwd);
    let capability_fence = host.secrets_state().memory().send_fence_read().await;
    let created = match recovered {
        Some(card) => Ok(card),
        None => crate::core::commands::create_thread_with_workspace_and_capabilities(
            host,
            launch_id.clone(),
            NewThread {
                project_id: project_id.clone(),
                kind: ThreadKind::User,
                side_chat_of: None,
                title: title.clone(),
                bot_id: None,
                parent: None,
                launched_by,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: Some(child_interaction_mode),
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection.clone(),
                    runtime_mode,
                    cwd,
                },
                bot_work_kind,
            },
            args.workspace_strategy
                .map(|s| (workspace_root.as_path(), s)),
            args.capabilities,
        ),
    };
    let card = match created {
        Ok(card) => card,
        Err(e) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                format!("Failed to create thread: {e}"),
                false,
            );
        }
    };
    drop(capability_fence);
    // A retried launch whose thread was detached since (also while this call waited) stays detached.
    let card = (host.store().card(&card.id).filter(|_| is_recovered)).unwrap_or(card);
    let unlinked =
        unlinked || (is_recovered && outside_client.is_none() && card.launched_by.is_none());
    let notify_on_completion = notify_on_completion && !unlinked;
    // Without a link to follow, the launcher's private connector mark goes along by itself.
    if unlinked && outside_client.is_none() {
        host.carry_private_output(&caller.thread_id, &card.id);
    }

    // A recovered launch keeps the binding (and correlation id) its first attempt made.
    let bound = is_recovered
        .then(|| {
            let guard = host
                .mesh_state()
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard
                .persisted
                .local_launches
                .get(card.id.as_str())
                .map(|b| b.correlation_id.clone())
        })
        .flatten();
    let correlation_id = bound.clone().unwrap_or(correlation_id);
    // Bind local launcher relationship BEFORE starting the initial message so completion/reports
    // can never race ahead of the binding. Outside clients have no calling thread to notify.
    if outside_client.is_none() && !unlinked && bound.is_none() {
        // An explicit request to be woken keeps waking the launcher on a board_only board (P0-01),
        // durable before the binding, so a recovered launch keeps it.
        let (o, t) = (caller.thread_id.clone(), card.id.clone());
        let wake = Some(ReportDeliveryMode::Wake);
        let inbox = report_delivery == ReportDeliveryMode::Inbox;
        if ((args.notify_on_completion == Some(true) && !inbox) || args.report_delivery == wake)
            && let Err(e) = host.board().with_store(move |st| st.pin_wake(&o, &t)).await
        {
            let message = format!("Could not keep this launch's wake request: {e}");
            return SurfaceResult::err(ErrorCode::Internal, "internal", message, true);
        }
        // B-14: an inbox launch reports to the launcher's board (made when it has none), durable
        // before the binding, so its routine reports and completed run ends never wake it.
        if inbox {
            let partition = |t| crate::bot::capabilities::board_partition(host, t);
            let parts = (partition(&card.id), partition(&caller.thread_id));
            let (o, t) = (caller.thread_id.clone(), card.id.clone());
            if let Err(e) = host.board().enrol_inbox_child(o, t, parts).await {
                let message = format!("Could not open the launcher's inbox: {e}");
                return SurfaceResult::err(ErrorCode::Internal, "internal", message, true);
            }
        }
        let linked = {
            let mut guard = host
                .mesh_state()
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            // Checked under the lock a detach cuts the launch in.
            let linked = !is_recovered
                || (host.store().card(&card.id)).is_some_and(|c| c.launched_by.is_some());
            if linked {
                guard.persisted.local_launches.insert(
                    card.id.as_str().to_owned(),
                    LocalLaunchBinding {
                        thread_id: card.id.clone(),
                        launcher_thread_id: caller.thread_id.clone(),
                        correlation_id: correlation_id.clone(),
                        notify_on_completion,
                        report_delivery,
                        next_report_seq: 0,
                        report_receipts: HashMap::new(),
                        created_at: now_rfc3339(),
                        completion_seq: None,
                    },
                );
                host.mesh_state()
                    .remote_dispatch()
                    .persist_locked(&guard.persisted);
            }
            linked
        };
        if linked && notify_on_completion && report_delivery == ReportDeliveryMode::Wake {
            host.mesh_state().remote_dispatch().await_result(
                host,
                &correlation_id,
                &caller.thread_id,
                Some(&card.id),
            );
        }
        if host
            .bot_state()
            .scheduled_tasks()
            .is_scheduled_task_origin(host, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            host.bot_state()
                .scheduled_tasks()
                .mark_scheduled_descendant(card.id.clone());
        }
        // Watched whatever the launch asked: completion wakes are its choice, failures,
        // questions and failed preparations always wake it (Defect C of #4182).
        spawn_local_completion_watcher(
            host.clone(),
            card.id.clone(),
            caller.thread_id.clone(),
            correlation_id.clone(),
            completion_delivered(notify_on_completion, report_delivery),
            None,
        );
    }

    // Before the first input, so the thread never runs outside its job.
    let job_placed = job_plan.as_ref().map(|plan| plan.place(host, &card));

    let mut run_id: Option<RunId> = None;
    let mut launch_status: Option<&'static str> = None;
    // A message or attachments start the first run (GOAT 1 ThreadLaunchMcpService.ts:459).
    let message = args.message.filter(|m| !m.trim().is_empty());
    let first_key = args
        .client_request_id
        .clone()
        .map(|k| format!("mcp:{}:launch:{k}", caller.thread_id))
        .unwrap_or_else(|| format!("mcp:{}:launch", card.id));
    let first_sent = if is_recovered {
        match host.input_with_key(&card.id, &first_key).await {
            Ok(found) => found.is_some(),
            Err(refusal) => return *refusal,
        }
    } else {
        false
    };
    if first_sent {
        launch_status = Some(match host.store().card(&card.id).map(|c| c.status) {
            Some(goat2_contracts::ThreadStatus::Running) => "running",
            _ => "queued",
        });
    } else if message.is_some() || !attachments.is_empty() {
        let message = message.unwrap_or_default();
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::User,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: if outside_client.is_some() {
                None
            } else {
                Some(caller.thread_id.clone())
            },
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: message,
            attachments: Vec::new(),
            mode: None,
            client_request_id: first_key.clone(),
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        if outside_client.is_none() {
            host.screen_state().record_pending_dispatched_input(
                &card.id,
                &input.client_request_id,
                &caller.thread_id,
                &caller.run_id,
                host.store().last_seq(&caller.thread_id),
            );
        }
        match crate::mcp::agent_attachments::deliver(
            host,
            &card.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::Input,
        )
        .await
        {
            Ok(InputAck { run_id: rid, .. }) => {
                run_id = rid;
                launch_status = Some(if run_id.is_some() {
                    "running"
                } else {
                    "queued"
                });
            }
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => return refusal,
            Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                return SurfaceResult::err(ErrorCode::Internal, "internal", r.message, false);
            }
        }
    }

    if outside_client.is_none() && !is_recovered {
        emit_thread_created_item(
            host,
            caller,
            &card.id,
            &card.title,
            run_id.clone(),
            &selection,
            &correlation_id,
            None,
        );
    }

    let local_host = crate::api::WsHost::this_machine(host).map(|m| m.name);
    let mut out = json!({
        "threadId": card.id,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
        "host": local_host,
        "modelSelection": selection,
        "runId": run_id,
        "status": launch_status,
        "watching": notify_on_completion,
        "standingInstructionsVersion": Value::Null,
        "report": { "correlationId": correlation_id },
    });
    if unlinked {
        out["linked"] = json!(false);
        out["report"] = Value::Null;
    }
    if let Some(pid) = project_id {
        out["projectId"] = json!(pid);
    }
    if let Some(placed) = &job_placed {
        placed.describe(&mut out);
    }
    launch_cwds(host, &card, &mut out).await;
    if let Some(key) = launch_key {
        let mut guard = host
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.persisted.launch_receipts.insert(
            key,
            LaunchReceipt {
                fingerprint: launch_fingerprint,
                response: out.clone(),
                attachments: None,
            },
        );
        host.mesh_state()
            .remote_dispatch()
            .persist_locked(&guard.persisted);
    }
    SurfaceResult::ok(out)
}

/// Whether `caller`'s run comes from a scheduled firing. A log that cannot be read counts as yes.
pub async fn is_scheduled_run(host: &Host, caller: &Caller) -> bool {
    host.bot_state()
        .scheduled_tasks()
        .is_scheduled_task_origin(host, &caller.thread_id, &caller.run_id)
        .await
        .unwrap_or(true)
}

/// Why this launch cannot be `linked: false` (#7242). The launch link is how a thread keeps its
/// starter's limits, so a caller that has any always links.
async fn unlinked_launch_refusal(
    host: &Host,
    caller: &Caller,
    args: &ThreadLaunchArgs,
    remote: bool,
) -> Option<SurfaceResult> {
    let refuse = |code, reason: &str, why: &str| Some(SurfaceResult::err(code, reason, why, false));
    if args.notify_on_completion == Some(true) || args.report_delivery.is_some() {
        return refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "linked: false makes a thread that never reports back; leave out notifyOnCompletion and reportDelivery.",
        );
    }
    // Local only: the other machine reads the launch link to keep its own history and memory from
    // a thread it did not start, so an unlinked thread there would have its owner's full access.
    if remote {
        return refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "linked: false works on this machine only. For another machine use notifyOnCompletion: false.",
        );
    }
    if crate::bot::capabilities::passes_limits_on(host, &caller.thread_id) {
        return refuse(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "A bot's thread or one with limited access cannot launch an unlinked thread: its limits apply through the link.",
        );
    }
    if is_scheduled_run(host, caller).await {
        return refuse(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "A scheduled run cannot launch an unlinked thread: the link says who started its work.",
        );
    }
    None
}
