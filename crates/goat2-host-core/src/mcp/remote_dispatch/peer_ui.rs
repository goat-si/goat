//! Peer-side UI thread start, side chat, OpenCodex and fleet RPCs, and peer workspace checks.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// Confines peer `UiListRefs` `cwd` to canonical paths inside a live registered project's
/// `workspace_root` or an existing non-archived thread's explicit workspace (`root` /
/// `worktree_path`), and verifies that any discovered git repository root also stays inside that
/// boundary so peers cannot probe arbitrary host repositories or directory existence.
pub(super) async fn validate_peer_list_refs_cwd(
    host: &Host,
    raw_cwd: &str,
) -> Result<String, SurfaceResult> {
    let req_path = PathBuf::from(raw_cwd);
    if !req_path.is_absolute() {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "invalid list_refs request",
            false,
        ));
    }

    let mut allowed_roots = Vec::<PathBuf>::new();
    if let Ok(rx) = host.watch_projects() {
        for project in rx.borrow().iter() {
            if project.archived_at.is_none() && project.deleted_at.is_none() {
                let root = project.workspace_root.as_str().trim();
                if !root.is_empty() {
                    allowed_roots.push(PathBuf::from(root));
                }
            }
        }
    }
    for card in host.store().cards() {
        if card.archived_at.is_some() {
            continue;
        }
        if let Some(workspace) = &card.workspace {
            let root = workspace.root.trim();
            if !root.is_empty() {
                allowed_roots.push(PathBuf::from(root));
            }
            if let Some(wt) = workspace
                .worktree_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                allowed_roots.push(PathBuf::from(wt));
            }
        }
    }

    let denied = || {
        SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "cwd is not inside a registered project or thread workspace",
            false,
        )
    };
    if allowed_roots.is_empty() {
        return Err(denied());
    }

    let probe_target = req_path.clone();
    let validated = goat2_host_worktree::fs_gate::probe(probe_target, move || {
        let canonical_req = std::fs::canonicalize(&req_path).ok()?;
        // Pick the outermost matching registered root so nested registered projects inside a
        // registered parent repository remain valid while unregistered parent repositories stay
        // outside `canonical_root`.
        let mut matched_root: Option<PathBuf> = None;
        for root in allowed_roots {
            let Ok(canonical_root) = std::fs::canonicalize(&root) else {
                continue;
            };
            if canonical_req.starts_with(&canonical_root) {
                let replace = matched_root.as_ref().is_none_or(|best| {
                    canonical_root.components().count() < best.components().count()
                });
                if replace {
                    matched_root = Some(canonical_root);
                }
            }
        }
        let canonical_root = matched_root?;
        let canonical_cwd = canonical_req.to_str()?.to_owned();
        Some(
            goat2_host_ports::ws::remote_panel::validate::ValidatedWorkspace {
                canonical_root,
                canonical_cwd,
            },
        )
    })
    .await
    .map_err(|err| {
        let err = goat2_host_ports::ws::remote_panel::validate::fs_gate_error(err);
        SurfaceResult::err(err.code, err.reason, err.message, err.retryable)
    })?
    .ok_or_else(denied)?;

    crate::ws::remote_panel::validate_peer_git_repo_boundary(&validated)
        .await
        .map_err(|err| SurfaceResult::err(err.code, err.reason, err.message, err.retryable))?;

    Ok(validated.canonical_cwd)
}

