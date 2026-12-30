//! Peer RPC entry points and the UI request handlers they route to.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Peer RPC Server Handlers

/// Dispatch one authenticated Pen 2 peer RPC request arriving on `ws/peer.rs` `/mesh/rpc`.
///
/// `peer` is ALWAYS the Pen-authenticated caller identity from `ConnectInfo(PeerAddr(peer))`.
pub async fn handle_peer_rpc(host: &Host, peer: &Peer, req: PeerRpcRequest) -> PeerRpcResponse {
    handle_peer_rpc_with_access(host, peer, req, None).await
}

#[inline(never)]
pub(super) async fn handle_peer_rpc_ui_settings(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    frame: Box<goat2_contracts::ClientFrame>,
) -> PeerRpcResponse {
    let denied = |message: &str| {
        PeerRpcResponse::err(
            req_id.clone(),
            ErrorCode::PermissionDenied,
            "not_allowed",
            message,
            false,
        )
    };
    let Some(access) = access.filter(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings))
    else {
        return denied("Peer is not permitted to manage settings on this machine");
    };
    if !access.peer_may(&peer.node_id, PeerCapability::ControlThreads) {
        // Starting, cancelling or ending a GitHub sign-in changes this machine's credential.
        if matches!(&*frame, goat2_contracts::ClientFrame::ForgeGithubApp { action, .. }
            if *action != goat2_contracts::ForgeGithubAppAction::Status)
        {
            return denied("Peer is not permitted to sign in to GitHub on this machine");
        }
        if goat2_host_peer::remote_settings::needs_thread_control(&frame) {
            return denied(
                "Peer is not permitted to manage this machine's threads or what its agents control",
            );
        }
    }
    if goat2_host_peer::remote_settings::is_codex_import_frame(&frame)
        && !access.peer_may(&peer.node_id, PeerCapability::ManageThreads)
    {
        return denied(goat2_host_peer::thread_commands::MANAGE_THREADS_DENIED);
    }
    let channel = matches!(*frame, goat2_contracts::ClientFrame::BotChannel { .. });
    let action = Box::pin(async {
        host.ws_remote()?
            .execute_peer_settings_frame(host, frame, &peer.node_id)
            .await
    });
    let reply = if channel {
        goat2_host_mesh::caller_authority::peer_channel(access, &peer.node_id, action).await
    } else {
        action.await
    };
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The settings result could not be encoded",
            true,
        ),
    }
}

/// Owner side of `PeerRpcBody::UiPatchProviderInstance`.
#[inline(never)]
async fn handle_peer_rpc_patch_provider_instance(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    patch: (
        String,
        goat2_contracts::ProviderInstanceId,
        Option<bool>,
        Option<goat2_contracts::ProviderCodeMode>,
    ),
) -> PeerRpcResponse {
    let (client_request_id, instance_id, enabled, code_mode) = patch;
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to manage settings on this machine",
            false,
        );
    }
    let reply = Box::pin(async {
        host.ws_remote()?
            .execute_peer_patch_provider_instance(
                host,
                client_request_id,
                instance_id,
                enabled,
                code_mode,
            )
            .await
    })
    .await;
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The provider patch result could not be encoded",
            true,
        ),
    }
}

/// Owner side of `PeerRpcBody::UiProviderFlow`: a person on the Pen-proved `peer` runs a provider
/// install, sign-in, sign-out or registry step on this machine. Needs the same trust as starting
/// a thread here ([PeerCapability::ControlThreads]); the step runs with this machine's own CLI and
/// credential store, and its request key is scoped to the sending machine.
#[inline(never)]
pub(super) async fn handle_peer_rpc_ui_provider_flow(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    frame: Box<goat2_contracts::ClientFrame>,
) -> PeerRpcResponse {
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to set up providers on this machine",
            false,
        );
    }
    let reply = Box::pin(async {
        host.ws_remote()?
            .execute_peer_provider_flow_frame(host, frame, &peer.node_id)
            .await
    })
    .await;
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The provider step result could not be encoded",
            true,
        ),
    }
}

