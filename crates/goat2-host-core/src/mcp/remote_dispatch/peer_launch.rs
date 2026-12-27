//! Peer-side handling of a remote launch.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) async fn handle_remote_launch(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    correlation_id: String,
    work_kind: RemoteWorkKind,
    title: String,
    project_id: Option<ProjectId>,
    cwd: Option<String>,
    scratch: Option<bool>,
    model_selection: Option<ModelSelection>,
    fallback_model_selection: Option<ModelSelection>,
    account_selector: Option<goat2_contracts::AccountSelector>,
    runtime_mode: Option<RuntimeMode>,
    interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
    workspace_strategy: Option<WorkspaceStrategy>,
    message: Option<String>,
    notify_on_completion: bool,
    report_delivery: ReportDeliveryMode,
    client_request_id: Option<String>,
    caller_thread_title: Option<String>,
    incoming_launched_by: Option<LaunchLineage>,
    incoming_bot_work_kind: Option<BotWorkKindKnown>,
    personal_origin: bool,
    inside_origin: bool,
    files: AgentFiles,
    exchange: Option<Box<goat2_host_peer::rpc::PeerExchange>>,
) -> SurfaceResult {
    // Tests hold a launch here, received but not yet answered (a slow or silent peer).
    let point = client_request_id.as_deref().unwrap_or_default();
    let dispatch = host.inner.mesh.remote_dispatch();
    dispatch
        .pause_point(&format!("peer-launch-received:{point}"))
        .await;
    let title = title.trim().to_owned();
    if title.is_empty() || title.chars().count() > 200 {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "title must be 1 to 200 characters",
            false,
        );
    }
    if !valid_id_token(&correlation_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid correlationId",
            false,
        );
    }
    if client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        );
    }
    if message
        .as_ref()
        .is_some_and(|m| m.encode_utf16().count() > 120_000)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "message exceeds 120000 UTF-16 code units",
            false,
        );
    }
    // Enforce runtime mode ceiling on the receiving host too.
    if let Some(mode) = &runtime_mode
        && crate::bot::routing::exceeds(&caller_runtime_mode, mode)
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "runtime_mode_escalation_denied",
            format!(
                "Requested runtime mode {} is broader than caller mode {}.",
                mode.as_str(),
                caller_runtime_mode.as_str()
            ),
            false,
        );
    }
    if interaction_mode.as_ref().is_some_and(|mode| {
        !matches!(
            mode,
            goat2_contracts::ProviderInteractionMode::Default
                | goat2_contracts::ProviderInteractionMode::Plan
        )
    }) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Unknown remote interaction mode",
            false,
        );
    }

    let dedupe_key = client_request_id
        .as_deref()
        .map(|k| format!("{}:{}:launch:{k}", peer.node_id, caller_thread_id.as_str()));
    let fingerprint = serde_json::to_string(&(
        &work_kind,
        &title,
        &project_id,
        &cwd,
        &scratch,
        &model_selection,
        &runtime_mode,
        &interaction_mode,
        &workspace_strategy,
        &message,
        notify_on_completion,
        report_delivery,
    ))
    .unwrap_or_default();
    // S1b: a key reused with another kind is a mismatch. Added only when set, so the receipts of
    // launches without a kind (and of older origins) keep matching.
    let fingerprint = match incoming_bot_work_kind {
        Some(kind) => format!("{fingerprint}|botWorkKind={}", json!(kind)),
        None => fingerprint,
    };
    let fingerprint = match &account_selector {
        Some(selector) => format!("{fingerprint}|accountSelector={}", json!(selector)),
        None => fingerprint,
    };
    // `inside_origin` is left out on purpose: it may change between two attempts of one launch, and a
    // recovered launch keeps the vouch of its first binding.
    // Likewise a key reused with another launch provenance is a mismatch (added only when set).
    let fingerprint = if personal_origin {
        format!("{fingerprint}|personalOrigin=true")
    } else {
        fingerprint
    };

    /// RAII guard that removes a keyed launch from `in_flight_launches` even if its detached task
    /// exits unexpectedly (P1-NEW-1).
    struct InFlightLaunchGuard {
        svc: Arc<RemoteDispatchService>,
        key: String,
    }
    impl Drop for InFlightLaunchGuard {
        fn drop(&mut self) {
            let mut guard = self.svc.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.in_flight_launches.remove(&self.key);
        }
    }

    // Evaluate local cordon/drain admission (without holding `remote_dispatch.state`) so it can be
    // enforced AFTER keyed receipt & in-flight lookups (GOAT 1 parity: retries of already-seen or
    // in-flight keys replay cleanly even after the host is cordoned/draining, while brand-new keys
    // fail closed without leaving stale in-flight entries).
    // If `this_machine()` has not finished its async startup label probe yet, fall back to the
    // persisted `<data_dir>/environment-id` (or control-plane machine id), and still fail closed if
    // the drain registry is corrupt or no local identity can be resolved while drain entries exist.
    let mut local_node_id = WsHost::this_machine(host)
        .map(|local_machine| local_machine.node_id)
        .or_else(|| {
            std::fs::read_to_string(
                host.inner
                    .opts
                    .data_dir
                    .join(goat2_fleet::identity::DEVICE_ID_FILE),
            )
            .ok()
            .and_then(|raw| {
                let trimmed = raw.trim_matches(goat2_contracts::is_ecmascript_whitespace);
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            })
        });
    if local_node_id.is_none() {
        local_node_id = host.control_plane().health_snapshot().await.machine_id;
    }
    let local_cordon_refusal = match local_node_id {
        Some(node_id) => {
            check_target_placement_admission(host, &node_id, &peer.node_id, &correlation_id).err()
        }
        None => {
            let registry = crate::control::machine::drain_registry_for_host(host);
            if registry.is_corrupt() || !registry.snapshot().is_empty() {
                Some(SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "placement_cordoned",
                    "Local host identity is not ready and persisted drain state is non-empty or corrupt (fail-closed).",
                    false,
                ))
            } else {
                None
            }
        }
    };

    // Check completed receipts and coalesce concurrent in-flight launches for the same key (P1-5).
    // Keyed execution runs in a detached task so a caller disconnect / RPC task abort can never
    // wedge `in_flight_launches` or drop `launch_receipts` mid-flight (P1-NEW-1).
    if let Some(key) = dedupe_key {
        let (wait_rx, owner) = {
            let mut guard = host
                .inner
                .mesh
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            // Any receipt fixes the key's arguments (PR 2 review r2); a reservation is not an
            // answer: the launch it holds is finished below, with its own files.
            if let Some(existing) = guard.persisted.launch_receipts.get(&key) {
                if existing.fingerprint != fingerprint {
                    return SurfaceResult::err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "clientRequestId already used with different launch arguments",
                        false,
                    );
                }
                if !receipt_pending(existing) {
                    let mut value = existing.response.clone();
                    if let Some(obj) = value.as_object_mut() {
                        obj.insert("deduplicated".to_owned(), json!(true));
                    }
                    return SurfaceResult::ok(value);
                }
            }
            if let Some((fp, rx)) = guard.in_flight_launches.get(&key) {
                if fp != &fingerprint {
                    return SurfaceResult::err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "clientRequestId already in flight with different launch arguments",
                        false,
                    );
                }
                (rx.clone(), None)
            } else {
                if let Some(refused) = local_cordon_refusal {
                    return refused;
                }
                let (tx, rx) = watch::channel(None);
                guard
                    .in_flight_launches
                    .insert(key.clone(), (fingerprint.clone(), rx.clone()));
                (rx, Some(tx))
            }
        };

        let is_waiter = owner.is_none();
        if let Some(tx) = owner {
            let host_bg = host.clone();
            let peer_bg = peer.clone();
            let key_bg = key.clone();
            let fp_bg = fingerprint.clone();
            // A spawned task does not inherit this call's Pool brain deadline: it carries it.
            let brain_bg = goat2_host_ports::brain_deadline::call_brain_deadline();
            tokio::spawn(async move {
                let _cleanup = InFlightLaunchGuard {
                    svc: host_bg.inner.mesh.remote_dispatch().clone(),
                    key: key_bg.clone(),
                };
                let launch = execute_remote_launch(
                    &host_bg,
                    &peer_bg,
                    caller_thread_id,
                    caller_runtime_mode,
                    correlation_id,
                    work_kind,
                    title,
                    project_id,
                    cwd,
                    scratch,
                    model_selection,
                    fallback_model_selection,
                    account_selector,
                    runtime_mode,
                    interaction_mode,
                    workspace_strategy,
                    message,
                    notify_on_completion,
                    report_delivery,
                    client_request_id,
                    caller_thread_title,
                    incoming_launched_by,
                    incoming_bot_work_kind,
                    personal_origin,
                    inside_origin,
                    Some(&key_bg),
                    &fp_bg,
                    files,
                    exchange,
                );
                let result = match brain_bg {
                    Some(deadline) => {
                        goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
                            .scope(deadline, launch)
                            .await
                    }
                    None => launch.await,
                };
                drop(_cleanup);
                tx.send_replace(Some(result));
            });
        }

        let mut rx = wait_rx;
        loop {
            if let Some(mut res) = rx.borrow().clone() {
                if is_waiter
                    && let SurfaceResult::Ok { ref mut value, .. } = res
                    && let Some(obj) = value.as_object_mut()
                {
                    obj.insert("deduplicated".to_owned(), json!(true));
                }
                return res;
            }
            if rx.changed().await.is_err() {
                return SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "outcome_unknown",
                    "In-flight remote launch did not complete",
                    true,
                );
            }
        }
    }

    if let Some(refused) = local_cordon_refusal {
        return refused;
    }

    execute_remote_launch(
        host,
        peer,
        caller_thread_id,
        caller_runtime_mode,
        correlation_id,
        work_kind,
        title,
        project_id,
        cwd,
        scratch,
        model_selection,
        fallback_model_selection,
        account_selector,
        runtime_mode,
        interaction_mode,
        workspace_strategy,
        message,
        notify_on_completion,
        report_delivery,
        client_request_id,
        caller_thread_title,
        incoming_launched_by,
        incoming_bot_work_kind,
        personal_origin,
        inside_origin,
        None,
        &fingerprint,
        files,
        exchange,
    )
    .await
}