pub(super) async fn handle_ui_start(
    host: &Host,
    peer: &Peer,
    request: UiStartRequest,
) -> SurfaceResult {
    let svc = host.inner.mesh.remote_dispatch();
    if svc.ui_receipt_store_unreadable {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "UI receipt store is unreadable",
            true,
        );
    }
    if !valid_id_token(&request.client_request_id)
        || request
            .runtime_mode
            .as_ref()
            .is_some_and(|m| crate::bot::routing::exceeds(&RuntimeMode::FullAccess, m))
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "invalid UI launch request",
            false,
        );
    }
    let client_request_id = request.client_request_id.clone();
    let (key, fingerprint, command, attachments) =
        match crate::mcp::remote_attachments::prepare_ui_start_command(peer, request) {
            Ok(prepared) => prepared,
            Err(refused) => return refused,
        };
    let mut attachments_verified = true;
    if let Some(attachments) = attachments {
        // Only skip ownership verification for a settled, fingerprint-matching receipt (never removed).
        let settled_replay = svc
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .persisted
            .ui_launch_receipts
            .get(&key)
            .is_some_and(|r| r.fingerprint == fingerprint && r.reply.is_some());
        if settled_replay {
            attachments_verified = false;
        } else if !crate::mcp::remote_attachments::verify_ui_start_peer_attachments(
            host.inner.files.uploads().clone(),
            peer.node_id.clone(),
            attachments,
        )
        .await
        {
            return crate::mcp::remote_attachments::ui_start_attachments_denied();
        }
    }
    Box::pin(run_ui_start(
        host,
        &peer.node_id,
        key,
        fingerprint,
        &client_request_id,
        command,
        attachments_verified,
    ))
    .await
}

/// The owner's durable start for a person on another machine (`key` is peer-scoped).
pub(super) async fn run_ui_start(
    host: &Host,
    placer: &str,
    key: String,
    fingerprint: String,
    correlation_id: &str,
    command: goat2_contracts::ClientFrame,
    attachments_verified: bool,
) -> SurfaceResult {
    if host
        .inner
        .mesh
        .remote_dispatch()
        .ui_receipt_store_unreadable
    {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "UI receipt store is unreadable",
            true,
        );
    }
    let svc = &host.inner.mesh.remote_dispatch();
    let local_id = local_device_id(host).await;
    let admission = match local_id {
        Some(id) => check_target_placement_admission(host, &id, placer, correlation_id).err(),
        None => {
            let registry = crate::control::machine::drain_registry_for_host(host);
            if registry.is_corrupt() || !registry.snapshot().is_empty() {
                Some(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "local identity unavailable",
                    true,
                ))
            } else {
                None
            }
        }
    };
    let (mut rx, owner) = {
        let mut state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(receipt) = state.persisted.ui_launch_receipts.get(&key) {
            if receipt.fingerprint != fingerprint {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_conflict",
                    "key already used with different arguments",
                    false,
                );
            }
            if let Some(reply) = &receipt.reply {
                let reply = reply.clone();
                if svc.persist_ui_locked(&state.persisted).is_err() {
                    return SurfaceResult::err(
                        ErrorCode::UnknownOutcome,
                        "unknown_outcome",
                        "launch receipt could not be persisted",
                        true,
                    );
                }
                return ui_reply_surface(reply);
            }
            if let Some((_, rx)) = state.in_flight_launches.get(&key) {
                (rx.clone(), None)
            } else {
                return SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    "launch receipt is incomplete; manual reconciliation required",
                    true,
                );
            }
        } else {
            if !attachments_verified {
                return crate::mcp::remote_attachments::ui_start_attachments_denied();
            }
            if admission.is_some() {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "local placement unavailable",
                    true,
                );
            }
            state.persisted.ui_launch_receipts.insert(
                key.clone(),
                UiLaunchReceipt {
                    fingerprint: fingerprint.clone(),
                    reply: None,
                },
            );
            if svc.persist_ui_locked(&state.persisted).is_err() {
                state.persisted.ui_launch_receipts.remove(&key);
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "could not persist launch reservation",
                    true,
                );
            }
            let (tx, rx) = watch::channel(None);
            state
                .in_flight_launches
                .insert(key.clone(), (fingerprint, rx.clone()));
            (rx, Some(tx))
        }
    };
    if let Some(tx) = owner {
        let host = host.clone();
        let key = key.clone();
        tokio::spawn(async move {
            let reply = host.command(command).await;
            let svc = &host.inner.mesh.remote_dispatch();
            let mut state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
            // Only a started thread (or an unknown outcome) is remembered for the key: a refusal is
            // dropped so the person's identical retry runs again once its cause is gone.
            let definite_refusal = reply
                .as_ref()
                .is_err_and(|e| e.reason != "unknown_outcome" && e.reason != "outcome_unknown");
            if definite_refusal {
                state.persisted.ui_launch_receipts.remove(&key);
            } else if let Some(receipt) = state.persisted.ui_launch_receipts.get_mut(&key) {
                receipt.reply = Some(reply.clone());
            }
            let result = if svc.persist_ui_locked(&state.persisted).is_ok() {
                ui_reply_surface(reply)
            } else {
                SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    "launch completed but receipt could not be persisted",
                    true,
                )
            };
            state.in_flight_launches.remove(&key);
            drop(state);
            tx.send_replace(Some(result));
        });
    }
    loop {
        if let Some(result) = rx.borrow().clone() {
            return result;
        }
        if rx.changed().await.is_err() {
            return SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "launch interrupted",
                true,
            );
        }
    }
}

