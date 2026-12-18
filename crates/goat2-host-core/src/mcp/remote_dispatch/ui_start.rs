//! UI new-thread options, ref listing and thread start on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// UI peer launch: everything through the handshake is known to be pre-send.
pub(crate) async fn ui_new_thread_options(
    host: &Host,
    machine: &MachineRef,
) -> Result<goat2_contracts::MachineNewThreadOptions, crate::core::commands::Refused> {
    use crate::api::Reason;
    use crate::core::commands::Refused;
    let name = if machine.name.trim().is_empty() {
        &machine.node_id
    } else {
        &machine.name
    };
    let svc = &host.inner.mesh.remote_dispatch();
    let dialer = svc.current_dialer().ok_or_else(|| {
        Refused::passing(
            Reason::NotAvailable,
            format!("Cannot reach {name}: this machine is not connected to a Pen mesh"),
        )
    })?;
    let node = dialer.resolve_ui_device(&machine.node_id).ok_or_else(|| Refused::passing(
        Reason::NotAvailable, format!("{name} is not connected right now: it is offline, not running GOAT 2, or no longer in this Pen mesh")))?;
    let client = open_and_handshake_peer_rpc(svc, &node)
        .await
        .map_err(|error| {
            if let SurfaceResult::Error { error } = &error
                && error.reason == "remote_outdated"
            {
                return Refused::passing(
                    Reason::NotAvailable,
                    format!("{name} runs an older GOAT 2 that cannot provide new thread options; update it from Fleet"),
                );
            }
            let detail = match error {
                SurfaceResult::Error { error } => error.message,
                _ => "no answer".to_owned(),
            };
            Refused::passing(
                Reason::NotAvailable,
                format!("{name} is unreachable: {detail}"),
            )
        })?;
    if client.peer_node_id != node || client.peer_device_id != machine.node_id {
        return Err(Refused::passing(
            Reason::NotAvailable,
            format!(
                "{name} answered with a different machine identity; check Fleet for an identity alert"
            ),
        ));
    }
    let supports_add_project = client.supports_ui_remote_add_project;
    if !client.supports_ui_new_thread_options {
        return Err(Refused::passing(
            Reason::NotAvailable,
            format!(
                "{name} runs an older GOAT 2 that cannot provide new thread options; update it from Fleet"
            ),
        ));
    }
    // The PR panel offers a worktree checkout on this machine only when the owner prepares one there.
    let supports_pr_worktree =
        client.supports_ui_remote_panels && client.supports_ui_remote_pr_worktree;
    let supports_pr_templates =
        client.supports_ui_remote_panels && client.supports_ui_remote_pr_templates;
    let supports_repository_parent =
        client.supports_ui_remote_panels && client.supports_ui_remote_repository_parent;
    let supports_create_pr_fork = supports_repository_parent
        && client.supports_ui_list_refs
        && client.supports_ui_remote_create_pr_fork;
    let (response, _, _) = send_peer_rpc(client, PeerRpcBody::UiNewThreadOptions {})
        .await
        .map_err(|_| {
            Refused::passing(
                Reason::NotAvailable,
                format!("{name} is unreachable while loading new thread options"),
            )
        })?;
    if !response.ok {
        let detail = response
            .error
            .map(|e| e.message)
            .unwrap_or_else(|| "missing response".to_owned());
        return Err(Refused::passing(
            Reason::NotAvailable,
            format!("Cannot load new thread options from {name}: {detail}"),
        ));
    }
    let mut options: goat2_contracts::MachineNewThreadOptions =
        serde_json::from_value(response.value.unwrap_or_default()).map_err(|_| {
            Refused::passing(
                Reason::NotAvailable,
                format!("{name} returned invalid new thread options"),
            )
        })?;
    // The relaying host says whether that machine takes Add project from here (lane RP).
    // From the owner's hello in this handshake; owners never send it.
    options.add_project = supports_add_project;
    // This host's answer from the owner's hello in this handshake; whatever the owner's reply says is
    // replaced (owners never send it: an older origin's MachineNewThreadOptions denies unknown fields).
    options.pr_worktree_checkout = supports_pr_worktree;
    options.pr_templates = supports_pr_templates;
    options.repository_parent = supports_repository_parent;
    options.create_pr_fork = supports_create_pr_fork;
    Ok(options)
}