/// A launch result's `cwd` (MCP-T3 S6): where the thread works, absent while its worktree is still
/// being prepared or failed.
pub async fn launch_cwds(host: &Host, card: &goat2_contracts::ThreadCard, out: &mut Value) {
    let fresh = host
        .inner
        .store
        .card(&card.id)
        .unwrap_or_else(|| card.clone());
    if let Ok(cwd) = crate::worktree::wiring::resolve_thread_cwd(&fresh).await {
        out["cwd"] = json!(cwd);
    }
}

pub fn projects_unavailable(reason: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "projects_unavailable",
        format!("Projects service unavailable: {reason}"),
        false,
    )
}

/// [crate::projects::Projects::place] as an MCP refusal (docs/lanes/MCP-T3.md S6). A named project
/// whose folder cannot be read is refused: a caller would otherwise go on in its own (#7236).
pub fn place_project(
    host: &Host,
    explicit: Option<ProjectId>,
    cwd: Option<&str>,
) -> Result<Option<ProjectId>, Box<SurfaceResult>> {
    let projects = match host.inner.forge.projects() {
        Ok(projects) => projects,
        Err(_) if explicit.is_none() => return Ok(None),
        Err(reason) => return Err(Box::new(projects_unavailable(reason))),
    };
    let refusal = |m| {
        Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            m,
            false,
        ))
    };
    projects.place(explicit, cwd).map_err(refusal)
}

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) async fn execute_remote_launch(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    correlation_id: String,
    work_kind: RemoteWorkKind,
    title: String,
    project_id: Option<ProjectId>,
    cwd: Option<String>,
    scratch: Option<bool>,
    model_selection: Option<ModelSelection>,
    fallback_model_selection: Option<ModelSelection>,
    account_selector: Option<goat2_contracts::AccountSelector>,
    runtime_mode: Option<RuntimeMode>,
    interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
    workspace_strategy: Option<WorkspaceStrategy>,
    message: Option<String>,
    notify_on_completion: bool,
    report_delivery: ReportDeliveryMode,
    client_request_id: Option<String>,
    caller_thread_title: Option<String>,
    incoming_launched_by: Option<LaunchLineage>,
    incoming_bot_work_kind: Option<BotWorkKindKnown>,
    personal_origin: bool,
    inside_origin: bool,
    dedupe_key: Option<&str>,
    fingerprint: &str,
    files: AgentFiles,
    exchange: Option<Box<goat2_host_peer::rpc::PeerExchange>>,
) -> SurfaceResult {
    if (work_kind == RemoteWorkKind::Launch
        || matches!(workspace_strategy, Some(WorkspaceStrategy::Snapshot {})))
        && let Err(refusal) = require_remote_launch_folder(
            project_id.as_ref(),
            cwd.as_deref(),
            scratch,
            workspace_strategy.as_ref(),
        )
    {
        return refusal;
    }
    // An agent's files (lane AT): staged under a grant prepared for this very launch, checked
    // before anything is made.
    let granted = match granted_files(
        host,
        peer,
        &caller_thread_id,
        &goat2_host_peer::rpc::AgentAttachmentOp::Launch {
            correlation_id: correlation_id.clone(),
        },
        Some(
            client_request_id
                .as_deref()
                .unwrap_or(correlation_id.as_str()),
        ),
        &files,
    ) {
        Ok(granted) => granted,
        Err(refusal) => return refusal,
    };
    let managed_repo_root = match validate_and_resolve_peer_launch_repo_root(
        &host.inner.opts.data_dir,
        project_id.as_ref(),
        cwd.as_deref(),
        scratch,
        workspace_strategy.as_ref(),
    ) {
        Ok(root) => root,
        Err(refusal) => return refusal,
    };
    let bound_project_id = match scratch == Some(true) || managed_repo_root.is_some() {
        true => None,
        false => match place_project(host, project_id.clone(), cwd.as_deref()) {
            Ok(placed) => placed,
            Err(refused) => return *refused,
        },
    };
    let wants_worktree = (workspace_strategy.as_ref()).is_some_and(|s| s.makes_worktree());
    let has_managed_repo = managed_repo_root.is_some();
    let mut resolved_cwd = managed_repo_root
        .map(|p| p.to_string_lossy().into_owned())
        .or(cwd);
    if let Some(pid) = &bound_project_id
        && let Ok(projects) = host.inner.forge.projects()
    {
        match projects.get(pid, false) {
            Some(p) => {
                if resolved_cwd.is_none() {
                    resolved_cwd = Some(p.workspace_root.as_str().to_owned());
                }
            }
            None => {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "project_not_found",
                    format!("project {} not found on remote host", pid.as_str()),
                    false,
                );
            }
        }
    }
    let defaulted_cwd = resolved_cwd.is_none();
    let resolved_cwd = resolved_cwd.unwrap_or_else(|| host.inner.opts.default_cwd.clone());
    // A keyed launch has a thread id of its key: a retry after a crash or a refused first input finds that thread
    // and finishes it (PR 2 review), on the account the thread already has.
    let launch_id = dedupe_key.map(|key| {
        let digest: String = Sha256::digest(format!("remote-launch\n{key}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        ThreadId::new(format!("thr_{}", &digest[..32]))
    });
    let started = launch_id
        .as_ref()
        .and_then(|id| host.inner.store.card(id))
        .map(|card| card.engine.model_selection);
    let selection = match started {
        Some(selection) => selection,
        None => {
            // Without a selector only a selection the sender names is a named account: an older sender's fallback is
            // what its thread would have inherited.
            let start = StartAccount {
                named: account_selector.is_none() && model_selection.is_some(),
                selection: model_selection
                    .or_else(|| fallback_model_selection.map(|s| s.without_persistence()))
                    .unwrap_or_else(|| ModelSelection {
                        instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                        model: "default".to_owned(),
                        options: None,
                    }),
                selector: account_selector,
            };
            accounts_ready(host, &start).await;
            let runs = message.as_deref().is_some_and(|m| !m.trim().is_empty())
                || !files.attachments.is_empty();
            match resolve_start(&host.inner.providers, start, runs) {
                Ok(selection) => selection,
                Err(refused) => return refused,
            }
        }
    };
    if let Some(why) = unoffered_model(host.inner.providers.current().as_deref(), &selection) {
        return SurfaceResult::err(ErrorCode::Unavailable, "model_unavailable", why, false);
    }
    let effective_runtime_mode = start_runtime_mode(runtime_mode, Some(&caller_runtime_mode));
    if interaction_mode.is_none()
        && crate::core::is_plan_mode_selection(&effective_runtime_mode, &selection)
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "A legacy peer cannot establish Plan enforcement for this launch.",
            false,
        );
    }
    if let Some(mode) = &interaction_mode
        && let Err(error) = crate::core::check_child_plan_support(host, &selection, mode).await
    {
        return *error;
    }

    // Remote `task.create` runs as `ThreadKind::Worker` so depth-1 recursion limit holds across
    // peers (P0-2). Top-level `thread.launch` creates `ThreadKind::User`.
    let thread_kind = match work_kind {
        RemoteWorkKind::Task => ThreadKind::Worker,
        RemoteWorkKind::Launch => ThreadKind::User,
    };

    let origin_peer_env_id = match ProjectText::parse(&peer.node_id) {
        Ok(id) => id,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "invalid_peer_identity",
                "Authenticated peer node id is not a valid environment id",
                false,
            );
        }
    };
    // The launcher's machine as every client holds its cards: the device id bound to the authenticated Pen node
    // (else the Pen node id). Routing and authorization keep using the binding's `origin_peer_node_id`.
    let origin_env_id =
        bound_origin_environment_id(host.inner.mesh.pen_links_slot(), &peer.node_id)
            .unwrap_or(origin_peer_env_id);
    let origin_peer_name = if peer.name.is_empty() {
        peer.node_id.clone()
    } else {
        peer.name.clone()
    };
    let origin_thread_title = caller_thread_title
        .as_deref()
        .and_then(normalized_launcher_title)
        .or_else(|| {
            incoming_launched_by
                .as_ref()
                .and_then(|l| l.thread_title.as_deref())
                .and_then(normalized_launcher_title)
        });
    let derived_via = match work_kind {
        RemoteWorkKind::Launch => LaunchLineageVia::ThreadLaunch,
        RemoteWorkKind::Task => LaunchLineageVia::DelegateTask,
    };
    let origin_thread = match ProjectText::parse(caller_thread_id.as_str()) {
        Ok(id) if id.as_str() == caller_thread_id.as_str() => id,
        _ => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Remote caller thread id is invalid.",
                false,
            );
        }
    };
    let launched_by = Some(LaunchLineage {
        // SECURITY: Always bind kind, thread_id, via, and environment_id/label to the
        // RPC work_kind and Pen-authenticated peer identity; accept only title and run_id
        // from payload metadata.
        kind: LaunchLineageKind::Launch,
        thread_id: origin_thread,
        environment_id: Some(origin_env_id),
        environment_label: (!origin_peer_name.is_empty()).then(|| origin_peer_name.clone()),
        thread_title: origin_thread_title.clone(),
        via: Some(derived_via),
        work_kind: None,
        run_id: incoming_launched_by.as_ref().and_then(|l| l.run_id.clone()),
    });

    let workspace_root = goat2_host_worktree::home_path::expand_home_path(&resolved_cwd);
    if wants_worktree
        && !has_managed_repo
        && launch_id
            .as_ref()
            .and_then(|id| host.inner.store.card(id))
            .is_none()
        && let Some(refusal) = check_worktree_repository_refusal(&workspace_root).await
    {
        return refusal;
    }
    // Right before the thread exists: the sender's Pool brain fence, as this machine confirmed
    // it, still holds (a launch that waited past it creates nothing).
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    // The files' identity is reserved with the launch: a recovery names the same files, and the
    // final receipt keeps them (PR 2 review r2).
    let files_digest = granted
        .as_ref()
        .and_then(|(_, g)| manifest_digest(&g.manifest));
    if let Some(key) = dedupe_key {
        let mut guard = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.persisted.launch_receipts.get(key) {
            if existing.fingerprint != fingerprint || existing.attachments != files_digest {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId already used with different launch arguments or attachments",
                    false,
                );
            }
        } else {
            guard.persisted.launch_receipts.insert(
                key.to_owned(),
                LaunchReceipt {
                    fingerprint: fingerprint.to_owned(),
                    response: json!({ "pending": true }),
                    attachments: files_digest.clone(),
                },
            );
            if let Err(error) = host
                .inner
                .mesh
                .remote_dispatch()
                .persist_checked(&guard.persisted)
            {
                guard.persisted.launch_receipts.remove(key);
                tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", %error, "keyed remote launch not recorded");
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "This machine could not record the launch, so nothing was made; try again.",
                    true,
                );
            }
        }
    }
    // Again after the receipt was written: the sender's brain fence may have run out (#6312).
    let svc = host.inner.mesh.remote_dispatch();
    svc.pause_point("remote_launch_reserved").await;
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    let recovered = launch_id.as_ref().and_then(|id| host.inner.store.card(id));
    let is_recovered = recovered.is_some();
    // What the thread sends other bots counts with the run that launches it.
    if let (false, Some(place)) = (is_recovered, exchange)
        && let Err(refused) = (host.bot_runtime()).launch_arrives(
            host,
            &peer.node_id,
            &caller_thread_id,
            &correlation_id,
            &place,
        )
    {
        return refused;
    }
    let created = match recovered {
        Some(card) => Ok(card),
        None => create_thread_with_workspace(
            host,
            launch_id.clone(),
            NewThread {
                project_id: bound_project_id.clone(),
                kind: thread_kind,
                side_chat_of: None,
                title: title.clone(),
                bot_id: None,
                parent: None,
                launched_by,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode,
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection.clone(),
                    runtime_mode: effective_runtime_mode.clone(),
                    cwd: resolved_cwd,
                },
                // The origin host decided and checked the kind for its bot (S1b).
                bot_work_kind: incoming_bot_work_kind.map(Into::into),
            },
            workspace_strategy.map(|s| (workspace_root.as_path(), s)),
        ),
    };
    let card = match created {
        Ok(card) => card,
        // Refused at creation: the sender's brain fence ran out while the workspace was staged.
        Err(crate::store::StoreError::InvalidEvent(why))
            if why == crate::core::commands::BRAIN_PERMIT_RAN_OUT =>
        {
            return crate::bot::pool_brain::deadline_refusal();
        }
        Err(e) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                format!("Failed to create remote thread: {e}"),
                false,
            );
        }
    };

    // A recovered launch keeps the binding (and correlation id) its first attempt made.
    let kept = is_recovered
        .then(|| {
            host.inner
                .mesh
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .persisted
                .origin_bindings
                .get(card.id.as_str())
                .map(|b| b.correlation_id.clone())
        })
        .flatten();
    let correlation_id = kept.clone().unwrap_or(correlation_id);
    let binding = RemoteOriginBinding {
        thread_id: card.id.clone(),
        origin_peer_node_id: peer.node_id.clone(),
        origin_peer_name,
        origin_thread_id: caller_thread_id.clone(),
        origin_thread_title,
        correlation_id: correlation_id.clone(),
        notify_on_completion,
        report_delivery,
        work_kind,
        runtime_mode_ceiling: effective_runtime_mode,
        next_report_seq: 0,
        report_receipts: HashMap::new(),
        created_at: now_rfc3339(),
        completion_seq: None,
        personal_origin,
        inside_origin,
    };
    if kept.is_none() {
        {
            let mut guard = host
                .inner
                .mesh
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard
                .persisted
                .origin_bindings
                .insert(card.id.as_str().to_owned(), binding.clone());
            host.inner
                .mesh
                .remote_dispatch()
                .persist_locked(&guard.persisted);
        }

        // Subscribe to thread completion BEFORE dispatching initial input so fast runs are never missed.
        // Every launch is watched; the binding says whether completed run ends wake the origin.
        spawn_remote_completion_watcher(host.clone(), binding);
    }

    let mut run_id: Option<RunId> = None;
    let mut launch_status: Option<&'static str> = None;
    let message = message.filter(|m| !m.trim().is_empty());
    let first_key = client_request_id
        .as_deref()
        .map(|k| format!("remote:{}:{}:launch:{k}", peer.node_id, caller_thread_id))
        .unwrap_or_else(|| format!("remote:{}:launch", card.id));
    let first_sent = if is_recovered {
        match host.input_with_key(&card.id, &first_key).await {
            Ok(found) => found.is_some(),
            Err(refusal) => return *refusal,
        }
    } else {
        false
    };
    if first_sent {
        // The files were bound by the first input; this attempt's copies are not used.
        if let Some((grant, _)) = &granted {
            host.inner
                .mesh
                .remote_dispatch()
                .attachment_receiver()
                .finish(grant);
        }
        launch_status = Some(match host.inner.store.card(&card.id).map(|c| c.status) {
            Some(goat2_contracts::ThreadStatus::Running) => "running",
            _ => "queued",
        });
    } else if message.is_some() || !files.attachments.is_empty() {
        let message = message.unwrap_or_default();
        // Append the v1 remote reporting note (and origin boardId when launched by a thread) so
        // the remote agent knows how to call `origin.report` and `board.*` back to its origin.
        let initial_text = if incoming_launched_by.is_some() {
            let board_id = goat2_contracts::BoardId::for_owner(&caller_thread_id);
            format!(
                "{message}\n\n{REPORTING_NOTE}\nOrigin board: `{board_id}` (`board.join` / `board.post` / `board.read`)."
            )
        } else {
            format!("{message}\n\n{REPORTING_NOTE}")
        };
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::User,
            created_by: Some(goat2_contracts::Actor::Agent),
            // A peer's thread id is not a local thread: it labels nothing here and never feeds
            // sender_thread_id (v1 `apps/server/src/mcp/remoteSender.ts:52-56` @ 916b5ccc1b2).
            sender_thread_id: None,
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: initial_text,
            attachments: Vec::new(),
            mode: None,
            client_request_id: first_key.clone(),
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        match crate::mcp::agent_attachments::deliver(
            host,
            &card.id,
            input,
            files.attachments,
            crate::mcp::agent_attachments::Delivery::Input,
        )
        .await
        {
            Ok(InputAck { run_id: rid, .. }) => {
                if let Some((grant, _)) = &granted {
                    host.inner
                        .mesh
                        .remote_dispatch()
                        .attachment_receiver()
                        .finish(grant);
                }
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

    let mut out = json!({
        "threadId": card.id,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
        "modelSelection": selection,
        "runId": run_id,
        "status": launch_status,
        "watching": notify_on_completion,
        "standingInstructionsVersion": Value::Null,
        "report": { "correlationId": correlation_id },
        "reportingNote": REPORTING_NOTE,
    });
    if let Some(pid) = bound_project_id {
        out["projectId"] = json!(pid);
    }
    launch_cwds(host, &card, &mut out).await;
    if work_kind == RemoteWorkKind::Task {
        out["taskId"] = json!(card.id);
        if defaulted_cwd
            && scratch != Some(true)
            && let Some(cwd_str) = out.get("cwd").and_then(Value::as_str)
            && let Some(warn) = goat2_host_ports::mcp::remote_dispatch::home_cwd_warning(
                cwd_str,
                &completion::active_project_roots(host),
            )
        {
            out["cwdWarning"] = json!(warn);
        }
    }
    if let Some(key) = dedupe_key {
        let mut guard = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.persisted.launch_receipts.insert(
            key.to_owned(),
            LaunchReceipt {
                fingerprint: fingerprint.to_owned(),
                response: out.clone(),
                attachments: files_digest,
            },
        );
        host.inner
            .mesh
            .remote_dispatch()
            .persist_locked(&guard.persisted);
    }
    SurfaceResult::ok(out)
}