pub(super) async fn ui_remove_worktree(
    host: &Host,
    peer: &Peer,
    frame: goat2_contracts::ClientFrame,
    req_id: String,
) -> PeerRpcResponse {
    let Some(request_id) = frame.client_request_id() else {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::InvalidRequest,
            "invalid_request",
            "A removal requires a request ID",
            false,
        );
    };
    let key = peer_workspace_request_id(&peer.node_id, request_id);
    let reply = Box::pin(crate::core::commands::remove_peer_thread_worktree(
        host, frame, &key,
    ))
    .await;
    encode_ui_reply(req_id, reply)
}

/// A forwarded thread command's answer on `/mesh/rpc`: the owner's own command reply.
pub(super) fn encode_ui_reply(req_id: String, reply: crate::api::CommandReply) -> PeerRpcResponse {
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The result could not be encoded; retry with the same request key",
            true,
        ),
    }
}

/// A person's side chat of one of this host's threads, from another machine
/// (`ui_thread_control.side_chat_fork/1`): started through [run_ui_start] under a key scoped to
/// the sending peer, so a retry after a lost reply or a restart replays the same side chat.
pub(super) async fn ui_side_chat_start(
    host: &Host,
    peer: &Peer,
    client_request_id: String,
    title: Option<String>,
    parent: ThreadId,
) -> crate::api::CommandReply {
    if !valid_id_token(&client_request_id) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "invalid side chat request",
        ));
    }
    let key = format!("{}:ui-side:{client_request_id}", peer.node_id);
    let fingerprint = {
        use sha2::Digest;
        let args = serde_json::json!({"title": title, "sideChatOf": parent});
        format!("{:x}", sha2::Sha256::digest(args.to_string()))
    };
    let command = goat2_contracts::ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        req_id: key.clone(),
        client_request_id: key.clone(),
        kind: ThreadKind::User,
        title,
        bot_id: None,
        parent: None,
        side_chat_of: Some(parent),
        machine: None,
        model_selection: None,
        runtime_mode: None,
        cwd: None,
        text: None,
        attachments: None,
        context_records: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    };
    match Box::pin(run_ui_start(
        host,
        &peer.node_id,
        key,
        fingerprint,
        &client_request_id,
        command,
        true,
    ))
    .await
    {
        SurfaceResult::Ok { value, .. } => serde_json::from_value(value).map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::UnknownOutcome,
                "invalid side chat receipt; retry with the same key",
            )
        }),
        SurfaceResult::Error { error } => Err(goat2_contracts::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }),
        _ => Err(crate::api::command_error(
            crate::api::Reason::Internal,
            "unexpected side chat result",
        )),
    }
}

pub(super) fn ui_reply_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(serde_json::to_value(value).unwrap_or_default()),
        Err(error) => SurfaceResult::err(error.code, error.reason, error.message, error.retryable),
    }
}