/// A person's Add project on this machine from another machine's UI (lane RP): the same trust as
/// starting a thread here ([PeerCapability::ControlThreads]), refused for every narrower role.
pub(super) async fn handle_peer_rpc_ui_projects(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    frame: Box<goat2_contracts::ClientFrame>,
) -> PeerRpcResponse {
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to add projects on this machine",
            false,
        );
    }
    let reply = Box::pin(async {
        host.ws_remote()?
            .execute_peer_projects_frame(host, frame, &peer.node_id)
            .await
    })
    .await;
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The project result could not be encoded",
            true,
        ),
    }
}

// Keep the person-control state machine out of the shared peer RPC stack frame.
#[inline(never)]
pub(super) fn boxed_ui_thread_control<'a>(
    host: &'a Host,
    peer: &'a Peer,
    access: Option<&'a Arc<PeerAccess>>,
    req_id: String,
    mut frame: goat2_contracts::ClientFrame,
    from_phone: bool,
    device: Option<Box<goat2_host_peer::rpc::EnvelopeDevice>>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = PeerRpcResponse> + Send + 'a>> {
    Box::pin(async move {
        if matches!(&frame, goat2_contracts::ClientFrame::ResolveRequest { request_id, .. } if crate::bot::escalation::is_request(request_id)
            || goat2_contracts::is_control_approval(request_id))
        {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::PermissionDenied,
                "human_required",
                "This approval must be resolved in the local app.",
                false,
            );
        }
        if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Peer is not permitted to control threads on this machine",
                false,
            );
        }
        if matches!(&frame, goat2_contracts::ClientFrame::AnswerSecretRequest { answer, .. } if answer.picks_saved_item())
        {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::PermissionDenied,
                "not_allowed",
                "A saved item cannot be chosen through another machine",
                false,
            );
        }
        if from_phone
            && !matches!(
                frame,
                goat2_contracts::ClientFrame::GetThreadWorkspaceStatus { .. }
                    | goat2_contracts::ClientFrame::RestoreThreadWorkspace { .. }
                    | goat2_contracts::ClientFrame::ChangeThreadWorkspace { .. }
                    | goat2_contracts::ClientFrame::HandoffWorktree { .. }
            )
        {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::InvalidRequest,
                "invalid_request",
                "Phone origin is only supported for workspace controls",
                false,
            );
        }
        if let Some(device) = device {
            let reply =
                crate::core::commands::secret_intake::from_peer(host, &peer.node_id, device, frame);
            return encode_ui_reply(req_id, Box::pin(reply).await);
        }
        if matches!(frame, goat2_contracts::ClientFrame::RemoteVault { .. }) {
            let reply = goat2_host_mesh::remote_vault::host::on_asking_machine(host, frame);
            return encode_ui_reply(req_id, Box::pin(reply).await);
        }
        let workspace_binding = match Box::pin(validate_peer_workspace_control(host, &frame)).await
        {
            Ok(binding) => binding,
            Err(error) => return encode_ui_reply(req_id, Err(error)),
        };
        if let Err(error) = Box::pin(validate_peer_branch(host, &frame)).await {
            return encode_ui_reply(req_id, Err(error));
        }
        // Keep each owner's receipts and fresh-read reservations separate from its local UI
        // and from every other authenticated peer. Inputs are length framed before hashing.
        match &mut frame {
            goat2_contracts::ClientFrame::SetThreadParent { client_request_id, .. }
            | goat2_contracts::ClientFrame::SetThreadProject {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::GetThreadWorkspaceStatus {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::RestoreThreadWorkspace {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::ChangeThreadWorkspace {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::HandoffWorktree {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::MergeBack {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::MemoryTurnReceipt {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::HandoffTakeOver {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::StopComputerUse {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::ResumeComputerUse {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::ApproveWorktreeScript {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::ClearSession {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::RewindBranch {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::SwitchBranch {
                client_request_id, ..
            }
            | goat2_contracts::ClientFrame::MarkReadMany {
                client_request_id, ..
            }
            // ui_thread_control.mcp_apps/1: call_tool and update_model_context change state, so a peer's key
            // never replays or collides with this host's own UI or another peer.
            | goat2_contracts::ClientFrame::McpAppRequest {
                client_request_id, ..
            } => {
                *client_request_id = peer_workspace_request_id(&peer.node_id, client_request_id);
            }
            _ => {}
        }
        // Delete, archive, worktree removal and setup script or Git hook approval: owner-trusted
        // (full) peers only (D-2026-12-03-B). Fails closed without an access policy too.
        if goat2_host_peer::thread_commands::requires_manage_threads(&frame)
            && !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageThreads))
        {
            return PeerRpcResponse::err(
                req_id,
                ErrorCode::PermissionDenied,
                "not_allowed",
                goat2_host_peer::thread_commands::MANAGE_THREADS_DENIED,
                false,
            );
        }
        if matches!(frame, goat2_contracts::ClientFrame::RemoveWorktree { .. }) {
            return Box::pin(ui_remove_worktree(host, peer, frame, req_id)).await;
        }
        // ui_thread_control.side_chat_fork/1: a side chat start goes through the durable,
        // peer-scoped start receipt (as a person's launch does), and a fork's key is scoped
        // to this peer, so neither replays or conflicts with another sender's or a local key.
        let frame = match frame {
            goat2_contracts::ClientFrame::StartThread {
                client_request_id,
                title,
                side_chat_of: Some(parent),
                ..
            } => {
                let reply = Box::pin(ui_side_chat_start(
                    host,
                    peer,
                    client_request_id,
                    title,
                    parent,
                ))
                .await;
                return encode_ui_reply(req_id, reply);
            }
            goat2_contracts::ClientFrame::ForkThread {
                req_id: fork_req,
                client_request_id,
                capabilities,
                thread_id,
                parent,
                run_id,
                title,
                worktree,
                machine,
            } => goat2_contracts::ClientFrame::ForkThread {
                req_id: fork_req,
                client_request_id: format!("{}:ui-fork:{client_request_id}", peer.node_id),
                capabilities,
                thread_id,
                parent,
                run_id,
                title,
                worktree,
                machine,
            },
            other => other,
        };
        // The actor reads the sender's access again before it writes files or the branch.
        let branch_caller = matches!(
            goat2_host_peer::thread_commands::forwarded_kind(&frame),
            Some(goat2_host_peer::thread_commands::ThreadCommandKind::Branch)
        )
        .then(|| peer_caller(peer, access));
        let sender = goat2_host_mesh::secret_intake::plain::PlainSender::Node(peer.node_id.clone());
        let run = Box::pin(sender.scope(async {
            if from_phone {
                Box::pin(crate::core::commands::handle_remote_phone_workspace(
                    host, frame,
                ))
                .await
            } else {
                Box::pin(WsHost::command(host, frame)).await
            }
        }));
        let reply = match (workspace_binding, branch_caller) {
            (Some(binding), _) => {
                Box::pin(PEER_WORKSPACE_BINDING.scope(Box::new(binding), run)).await
            }
            (None, Some(caller)) => Box::pin(caller.scope(run)).await,
            (None, None) => run.await,
        };
        encode_ui_reply(req_id, reply)
    })
}

/// Requests that run a command on this machine, each built and polled in its own boxed frame. A
/// debug build keeps every temporary of an async fn in its stack frame, so [handle_peer_rpc_body]
/// (one match over every request, about 280 KiB) would sit under the whole command below it. Same
/// task: task-locals (caller authority, send trace, brain deadline) still apply.
#[inline(never)]
pub(super) fn route_peer_rpc_body<'a>(
    host: &'a Host,
    peer: &'a Peer,
    req_id: String,
    body: PeerRpcBody,
    access: Option<&'a Arc<PeerAccess>>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = PeerRpcResponse> + Send + 'a>> {
    match body {
        PeerRpcBody::UiThreadControl {
            frame,
            from_phone,
            device,
        } => {
            if let Err(message) = goat2_host_peer::rpc::envelope_device(&frame, device.as_deref()) {
                let refused = PeerRpcResponse::err(
                    req_id,
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    message,
                    false,
                );
                return Box::pin(std::future::ready(refused));
            }
            boxed_ui_thread_control(host, peer, access, req_id, frame, from_phone, device)
        }
        PeerRpcBody::UiThreadPanel {
            frame,
            include_review_hunks,
        } => Box::pin(handle_peer_rpc_ui_panel(
            host,
            peer,
            access,
            req_id,
            frame,
            include_review_hunks,
        )),
        PeerRpcBody::UiSettings { frame } => Box::pin(handle_peer_rpc_ui_settings(
            host, peer, access, req_id, frame,
        )),
        PeerRpcBody::UiPatchProviderAccounts {
            client_request_id,
            driver,
            edit,
        } => Box::pin(handle_peer_rpc_patch_accounts(
            host,
            peer,
            access,
            req_id,
            client_request_id,
            driver,
            edit,
        )),
        PeerRpcBody::UiProjects { frame } => Box::pin(handle_peer_rpc_ui_projects(
            host, peer, access, req_id, frame,
        )),
        PeerRpcBody::UiProviderFlow { frame } => Box::pin(handle_peer_rpc_ui_provider_flow(
            host, peer, access, req_id, frame,
        )),
        PeerRpcBody::UiPatchProviderInstance {
            client_request_id,
            instance_id,
            enabled,
            code_mode,
        } => Box::pin(handle_peer_rpc_patch_provider_instance(
            host,
            peer,
            access,
            req_id,
            (client_request_id, instance_id, enabled, code_mode),
        )),
        PeerRpcBody::OpenProviderSecret { request, device } => {
            Box::pin(super::provider_secret::handle_open_provider_secret(
                host, peer, access, req_id, request, device,
            ))
        }
        PeerRpcBody::AnswerProviderSecret {
            client_request_id,
            request,
            envelope,
            device,
        } => Box::pin(super::provider_secret::handle_answer_provider_secret(
            host,
            peer,
            access,
            req_id,
            client_request_id,
            request,
            envelope,
            device,
        )),
        PeerRpcBody::PhoneCall {
            caller_thread_id,
            request,
        } => Box::pin(async move {
            use goat2_host_ports::remote_phone::{DeviceRemotePhoneOwner, PeerPhoneCall};
            let skills_off = host.settings_store().get().disabled_built_in_skills;
            let owner = DeviceRemotePhoneOwner {
                devices: host.screen_state().devices().clone(),
                phone_use_disabled: skills_off.iter().any(|s| s == "phone-use"),
            };
            let call = PeerPhoneCall {
                req_id,
                caller_thread_id,
                request,
            };
            let (engine, fence) = (
                host.options().phone_engine.as_ref(),
                WsHost::live_access(host),
            );
            let access = access.map(Arc::as_ref);
            goat2_host_ports::remote_phone::answer_peer_phone_call(
                engine,
                &owner,
                fence.as_ref(),
                access,
                peer,
                call,
            )
            .await
        }),
        PeerRpcBody::UiAssetOpen { frame } => Box::pin(async move {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to read threads on this machine",
                    false,
                );
            }
            match ui_asset_open(host, frame).await {
                Ok(url) => {
                    PeerRpcResponse::ok(req_id, serde_json::to_value(url).unwrap_or_default())
                }
                Err(error) => PeerRpcResponse::err(
                    req_id,
                    error.code,
                    &error.reason,
                    &error.message,
                    error.retryable,
                ),
            }
        }),
        body if body.reads_thread_text() => Box::pin(async move {
            use crate::core::workspace_relay::ResultReader::OtherMachine;
            let path = match &body {
                PeerRpcBody::BoardCall { call, .. } => call.path(),
                _ => "",
            };
            let args = serde_json::to_value(&body).unwrap_or_default();
            let mut resp = handle_peer_rpc_body(host, peer, req_id, body, access).await;
            if let Some(value) = resp.value.take() {
                let screened = host.screen_tool_result(OtherMachine, path, &args, value);
                resp.value = Some(screened.await);
            }
            resp
        }),
        body => Box::pin(handle_peer_rpc_body(host, peer, req_id, body, access)),
    }
}

/// One change to this machine's account settings from another machine.
async fn handle_peer_rpc_patch_accounts(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    client_request_id: String,
    driver: String,
    edit: goat2_contracts::ProviderAccountEdit,
) -> PeerRpcResponse {
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to manage settings on this machine",
            false,
        );
    }
    let reply = async {
        host.ws_remote()?
            .execute_peer_patch_provider_accounts(host, client_request_id, driver, edit)
            .await
    }
    .await;
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The account edit result could not be encoded",
            true,
        ),
    }
}

/// A thread panel (diff, files, terminal, forge) of this machine for another machine's UI.
async fn handle_peer_rpc_ui_panel(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    frame: Box<goat2_contracts::ClientFrame>,
    include_review_hunks: bool,
) -> PeerRpcResponse {
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to access thread panels on this machine",
            false,
        );
    }
    let allow_guard: Option<crate::terminal::client::FrameGuard> = access.map(|a| {
        let a = a.clone();
        let node_id = peer.node_id.clone();
        Arc::new(move || a.peer_may(&node_id, PeerCapability::ControlThreads))
            as crate::terminal::client::FrameGuard
    });
    let mut reply = Box::pin(async {
        host.ws_remote()?
            .execute_peer_panel_frame(host, frame, allow_guard, &peer.node_id)
            .await
    })
    .await;
    if !include_review_hunks && let Ok(value) = &mut reply {
        goat2_host_peer::machine_surface::strip_peer_review_hunks(value);
    }
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The panel result could not be encoded",
            true,
        ),
    }
}