/// UI peer ref listing (`list_refs` with `machine`): lists a remote machine's Git refs through
/// Pen 2 peer RPC (`ui_list_refs/1`), or runs locally when `machine` names this host.
pub(crate) async fn ui_list_refs(
    host: &Host,
    machine: &MachineRef,
    request: crate::vcs_refs::ListRefsRequest,
) -> Result<goat2_contracts::VcsListRefsResult, goat2_contracts::CommandError> {
    use crate::api::{Reason, command_error};
    if local_device_id(host).await.as_deref() == Some(machine.node_id.as_str()) {
        return tokio::task::spawn_blocking(move || crate::vcs_refs::list_refs(&request))
            .await
            .map_err(|error| {
                command_error(Reason::Internal, format!("list_refs stopped: {error}"))
            })?
            .map_err(|error| crate::vcs_refs::error_reply(&error));
    }
    let name = if machine.name.trim().is_empty() {
        &machine.node_id
    } else {
        &machine.name
    };
    let retryable_unavailable = |message: String| {
        let mut err = command_error(Reason::NotAvailable, message);
        err.retryable = true;
        err
    };
    let svc = &host.inner.mesh.remote_dispatch();
    let dialer = svc.current_dialer().ok_or_else(|| {
        retryable_unavailable(format!(
            "Cannot reach {name}: this machine is not connected to a Pen mesh"
        ))
    })?;
    let node = dialer.resolve_ui_device(&machine.node_id).ok_or_else(|| {
        retryable_unavailable(format!(
            "{name} is not connected right now: it is offline, not running GOAT 2, or no longer in this Pen mesh"
        ))
    })?;
    let client = open_and_handshake_peer_rpc(svc, &node)
        .await
        .map_err(|error| {
            if let SurfaceResult::Error { error } = &error
                && error.reason == "remote_outdated"
            {
                return command_error(
                    Reason::NotAvailable,
                    format!(
                        "{name} runs an older GOAT 2 that cannot list branches for remote worktrees; update it from Fleet"
                    ),
                );
            }
            let detail = match error {
                SurfaceResult::Error { error } => error.message,
                _ => "no answer".to_owned(),
            };
            retryable_unavailable(format!("{name} is unreachable: {detail}"))
        })?;
    if client.peer_node_id != node || client.peer_device_id != machine.node_id {
        return Err(command_error(
            Reason::NotAvailable,
            format!(
                "{name} answered with a different machine identity; check Fleet for an identity alert"
            ),
        ));
    }
    if !client.supports_ui_list_refs {
        return Err(command_error(
            Reason::NotAvailable,
            format!(
                "{name} runs an older GOAT 2 that cannot list branches for remote worktrees; update it from Fleet"
            ),
        ));
    }
    let wire_request = UiListRefsRequest {
        cwd: request.cwd,
        query: request.query,
        cursor: request.cursor,
        include_matching_remote_refs: request.include_matching_remote_refs,
        ref_kind: request.ref_kind,
        limit: request.limit,
    };
    let (response, _, _) = send_peer_rpc(
        client,
        PeerRpcBody::UiListRefs {
            request: wire_request,
        },
    )
    .await
    .map_err(|result| {
        if let SurfaceResult::Error { error } = result
            && (error.reason == "payload_too_large"
                || (error.code == ErrorCode::Internal && error.reason == "internal"))
        {
            return goat2_contracts::CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            };
        }
        retryable_unavailable(format!("{name} is unreachable while loading branches"))
    })?;
    if !response.ok {
        return Err(match response.error {
            Some(error) => goat2_contracts::CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: None,
            },
            None => retryable_unavailable(format!(
                "Cannot load branches from {name}: missing response"
            )),
        });
    }
    serde_json::from_value(response.value.unwrap_or_default())
        .map_err(|_| retryable_unavailable(format!("{name} returned an invalid branch list")))
}