/// Route a person's command to the device bound to its machine id. The peer's reply is the
/// original local command reply, including its idempotency and refusal details.
/// Whether a forwarded change or start turns Plan on by any route the host reads as Plan: an
/// explicit interactionMode, a Plan option, or a legacy Plan runtime mode or option value
/// (`is_plan_mode_selection`). Peers without Plan enforcement must not receive any of them.
pub(super) fn selects_plan(
    interaction_mode: Option<&goat2_contracts::ProviderInteractionMode>,
    runtime_mode: Option<&RuntimeMode>,
    model_selection: Option<&ModelSelection>,
) -> bool {
    interaction_mode
        .is_some_and(|mode| !matches!(mode, goat2_contracts::ProviderInteractionMode::Default))
        || runtime_mode.is_some_and(|mode| {
            matches!(mode, RuntimeMode::Unknown(raw) if goat2_host_ports::core::mcp_ops::is_plan_mode_key(raw))
        })
        || model_selection.is_some_and(|selection| {
            goat2_host_ports::core::is_plan_mode_selection(
                runtime_mode.unwrap_or(&RuntimeMode::FullAccess),
                selection,
            )
        })
}

/// The Home asks one Child (by its Pen device id) for a fenced sync bound to `link_id` (P1-03.1). Anything after the
/// request went out, including an answer this build cannot read, is an unknown outcome: the sync may have run.
pub(crate) async fn opencodex_child_sync_rpc(
    host: &Host,
    device_id: &str,
    link_id: &str,
    deadline: Duration,
) -> goat2_host_service::service::opencodex_child_sync::ChildSyncAnswer {
    use goat2_contracts::OpenCodexSyncUnknownCauseKnown;
    use goat2_host_service::service::opencodex_child_sync::{
        ChildSyncAnswer, RPC_MARGIN, one_line,
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
            Ok(client) => client,
            Err(SurfaceResult::Error { error }) => {
                return ChildSyncAnswer::Unreachable(one_line(&error.message));
            }
            Err(_) => return ChildSyncAnswer::Unreachable("no answer to the handshake".to_owned()),
        };
    if client.peer_device_id != device_id {
        return ChildSyncAnswer::Unreachable("the machine's identity changed".to_owned());
    }
    if !client.supports_opencodex_child_sync {
        return ChildSyncAnswer::TooOld;
    }
    client.deadline = tokio::time::Instant::now() + deadline + RPC_MARGIN;
    let lost = || ChildSyncAnswer::Lost(OpenCodexSyncUnknownCauseKnown::StreamLost.into());
    let response = match send_peer_rpc(
        client,
        PeerRpcBody::OpencodexChildSync {
            link_id: link_id.to_owned(),
        },
    )
    .await
    {
        Ok((response, _, _)) => response,
        Err(SurfaceResult::Error { error }) if error.code == ErrorCode::Timeout => {
            return ChildSyncAnswer::Lost(OpenCodexSyncUnknownCauseKnown::TimedOut.into());
        }
        Err(_) => return lost(),
    };
    if !response.ok {
        // Refused before anything ran (no access, a malformed request): nothing changed there.
        let message = response
            .error
            .map_or_else(|| "refused".to_owned(), |e| e.message);
        return ChildSyncAnswer::Answered(goat2_contracts::OpenCodexChildSyncOutcome::Failed {
            error: one_line(&format!("the machine refused: {message}")),
        });
    }
    match response
        .value
        .map(serde_json::from_value::<goat2_contracts::OpenCodexChildSyncOutcome>)
    {
        Some(Ok(outcome)) => ChildSyncAnswer::Answered(outcome),
        _ => lost(),
    }
}