pub async fn handle_peer_rpc_with_access(
    host: &Host,
    peer: &Peer,
    req: PeerRpcRequest,
    access: Option<&Arc<PeerAccess>>,
) -> PeerRpcResponse {
    let PeerRpcRequest {
        req_id,
        body,
        brain_fence,
    } = req;
    let meta = goat2_host_peer::audit::peer_rpc_audit_metadata(&body);
    let read_only = goat2_host_peer::audit::is_read_only_peer_rpc(&body);
    let role = access.and_then(|a| a.member_role(&peer.node_id));
    // From the Pool's main bot an agent write runs only when this machine's Pool record confirms
    // the sender's brain fence now, and then inside that confirmation's deadline.
    let fence_verdict = if body.is_agent_write() {
        host.bot_runtime()
            .verify_peer_fence(host, &peer.node_id, brain_fence.as_ref())
            .await
    } else {
        Ok(None)
    };
    let resp = match fence_verdict {
        Ok(Some(deadline)) => {
            goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
                .scope(
                    deadline,
                    route_peer_rpc_body(host, peer, req_id, body, access),
                )
                .await
        }
        Ok(None) => route_peer_rpc_body(host, peer, req_id, body, access).await,
        Err(refusal) => {
            let (code, reason, retryable) = refusal.wire();
            PeerRpcResponse::err(req_id, code, reason, refusal.to_string(), retryable)
        }
    };
    goat2_host_peer::audit::record_peer_rpc_audit_with_sync(
        &host.options().data_dir,
        &peer.node_id,
        role,
        &meta,
        &resp,
        !resp.ok || !read_only,
    );
    resp
}

pub(super) fn control_runtime_unavailable() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "unavailable",
        "This host was opened without its control-plane runtime (goat2-host installs it).",
        false,
    )
}