pub(crate) async fn ui_start_remote(
    host: &Host,
    machine: &MachineRef,
    request: UiStartRequest,
) -> Result<crate::api::CommandValue, crate::core::commands::Refused> {
    use crate::api::{Reason, command_error};
    use crate::core::commands::Refused;
    let svc = &host.inner.mesh.remote_dispatch();
    let dialer = svc.current_dialer().ok_or_else(|| {
        Refused::passing(
            Reason::NotAvailable,
            "Cannot reach that machine: this machine is not connected to a Pen mesh",
        )
    })?;
    let node = dialer.resolve_ui_device(&machine.node_id).ok_or_else(|| {
        Refused::passing(
            Reason::NotAvailable,
            "That machine is not connected right now: it is offline, not running GOAT 2, or no longer in this Pen mesh",
        )
    })?;
    check_target_placement_admission(host, &machine.node_id, "ui", &request.client_request_id)
        .map_err(|_| {
            Refused::passing(
                Reason::NotAvailable,
                "That machine is cordoned or draining: new threads are paused there",
            )
        })?;
    let client = open_and_handshake_peer_rpc(svc, &node).await.map_err(|e| {
        let detail = match e {
            SurfaceResult::Error { error } => error.message,
            _ => "no answer".to_owned(),
        };
        Refused::passing(
            Reason::NotAvailable,
            format!("Could not start the thread: {detail}"),
        )
    })?;
    if client.peer_node_id != node || client.peer_device_id != machine.node_id {
        return Err(Refused::passing(
            Reason::NotAvailable,
            format!(
                "{} answered with a different machine identity; check Fleet for an identity alert",
                client.peer_name
            ),
        ));
    }
    if !client.supports_ui_start {
        return Err(Refused::passing(
            Reason::NotAvailable,
            format!(
                "{} runs an older GOAT 2 that cannot start threads for other machines; update it from Fleet",
                client.peer_name
            ),
        ));
    }
    let mut request = request;
    request.workspace_strategy = prepare_ui_remote_repo_strategy(
        request.workspace_strategy,
        request.project_id.as_ref(),
        request.cwd.as_deref(),
        client.supports_remote_repo_bootstrap,
        &client.peer_name,
    )
    .map_err(|(r, msg)| Refused::passing(r, msg))?;
    if (request.interaction_mode.is_some()
        || selects_plan(
            None,
            request.runtime_mode.as_ref(),
            Some(&request.model_selection),
        ))
        && !client.supports_ui_start_interaction
    {
        return Err(Refused::passing(
            Reason::NotAllowed,
            format!(
                "{} cannot preserve the requested interaction mode; update it from Fleet",
                client.peer_name
            ),
        ));
    }
    let peer_name = client.peer_name.clone();
    if let Some(ended) = caller_authority_ended() {
        return Err(ended.into());
    }
    let (response, _, _) = send_peer_rpc(client, PeerRpcBody::UiStartThread { request })
        .await
        .map_err(|_| {
            Refused::passing(
                Reason::UnknownOutcome,
                "remote launch outcome is unknown; retry with the same key",
            )
        })?;
    if response.ok {
        let value = serde_json::from_value(response.value.unwrap_or_default()).map_err(|_| {
            Refused::passing(
                Reason::UnknownOutcome,
                "invalid remote receipt; retry with the same key",
            )
        })?;
        svc.record_card_hold(host, &machine.node_id);
        return Ok(value);
    }
    let Some(error) = response.error else {
        return Err(Refused::passing(
            Reason::UnknownOutcome,
            "missing remote receipt",
        ));
    };
    match error.reason.as_str() {
        "idempotency_conflict" | "idempotency_mismatch" => {
            Err(command_error(Reason::IdempotencyConflict, error.message).into())
        }
        "unknown_outcome" | "outcome_unknown" => {
            Err(Refused::passing(Reason::UnknownOutcome, error.message))
        }
        "not_available" | "placement_cordoned" | "too_many_requests" => {
            Err(Refused::passing(Reason::NotAvailable, error.message))
        }
        // The receiver's project lookup names only an id; say which machine lost it and what to do.
        "project_not_found" | "project_archived" => Err(crate::api::CommandError {
            code: error.code,
            reason: error.reason,
            message: format!(
                "{peer_name} no longer has that project (it was removed or archived there); choose another project"
            ),
            retryable: false,
            details: None,
        }
        .into()),
        _ => Err(crate::api::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        }
        .into()),
    }
}