/// Asks one Pen member (by its device id) for its own update report (#4264), within `wait` from dial to answer.
pub(crate) async fn fleet_update_report_rpc(
    host: &Host,
    device_id: &str,
    include_runtimes: bool,
    wait: Duration,
    relayed: bool,
    hub: Option<bool>,
) -> goat2_host_service::service::fleet_member::MemberReport {
    use goat2_host_service::service::fleet_member::MemberReport;
    let one_line = goat2_host_service::service::opencodex_child_sync::one_line;
    let ask = async {
        let mut client =
            match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
                Ok(client) => client,
                Err(SurfaceResult::Error { error }) => {
                    return MemberReport::Unreachable(one_line(&error.message));
                }
                Err(_) => {
                    return MemberReport::Unreachable("no answer to the handshake".to_owned());
                }
            };
        if client.peer_device_id != device_id {
            return MemberReport::Unreachable("the machine's identity changed".to_owned());
        }
        if !client.supports_fleet_update_report
            || (hub.is_some() && !client.supports_fleet_update_hub)
        {
            return MemberReport::TooOld;
        }
        // A member that also applies its own updates over Pen keeps its rows as it marks them.
        let applies_itself = hub.is_none() && client.supports_fleet_update_apply;
        client.deadline = client.deadline.max(tokio::time::Instant::now() + wait);
        let body = PeerRpcBody::FleetUpdateReport {
            include_runtimes,
            fleet: hub.is_some(),
            force: hub.unwrap_or(false),
        };
        match send_peer_rpc(client, body).await {
            Ok((response, _, _)) => {
                MemberReport::from_response(response.fleet_answer(), applies_itself)
            }
            Err(SurfaceResult::Error { error }) if error.code == ErrorCode::Timeout => {
                MemberReport::NoAnswer { relayed }
            }
            Err(SurfaceResult::Error { error }) => {
                MemberReport::Unreachable(one_line(&error.message))
            }
            Err(_) => MemberReport::Unreachable("the answer was lost".to_owned()),
        }
    };
    tokio::time::timeout(wait, ask)
        .await
        .unwrap_or(MemberReport::NoAnswer { relayed })
}

/// What a member answered when this hub asked it to set its own drain state (#4438).
#[derive(Debug)]
pub enum MachineDrainAnswer {
    /// The member ran the transition on itself: its result, or its own refusal (`not_draining`, ...).
    Answered(Box<SurfaceResult>),
    /// The member runs a GOAT 2 without [goat2_host_peer::peer::MESH_CAP_MACHINE_DRAIN]; nothing was sent.
    Outdated,
    /// The member was not reached (dial, handshake or identity); nothing was sent.
    Unreachable(String),
    /// The request left but no answer came back: the member may or may not have applied it.
    Unknown(String),
}

/// Asks one Pen member (by its device id) to apply `action` to its own drain registry (#4438). It first reads the
/// member's drain fence, then sends the change naming that fence on the same stream: the member refuses it
/// (`drain_changed`) if anything changed in between, so a request that arrives late never undoes a later one.
pub async fn machine_drain_rpc(
    host: &Host,
    device_id: &str,
    action: goat2_host_peer::rpc::MachineDrainAction,
) -> MachineDrainAnswer {
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
            Ok(client) => client,
            Err(SurfaceResult::Error { error }) if error.reason == "remote_outdated" => {
                return MachineDrainAnswer::Outdated;
            }
            Err(SurfaceResult::Error { error }) => {
                return MachineDrainAnswer::Unreachable(error.message);
            }
            Err(_) => {
                return MachineDrainAnswer::Unreachable("no answer to the handshake".to_owned());
            }
        };
    if client.peer_device_id != device_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Unreachable("the machine's identity changed".to_owned());
    }
    if !client.supports_machine_drain {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Outdated;
    }
    let deadline = client.deadline;
    let read = rpc_round_trip(
        &mut client,
        PeerRpcBody::MachineDrain {
            action: goat2_host_peer::rpc::MachineDrainAction::Read,
            if_fence: None,
        },
        deadline,
    )
    .await;
    let fence = match read {
        Ok(response) => match response.into_surface() {
            SurfaceResult::Ok { value, .. } => value
                .get("fence")
                .and_then(Value::as_str)
                .map(str::to_owned),
            refusal => {
                let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None))
                    .await;
                return MachineDrainAnswer::Answered(Box::new(refusal));
            }
        },
        // Nothing changed yet: the read failed before any change left.
        Err(SurfaceResult::Error { error }) => {
            return MachineDrainAnswer::Unreachable(error.message);
        }
        Err(_) => return MachineDrainAnswer::Unreachable("no answer to the read".to_owned()),
    };
    let Some(fence) = fence else {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Unreachable(
            "the machine answered without a drain fence".to_owned(),
        );
    };
    let body = PeerRpcBody::MachineDrain {
        action,
        if_fence: Some(fence),
    };
    match send_peer_rpc(client, body).await {
        Ok((response, _, _)) => MachineDrainAnswer::Answered(Box::new(response.into_surface())),
        Err(SurfaceResult::Error { error }) => MachineDrainAnswer::Unknown(error.message),
        Err(_) => MachineDrainAnswer::Unknown("the answer was lost".to_owned()),
    }
}

/// Which fleet capability a [fleet_peer_call] needs the member to advertise (#4437).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleetPeerCap {
    Decommission,
    Forget,
}

/// Sends one decommission-family request (#4437: [PeerRpcBody::MachineDecommission] or [PeerRpcBody::MachineForget])
/// to the Pen member `device_id`, which must advertise `cap`. A member without it gets nothing
/// ([MachineDrainAnswer::Outdated]); a request that left without an answer is [MachineDrainAnswer::Unknown].
pub async fn fleet_peer_call(
    host: &Host,
    device_id: &str,
    cap: FleetPeerCap,
    body: PeerRpcBody,
) -> MachineDrainAnswer {
    let client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
            Ok(client) => client,
            Err(SurfaceResult::Error { error }) if error.reason == "remote_outdated" => {
                return MachineDrainAnswer::Outdated;
            }
            Err(SurfaceResult::Error { error }) => {
                return MachineDrainAnswer::Unreachable(error.message);
            }
            Err(_) => {
                return MachineDrainAnswer::Unreachable("no answer to the handshake".to_owned());
            }
        };
    if client.peer_device_id != device_id {
        let mut client = client;
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Unreachable("the machine's identity changed".to_owned());
    }
    let supported = match cap {
        FleetPeerCap::Decommission => client.supports_machine_decommission,
        FleetPeerCap::Forget => client.supports_machine_forget,
    };
    if !supported {
        let mut client = client;
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Outdated;
    }
    match send_peer_rpc(client, body).await {
        Ok((response, _, _)) => MachineDrainAnswer::Answered(Box::new(response.into_surface())),
        Err(SurfaceResult::Error { error }) => MachineDrainAnswer::Unknown(error.message),
        Err(_) => MachineDrainAnswer::Unknown("the answer was lost".to_owned()),
    }
}