pub(super) fn normalized_launcher_title(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| clamp_chars(trimmed, CARD_TITLE_MAX_CHARS))
}

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) fn emit_thread_created_item(
    host: &Host,
    caller: &Caller,
    target_thread_id: &ThreadId,
    target_title: &str,
    target_run_id: Option<RunId>,
    target_selection: &ModelSelection,
    correlation_id: &str,
    target: Option<(MachineRef, String)>,
) {
    let now = now_rfc3339();
    let (target_machine, target_peer_node_id) = target.unzip();
    let item = TurnItem {
        id: ItemId::new(format!("launch:{correlation_id}")),
        thread_id: caller.thread_id.clone(),
        run_id: Some(caller.run_id.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Completed,
        title: normalized_launcher_title(target_title),
        started_at: Some(now.clone()),
        completed_at: Some(now.clone()),
        updated_at: now,
        body: TurnItemBody::ThreadCreated {
            target_thread_id: target_thread_id.clone(),
            target_run_id,
            target_provider_instance_id: target_selection.instance_id.clone(),
            target_model: target_selection.model.clone(),
            target_machine,
            target_peer_node_id,
        },
    };
    if let Err(e) = host.append(
        &caller.thread_id,
        vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: caller.run_id.clone(),
            item,
            engine_locator: None,
            blob: None,
        }))],
    ) {
        tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch",
            thread = %caller.thread_id,
            target = %target_thread_id,
            error = %e,
            "failed to append thread_created timeline item"
        );
    }
}

pub(crate) fn resolve_outside_client_model_selection(
    host: &Host,
    project_id: Option<&ProjectId>,
) -> Option<ModelSelection> {
    let catalog = host.inner.providers.current();
    let provider_enabled = |instance_id: &str| -> bool {
        if let Some(list) = catalog.as_ref() {
            return list
                .iter()
                .find(|e| e.instance_id.as_str() == instance_id)
                .is_some_and(|e| e.enabled);
        }
        host.inner
            .providers
            .instance(instance_id)
            .is_some_and(|i| i.enabled)
    };
    if let Some(sel) = project_id
        .and_then(|pid| {
            host.inner
                .forge
                .projects()
                .as_ref()
                .ok()
                .and_then(|projects| projects.get(pid, false))
        })
        .and_then(|p| p.default_model_selection)
        .filter(|sel| provider_enabled(sel.instance_id.as_str()))
    {
        return Some(sel.without_persistence());
    }
    if let Some(sel) = catalog
        .as_deref()
        .and_then(crate::bot::models::best_provider_selection)
    {
        return Some(sel);
    }
    if let Some(sel) = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .map(|b| b.default_model_selection)
        .filter(|sel| provider_enabled(sel.instance_id.as_str()))
    {
        return Some(sel.without_persistence());
    }
    for instance_id in host.inner.providers.instance_ids() {
        if let Some(inst) = host.inner.providers.instance(&instance_id)
            && inst.enabled
        {
            let model = if inst.driver == "codex" {
                crate::core::commands::DEFAULT_CODEX_MODEL.to_owned()
            } else {
                "default".to_owned()
            };
            return Some(ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new(inst.instance_id),
                model,
                options: None,
            });
        }
    }
    None
}

// ------------------------------------------------------------------ MCP Handlers (Caller / Local)

/// `thread.launch` MCP handler (local + remote Pen 2 dispatch).
pub(super) fn requires_remote_session_capabilities(
    host: &Host,
    caller: Option<&ThreadCard>,
    requested: Option<goat2_contracts::bot::BotSessionCapabilities>,
) -> bool {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    requested.is_some_and(|caps| caps != Caps::PERSONAL_CAPABILITIES)
        || caller.is_some_and(|card| {
            card.kind != ThreadKind::User
                || card.parent.is_some()
                || card.launched_by.is_some()
                || card.side_chat_of.is_some()
                || card.forked_from.is_some()
                || !matches!(
                    crate::core::actor::resolve_owning_bot_status(host, card),
                    crate::core::actor::OwningBotResolution::NotABot
                )
                || crate::bot::capabilities::effective_thread_capabilities(host, &card.id)
                    != Caps::PERSONAL_CAPABILITIES
        })
}