/// Asks one Pen member (by its device id) to apply its own rows `server_ids` and `runtime_ids` (keyed `local:...`),
/// waiting at most `wait` from dial to answer. Anything after the request went out without an answer, including an
/// answer this build cannot read, is an unknown outcome: the updates may have run there.
pub(crate) async fn fleet_update_apply_rpc(
    host: &Host,
    device_id: &str,
    server_ids: Vec<String>,
    runtime_ids: Vec<String>,
    wait: Duration,
    force: bool,
    hub: bool,
) -> goat2_host_service::service::fleet_member::MemberApply {
    use goat2_host_service::service::fleet_member::MemberApply;
    let one_line = goat2_host_service::service::opencodex_child_sync::one_line;
    let deadline = tokio::time::Instant::now() + wait;
    let dial = tokio::time::timeout_at(
        deadline,
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id),
    );
    let mut client = match dial.await {
        Ok(Ok(client)) => client,
        Ok(Err(SurfaceResult::Error { error })) => {
            return MemberApply::NotRun(one_line(&error.message));
        }
        Ok(Err(_)) => return MemberApply::NotRun("no answer to the handshake".to_owned()),
        Err(_) => return MemberApply::NotRun("it did not answer the handshake in time".to_owned()),
    };
    if client.peer_device_id != device_id {
        return MemberApply::NotRun("the machine's identity changed".to_owned());
    }
    if hub && !client.supports_fleet_update_hub {
        return MemberApply::NotRun("its Hub runs an older GOAT 2 that cannot update the fleet for other machines; update GOAT 2 on the Hub".into());
    }
    if !client.supports_fleet_update_apply {
        return MemberApply::NotRun(
            "it runs an older GOAT 2 that cannot apply its updates over Pen; update GOAT 2 on that machine itself"
                .to_owned(),
        );
    }
    client.deadline = deadline;
    // #4750: only a member that holds its own threads may get an unforced apply; `force` goes only to one that
    // reads it (an older one rejects unknown fields, and runs every apply as forced anyway).
    if !force && !client.supports_fleet_update_idle_gate {
        return MemberApply::Waiting(
            "runs an older GOAT 2 that cannot wait for its threads during an update; use Force update now, or update GOAT 2 on that machine".to_owned(),
        );
    }
    let body = PeerRpcBody::FleetUpdateApply {
        fleet: hub,
        server_ids,
        runtime_ids,
        force: force && client.supports_fleet_update_idle_gate,
    };
    match send_peer_rpc(client, body).await {
        Ok((response, _, _)) => MemberApply::from_response(response.fleet_answer()),
        Err(SurfaceResult::Error { error }) if error.code == ErrorCode::Timeout => {
            MemberApply::Unknown(format!("no answer in {} s", wait.as_secs()))
        }
        Err(SurfaceResult::Error { error }) => MemberApply::Unknown(one_line(&error.message)),
        Err(_) => MemberApply::Unknown("the answer was lost".to_owned()),
    }
}

/// GOAT 1 #3148 (P1-03.4): a phone's command is checked when its frame arrives, but a write to another machine leaves
/// only after the peer dial (and an upload) that take time. Read the caller's authority again right before the request
/// goes out; a phone removed (or whose Pen session ended) meanwhile sends nothing. Outside a phone's command it always
/// allows ([goat2_host_mesh::caller_authority::still_allowed]).
pub(super) fn caller_authority_ended() -> Option<goat2_contracts::CommandError> {
    (!goat2_host_mesh::caller_authority::still_allowed()).then(|| {
        crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "This device's access to this machine ended before the request was sent; nothing was sent",
        )
    })
}

pub(super) fn peer_workspace_request_id(peer_node_id: &str, request_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update((peer_node_id.len() as u64).to_be_bytes());
    hash.update(peer_node_id.as_bytes());
    hash.update(request_id.as_bytes());
    format!("peer-workspace:{:x}", hash.finalize())
}

/// Fail closed if the thread changed after its peer workspace boundary was checked.
pub fn check_peer_workspace_binding(
    card: &goat2_contracts::ThreadCard,
) -> Result<(), Box<goat2_contracts::CommandError>> {
    PEER_WORKSPACE_BINDING
        .try_with(|binding| {
            let expected = &binding.card;
            if expected.id != card.id
                || expected.workspace != card.workspace
                || expected.resolved_cwd() != card.resolved_cwd()
                || expected.project_id != card.project_id
            {
                Err(Box::new(crate::api::command_error(
                    crate::api::Reason::NotAllowed,
                    "Thread workspace changed during peer authorization",
                )))
            } else {
                Ok(())
            }
        })
        .unwrap_or(Ok(()))
}

pub fn check_peer_restore_project(
    project: &std::path::Path,
) -> Result<(), Box<goat2_contracts::CommandError>> {
    PEER_WORKSPACE_BINDING
        .try_with(|binding| {
            if binding.restore_project.as_deref() == Some(project) {
                Ok(())
            } else {
                Err(Box::new(crate::api::command_error(
                    crate::api::Reason::NotAllowed,
                    "Project workspace changed during peer authorization",
                )))
            }
        })
        .unwrap_or(Ok(()))
}

/// The sender's access to this machine's threads, read live.
pub(super) fn peer_caller(
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
) -> goat2_host_mesh::caller_authority::CallerAuthority {
    let (node, access) = (peer.node_id.clone(), access.cloned());
    goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
        access
            .as_ref()
            .is_some_and(|a| a.peer_may(&node, PeerCapability::ControlThreads))
    })
}

/// What this machine checks of a peer's rewind or branch switch before its actor runs it. The frame
/// names no expected Hub owner, so a chat of a Hub's bot is refused (a send is bound to that owner,
/// see `send_owner`). A rewind that restores files passes the same workspace checks as a peer's file write.
pub(super) async fn validate_peer_branch(
    host: &Host,
    frame: &goat2_contracts::ClientFrame,
) -> Result<(), goat2_contracts::CommandError> {
    use goat2_contracts::ClientFrame;
    let (thread_id, restore, hash) = match frame {
        ClientFrame::RewindBranch {
            thread_id,
            restore_checkpoint_turn,
            expected_plan_hash,
            ..
        } => (
            thread_id,
            *restore_checkpoint_turn,
            expected_plan_hash.as_deref(),
        ),
        ClientFrame::SwitchBranch { thread_id, .. } => (thread_id, None, None),
        _ => return Ok(()),
    };
    let card = host.store().card(thread_id).ok_or_else(|| {
        crate::api::command_error(crate::api::Reason::ThreadNotFound, "no such thread")
    })?;
    if host.hub_managed()
        && (card.kind == goat2_contracts::ThreadKind::Bot || host.is_bot_conversation(thread_id))
    {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "Open this bot chat on its own machine to edit earlier messages or switch versions.",
        ));
    }
    goat2_host_ports::core::branch::check_rewind_restore_fields(restore, hash).map_err(
        |message| crate::api::command_error(crate::api::Reason::InvalidRequest, message),
    )?;
    if restore.is_some() {
        let workspace = goat2_host_ports::ws::remote_panel::validate::validate_peer_card_cwd(
            &card,
            None,
            crate::ws::remote_panel::WorkspaceAccess::Write,
        )
        .await?
        .ok_or_else(|| {
            crate::api::command_error(
                crate::api::Reason::NotAvailable,
                "Thread has no workspace folder.",
            )
        })?;
        crate::ws::remote_panel::validate_peer_git_repo_boundary(&workspace).await?;
    }
    Ok(())
}

pub(super) async fn validate_peer_workspace_control(
    host: &Host,
    frame: &goat2_contracts::ClientFrame,
) -> Result<Option<PeerWorkspaceBinding>, goat2_contracts::CommandError> {
    use goat2_contracts::ClientFrame;
    let (thread_id, restore) = match frame {
        ClientFrame::ChangeThreadWorkspace { thread_id, .. }
        | ClientFrame::HandoffWorktree { thread_id, .. } => (thread_id, false),
        ClientFrame::RestoreThreadWorkspace { thread_id, .. } => (thread_id, true),
        _ => return Ok(None),
    };
    let card = host.store().card(thread_id).ok_or_else(|| {
        crate::api::command_error(crate::api::Reason::ThreadNotFound, "no such thread")
    })?;
    let restore_project = if restore {
        Some(crate::worktree::restore::validate_peer_restore_workspace(host, &card).await?)
    } else {
        let ws = goat2_host_ports::ws::remote_panel::validate::validate_peer_card_cwd(
            &card,
            None,
            crate::ws::remote_panel::WorkspaceAccess::Write,
        )
        .await?
        .ok_or_else(|| {
            crate::api::command_error(
                crate::api::Reason::NotAvailable,
                "Thread has no workspace folder.",
            )
        })?;
        crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await?;
        None
    };
    let current = host.store().card(thread_id).ok_or_else(|| {
        crate::api::command_error(crate::api::Reason::ThreadNotFound, "no such thread")
    })?;
    if current.workspace != card.workspace
        || current.resolved_cwd() != card.resolved_cwd()
        || current.project_id != card.project_id
    {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Thread workspace changed during peer authorization",
        ));
    }
    Ok(Some(PeerWorkspaceBinding {
        card,
        restore_project,
    }))
}
