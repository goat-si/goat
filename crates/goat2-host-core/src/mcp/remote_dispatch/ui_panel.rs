//! UI thread panel, settings, projects and provider flows on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// Route a person's Files, terminal, or Git/Version Control panel frame to the device bound to
/// its machine id. Preserves the owning host's reply, idempotency, and refusal details.
pub(crate) async fn ui_thread_panel(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    let label = if machine.name.trim().is_empty() {
        machine.node_id.as_str()
    } else {
        machine.name.trim()
    };
    let surface_error = |result: SurfaceResult| match result {
        SurfaceResult::Error { error } => {
            let reason = if error.reason == "peer_unreachable" {
                "remote_unreachable".to_owned()
            } else {
                error.reason
            };
            let message = if reason == "remote_unreachable" {
                format!("{label} is offline or unreachable")
            } else if reason == "remote_outdated" {
                format!(
                    "{label} runs an older GOAT 2; update it to use remote Files, terminal and Git"
                )
            } else {
                error.message
            };
            goat2_contracts::CommandError {
                code: error.code,
                reason,
                message,
                retryable: error.retryable,
                details: error.details,
            }
        }
        _ => crate::api::command_error(crate::api::Reason::Internal, "Invalid peer error"),
    };
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(surface_error)?;
    if client.peer_device_id != machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !client.supports_ui_remote_panels {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!(
                "{label} runs an older GOAT 2; update it to use remote Files, terminal and Git"
            ),
            retryable: false,
            details: None,
        });
    }
    // Old peers must never receive an unfamiliar deployment read or review mutation.
    let deployment_action = matches!(&frame, goat2_contracts::ClientFrame::PullRequestRunAction { input, .. } if matches!(input.action, goat2_contracts::PullRequestAction::ApproveDeployment | goat2_contracts::PullRequestAction::RejectDeployment));
    if (matches!(
        frame,
        goat2_contracts::ClientFrame::PullRequestDeployments { .. }
    ) || deployment_action)
        && !client.supports_ui_remote_pr_deployments
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to review deployments there"),
            retryable: false,
            details: None,
        });
    }
    if crate::ws::remote_panel::requires_pr_templates(&frame)
        && !client.supports_ui_remote_pr_templates
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to use pull request templates there"),
            retryable: false,
            details: None,
        });
    }
    if matches!(
        frame,
        goat2_contracts::ClientFrame::GitStatus {
            include_repository_parent: Some(_),
            ..
        }
    ) && !client.supports_ui_remote_repository_parent
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to read fork parents there"),
            retryable: false,
            details: None,
        });
    }
    if goat2_host_ports::ws::remote_panel::requires_fork_create(&frame)
        && !client.supports_ui_remote_create_pr_fork
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to create pull requests in a fork parent"),
            retryable: false,
            details: None,
        });
    }
    if matches!(
        frame,
        goat2_contracts::ClientFrame::RescanGlobalSkills { .. }
    ) && !client.supports_ui_remote_skills
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to use its skills from here"),
            retryable: false,
            details: None,
        });
    }
    let checkpoint = matches!(
        frame,
        goat2_contracts::ClientFrame::CheckpointRestore { .. }
            | goat2_contracts::ClientFrame::CheckpointRedo { .. }
    );
    if checkpoint && !client.supports_ui_branch {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to restore files of its threads from here"),
            retryable: false,
            details: None,
        });
    }
    if checkpoint {
        client.deadline = tokio::time::Instant::now()
            + host.inner.mesh.remote_dispatch().rpc_timeout() * FILE_RESTORE_DEADLINES;
    }
    if matches!(frame, goat2_contracts::ClientFrame::CodexHooks { .. })
        && !client.supports_ui_remote_codex_hooks
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to manage its Codex hooks from here"),
            retryable: false,
            details: None,
        });
    }
    if matches!(frame, goat2_contracts::ClientFrame::IssueGet { .. })
        && !client.supports_ui_issue_get
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to read issues there"),
            retryable: false,
            details: None,
        });
    }
    if matches!(frame, goat2_contracts::ClientFrame::IssueWrite { .. })
        && !client.supports_ui_issue_write
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to write issues there"),
            retryable: false,
            details: None,
        });
    }
    if matches!(frame, goat2_contracts::ClientFrame::IssueComments { .. })
        && !client.supports_ui_issue_comments
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to read issue comments there"),
            retryable: false,
            details: None,
        });
    }
    if matches!(frame, goat2_contracts::ClientFrame::IssueSearch { .. })
        && !client.supports_ui_issue_search
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to search issues there"),
            retryable: false,
            details: None,
        });
    }
    // An owner without MESH_CAP_UI_REMOTE_PR_WORKTREE refuses a worktree checkout; it is never sent one.
    if matches!(
        frame,
        goat2_contracts::ClientFrame::GitPreparePullRequestThread {
            mode: goat2_contracts::GitPreparePullRequestThreadMode::Worktree,
            ..
        }
    ) && !client.supports_ui_remote_pr_worktree
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!(
                "Update GOAT 2 on {label} to check out pull requests into a worktree there"
            ),
            retryable: false,
            details: None,
        });
    }
    let actual_machine = client.peer_machine.clone();
    let include_review_hunks = client.supports_ui_review_hunks
        && matches!(
            frame,
            goat2_contracts::ClientFrame::PullRequestTimeline { .. }
        );
    let mutating = crate::ws::remote_panel::is_mutating_panel_frame(&frame);
    let checkpoint_write =
        goat2_host_ports::ws::remote_panel::is_checkpoint_write_panel_frame(&frame);
    let forge_write = crate::ws::remote_panel::is_forge_write_panel_frame(&frame);
    let issue_write = matches!(&frame, goat2_contracts::ClientFrame::IssueWrite { .. });
    let rerun_all = matches!(&frame, goat2_contracts::ClientFrame::PullRequestRunAction { input, .. } if matches!(input.action, goat2_contracts::PullRequestAction::RerunAllChecks));
    let unknown_forge = || {
        crate::api::command_error(
            crate::api::Reason::UnknownOutcome,
            if issue_write {
                "The change may have been applied. Check the issue before trying again."
            } else {
                "The change may have been applied. Check the pull request or repository before trying again."
            },
        )
    };
    if !crate::ws::remote_panel::clear_panel_machine(&mut frame)
        || crate::ws::remote_panel::panel_thread_id(&frame).is_none()
    {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Unsupported remote panel request",
        ));
    }
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let answer_by = client.deadline;
    let (response, _, _) = Box::pin(send_peer_rpc(
        client,
        PeerRpcBody::UiThreadPanel {
            frame: Box::new(frame),
            include_review_hunks,
        },
    ))
    .await
        .map_err(|result| {
            if matches!(&result, SurfaceResult::Error { error } if error.reason == "payload_too_large" || (error.code == ErrorCode::Internal && error.reason == "internal")) {
                return surface_error(result);
            }
            if forge_write { return unknown_forge(); }
            if checkpoint_write {
                return crate::api::command_error(
                    crate::api::Reason::UnknownOutcome,
                    format!("The files on {label} may have changed. Check them before trying again."),
                );
            }
            if mutating {
                let mut error = crate::api::command_error(
                    crate::api::Reason::UnknownOutcome,
                    "The remote machine may have applied this command; retry with the same request key",
                );
                error.retryable = true;
                error
            } else if tokio::time::Instant::now() >= answer_by {
                unanswered_read(label, host.inner.mesh.remote_dispatch().rpc_timeout())
            } else {
                goat2_contracts::CommandError {
                    code: ErrorCode::Unavailable,
                    reason: "remote_unreachable".into(),
                    message: format!("{label} is offline or unreachable"),
                    retryable: true,
                    details: None,
                }
            }
        })?;
    if forge_write
        && ((response.ok && response.error.is_some()) || (!response.ok && response.value.is_some()))
    {
        return Err(unknown_forge());
    }
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            if forge_write {
                unknown_forge()
            } else {
                crate::api::command_error(
                    crate::api::Reason::Internal,
                    format!("{label} returned no result"),
                )
            }
        })?;
        if forge_write
            && (error.reason == "unknown_outcome" || error.code == ErrorCode::UnknownOutcome)
        {
            return Err(unknown_forge());
        }
        return Err(goat2_contracts::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        });
    }
    let inner: Result<Value, goat2_contracts::CommandError> =
        serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
            if forge_write {
                unknown_forge()
            } else {
                crate::api::command_error(
                    crate::api::Reason::Internal,
                    format!("{label} returned an invalid panel result"),
                )
            }
        })?;
    if forge_write
        && let Ok(value) = &inner
        && serde_json::from_value::<crate::api::CommandValue>(value.clone()).is_err()
    {
        return Err(unknown_forge());
    }
    inner.map(|value| (value, actual_machine)).map_err(|error| {
        if forge_write
            && (error.reason == "unknown_outcome" || error.code == ErrorCode::UnknownOutcome)
        {
            let mut unknown = unknown_forge();
            if rerun_all && let Some(count) = accepted_rerun_count(error.details.as_ref()) {
                unknown.details = Some(serde_json::json!({"acceptedRuns": count}));
            }
            unknown
        } else {
            error
        }
    })
}

pub(super) fn accepted_rerun_count(details: Option<&Value>) -> Option<u64> {
    let object = details?.as_object()?;
    if object.len() != 1 {
        return None;
    }
    object
        .get("acceptedRuns")?
        .as_u64()
        .filter(|count| *count <= 50)
}

// Old peers deserialize review comments with deny_unknown_fields. Only send the additive
// hunk fields when the requesting peer explicitly opted in after capability negotiation.
pub(super) fn strip_peer_review_hunks(value: &mut Value) {
    let Some(timeline) = value.get_mut("pullRequestTimeline") else {
        return;
    };
    for key in ["reviewThreads", "overviewThreads"] {
        let Some(threads) = timeline.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for thread in threads {
            let Some(comments) = thread.get_mut("comments").and_then(Value::as_array_mut) else {
                continue;
            };
            for comment in comments {
                if let Some(object) = comment.as_object_mut() {
                    for field in ["diffHunk", "originalStartLine", "originalLine"] {
                        object.remove(field);
                    }
                }
            }
        }
    }
}

/// Route a machine-scoped settings or provider frame (`update_settings`, `set_provider_instance`,
/// `delete_provider_instance`, `refresh_providers`, or unary `subscribe_settings` /
/// `subscribe_providers` snapshot) to the bound peer. Never logs secret values.
pub async fn ui_remote_settings(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    if goat2_host_peer::remote_settings::is_provider_flow_frame(&frame) {
        return Box::pin(ui_remote_provider_flow(host, machine, frame)).await;
    }
    // An account edit has its own peer message.
    if let goat2_contracts::ClientFrame::PatchProviderAccounts {
        client_request_id,
        driver,
        edit,
        ..
    } = frame
    {
        return Box::pin(ui_remote_patch_provider_accounts(
            host,
            machine,
            client_request_id,
            driver,
            edit,
        ))
        .await;
    }
    let mutating = crate::ws::remote_settings::is_mutating_settings_frame(&frame);
    let surface = if goat2_host_peer::remote_settings::is_live_access_frame(&frame) {
        RemoteMachineSurface::LiveAccess
    } else if goat2_host_peer::remote_settings::is_watch_policy_frame(&frame) {
        RemoteMachineSurface::WatchPolicy
    } else if goat2_host_peer::remote_settings::is_storage_frame(&frame) {
        RemoteMachineSurface::Storage
    } else if goat2_host_peer::remote_settings::is_provider_setup_frame(&frame) {
        RemoteMachineSurface::ProviderSetup
    } else if goat2_host_peer::remote_settings::is_source_control_frame(&frame) {
        RemoteMachineSurface::SourceControl
    } else if goat2_host_peer::remote_settings::is_phone_relay_frame(&frame) {
        // Before the generic Devices surface: an owner with Devices but no phone relay is older.
        RemoteMachineSurface::PhoneRelay
    } else if goat2_host_peer::remote_settings::is_devices_frame(&frame) {
        RemoteMachineSurface::Devices
    } else if goat2_host_peer::remote_settings::is_fleet_routing_frame(&frame) {
        RemoteMachineSurface::FleetRouting
    } else if goat2_host_peer::remote_settings::is_cloud_agent_frame(&frame) {
        RemoteMachineSurface::CloudAgents
    } else if goat2_host_peer::remote_settings::is_memory_frame(&frame) {
        RemoteMachineSurface::Memory
    } else if let Some(capability) = goat2_host_peer::remote_settings::hub_bot_capability(&frame) {
        RemoteMachineSurface::HubBot(capability)
    } else if goat2_host_peer::remote_settings::is_bots_frame(&frame) {
        RemoteMachineSurface::BotsChannels
    } else if goat2_host_peer::remote_settings::is_secrets_frame(&frame) {
        RemoteMachineSurface::Secrets
    } else if matches!(frame, goat2_contracts::ClientFrame::SecretProviders { .. }) {
        RemoteMachineSurface::SecretProviders
    } else if goat2_host_peer::remote_settings::is_computer_use_frame(&frame) {
        RemoteMachineSurface::ComputerUse
    } else if goat2_host_peer::remote_settings::is_codex_hooks_frame(&frame) {
        RemoteMachineSurface::CodexHooks
    } else if goat2_host_peer::remote_settings::is_codex_import_frame(&frame) {
        RemoteMachineSurface::CodexImport
    } else if goat2_host_peer::remote_settings::is_mcp_edit_frame(&frame) {
        RemoteMachineSurface::McpEdit
    } else if goat2_host_peer::remote_settings::is_skills_mcp_frame(&frame) {
        RemoteMachineSurface::SkillsMcp
    } else {
        RemoteMachineSurface::Settings
    };
    if let Some(refusal) = goat2_host_peer::remote_settings::credential_refusal(&frame) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            refusal,
        ));
    }
    // A rescan for another machine names only that machine's own roots: refused before dialing.
    if let Some(refusal) = goat2_host_peer::remote_settings::skills_mcp_refusal(&frame) {
        let label = if machine.name.trim().is_empty() {
            machine.node_id.as_str()
        } else {
            machine.name.trim()
        };
        let mut error = crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            format!("{refusal}; open its skills on {label}"),
        );
        error.reason = "local_only".into();
        return Err(error);
    }
    if !crate::ws::remote_settings::clear_settings_machine(&mut frame) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Unsupported remote settings request",
        ));
    }
    ui_remote_machine_rpc(
        host,
        machine,
        PeerRpcBody::UiSettings {
            frame: Box::new(frame),
        },
        mutating,
        surface,
    )
    .await
}

/// Route a person's Add project frame (`browse_directory`, `open_project_folder`, `create_project`)
/// addressed to another machine of this fleet to that machine (lane RP, owner P0 2026-12-07). The
/// peer must advertise [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT]; an older one is refused
/// here with `remote_outdated` before anything is sent. Never runs the frame on this host.
pub(crate) async fn ui_remote_projects(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<Value, goat2_contracts::CommandError> {
    let mutating = crate::ws::remote_projects::is_mutating_projects_frame(&frame);
    // A projects feed reads one snapshot per request (ui_remote_panels.projects/1).
    let feed = goat2_host_peer::remote_projects::clear_projects_feed_machine(&mut frame);
    if !feed && !crate::ws::remote_projects::clear_projects_machine(&mut frame) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Unsupported remote project request",
        ));
    }
    let label = if machine.name.trim().is_empty() {
        machine.node_id.as_str()
    } else {
        machine.name.trim()
    };
    let unreachable = || goat2_contracts::CommandError {
        code: ErrorCode::Unavailable,
        reason: "remote_unreachable".into(),
        message: format!("{label} is offline or unreachable"),
        retryable: true,
        details: None,
    };
    let outdated = || goat2_contracts::CommandError {
        code: ErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message: if feed {
            format!(
                "{label} runs an older GOAT 2 that cannot show its projects on another machine; update it from Fleet"
            )
        } else {
            format!(
                "{label} runs an older GOAT 2 that cannot add projects from another machine; update it from Fleet"
            )
        },
        retryable: false,
        details: None,
    };
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(|result| match result {
                SurfaceResult::Error { error } if error.reason == "remote_outdated" => outdated(),
                SurfaceResult::Error { error } if error.reason != "peer_unreachable" => {
                    goat2_contracts::CommandError {
                        code: error.code,
                        reason: error.reason,
                        message: error.message,
                        retryable: error.retryable,
                        details: error.details,
                    }
                }
                _ => unreachable(),
            })?;
    if client.peer_device_id != machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !(if feed {
        client.supports_ui_remote_projects
    } else {
        client.supports_ui_remote_add_project
    }) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(outdated());
    }
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let (response, _, _) = Box::pin(send_peer_rpc(
        client,
        PeerRpcBody::UiProjects {
            frame: Box::new(frame),
        },
    ))
    .await
    .map_err(|result| {
        if matches!(&result, SurfaceResult::Error { error } if error.reason == "payload_too_large" || (error.code == ErrorCode::Internal && error.reason == "internal"))
            && let SurfaceResult::Error { error } = result
        {
            return goat2_contracts::CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            };
        }
        if mutating {
            // The UI keeps this request's key and sends it again when the person adds the same folder again, so the
            // owner replays what it did instead of adding twice.
            let mut error = crate::api::command_error(
                crate::api::Reason::UnknownOutcome,
                format!("{label} may have added this project; add it again to check"),
            );
            error.retryable = true;
            error
        } else {
            unreachable()
        }
    })?;
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                format!("{label} returned no result"),
            )
        })?;
        return Err(goat2_contracts::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        });
    }
    let inner: Result<Value, goat2_contracts::CommandError> =
        serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                format!("{label} returned an invalid project result"),
            )
        })?;
    inner
}

/// Route a target-side partial provider instance patch (`enabled` and/or `code_mode`) to the bound
/// peer so target-authoritative `driver`, `acpAgentId`, `displayName`, and secrets are preserved.
pub async fn ui_remote_patch_provider_instance(
    host: &Host,
    machine: &MachineRef,
    client_request_id: String,
    instance_id: goat2_contracts::ProviderInstanceId,
    enabled: Option<bool>,
    code_mode: Option<goat2_contracts::ProviderCodeMode>,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    ui_remote_settings_rpc(
        host,
        machine,
        PeerRpcBody::UiPatchProviderInstance {
            client_request_id,
            instance_id,
            enabled,
            code_mode,
        },
        true,
        RemoteMachineSurface::Settings,
    )
    .await
}

/// Send one account edit to the machine that owns the accounts. A machine without
/// [goat2_host_peer::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS] is refused as remote_outdated before anything is
/// sent. The answer is that machine's CommandValue, with providerAccounts.
pub async fn ui_remote_patch_provider_accounts(
    host: &Host,
    machine: &MachineRef,
    client_request_id: String,
    driver: String,
    edit: goat2_contracts::ProviderAccountEdit,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    ui_remote_settings_rpc(
        host,
        machine,
        PeerRpcBody::UiPatchProviderAccounts {
            client_request_id,
            driver,
            edit,
        },
        true,
        RemoteMachineSurface::ProviderAccounts,
    )
    .await
}

pub(super) async fn ui_remote_settings_rpc(
    host: &Host,
    machine: &MachineRef,
    body: PeerRpcBody,
    mutating: bool,
    surface: RemoteMachineSurface,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    ui_remote_machine_rpc(host, machine, body, mutating, surface).await
}

/// Route a machine-scoped provider step (`provider_install_*`, `provider_auth_*`, the ACP
/// registry frames) to the owning peer (`PeerRpcBody::UiProviderFlow`). The owner runs it with its
/// own CLI, credential store and install folder; only the step's state comes back. An owner without
/// [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PROVIDER_FLOWS] is refused before anything is sent.
/// A `provider_auth_respond` carries what the person typed: it is sent once and never logged.
pub(crate) async fn ui_remote_provider_flow(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    let mutating = goat2_host_peer::remote_settings::is_mutating_provider_flow_frame(&frame);
    if !goat2_host_peer::remote_settings::clear_provider_flow_machine(&mut frame) {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Unsupported remote provider request",
        ));
    }
    ui_remote_machine_rpc(
        host,
        machine,
        PeerRpcBody::UiProviderFlow {
            frame: Box::new(frame),
        },
        mutating,
        RemoteMachineSurface::ProviderFlows,
    )
    .await
}

/// Which machine-scoped surface a [ui_remote_machine_rpc] call serves: decides the owner capability
/// it needs and the sentence an older owner gets.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteMachineSurface {
    Settings,
    /// Install, cancel and sign-out (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP]).
    ProviderSetup,
    /// Settings > Skills & MCP (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SKILLS_MCP]).
    SkillsMcp,
    /// Add or change an MCP server (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_MCP_EDIT]).
    McpEdit,
    /// Settings > Providers > Codex hooks (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_CODEX_HOOKS]).
    CodexHooks,
    /// Import from Codex (UiSettings, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_CODEX_IMPORT]).
    CodexImport,
    WatchPolicy,
    /// Remote live access in Settings (`update_settings.remoteLiveAccess`, [goat2_contracts::LIVE_ACCESS_CAPABILITY]).
    LiveAccess,
    /// Settings > Source Control (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SOURCE_CONTROL]).
    SourceControl,
    /// Settings > Computer use (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_COMPUTER_USE]).
    ComputerUse,
    /// Settings > Devices (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_DEVICES]).
    Devices,
    /// A device's picture and input for the remote Device tab (`UiSettings`,
    /// [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_PHONE_RELAY]).
    PhoneRelay,
    /// Fleet > Routing's Remote MCP Connect (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_FLEET_ROUTING]).
    FleetRouting,
    /// Settings > Memory (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_MEMORY]).
    Memory,
    /// Settings > Bots & Channels (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_BOTS]).
    BotsChannels,
    /// A Hub bot write requiring its own capability in addition to remote bots.
    HubBot(&'static str),
    /// Settings > Security & System > Secrets (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_SECRETS]).
    Secrets,
    /// The 1Password accounts there ([goat2_host_peer::peer::MESH_CAP_UI_SECRET_PROVIDERS]).
    SecretProviders,
    ProviderFlows,
    CloudAgents,
    /// Settings > Storage (`UiSettings`, [goat2_host_peer::peer::MESH_CAP_UI_REMOTE_STORAGE]).
    Storage,
    /// One account edit ([goat2_host_peer::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS]).
    ProviderAccounts,
}

impl RemoteMachineSurface {
    pub(super) fn outdated_message(self, label: &str) -> String {
        match self {
            Self::Settings
            | Self::ProviderSetup
            | Self::SkillsMcp
            | Self::Storage
            | Self::WatchPolicy => {
                format!("{label} runs an older GOAT 2; update it to change its settings")
            }
            Self::LiveAccess => format!(
                "{label} runs an older GOAT 2; update it to choose what other devices may watch and control there"
            ),
            Self::SourceControl => format!(
                "{label} runs an older GOAT 2; update it to check its git tools or sign in to GitHub there from this machine"
            ),
            Self::Devices => format!(
                "{label} runs an older GOAT 2; update it to set up its devices from this machine"
            ),
            Self::PhoneRelay => format!(
                "{label} runs an older GOAT 2; update it to see and control its phones from this machine"
            ),
            Self::FleetRouting => format!(
                "{label} runs an older GOAT 2; update it to set up its Remote MCP Connect from this machine"
            ),
            Self::Memory => format!(
                "{label} runs an older GOAT 2; update it to open its memory from this machine"
            ),
            Self::BotsChannels | Self::HubBot(_) => format!(
                "{label} runs an older GOAT 2; update it to set up its bots and channels from this machine"
            ),
            Self::Secrets | Self::SecretProviders => format!(
                "{label} runs an older GOAT 2; update it to manage its secrets from this machine"
            ),
            Self::ComputerUse => format!(
                "{label} runs an older GOAT 2; update it to see its computer use permissions from this machine"
            ),
            Self::McpEdit => format!(
                "{label} runs an older GOAT 2; update it to add or change its MCP servers from this machine"
            ),
            Self::CodexHooks => format!(
                "{label} runs an older GOAT 2; update it to manage its Codex hooks from this machine"
            ),
            Self::CodexImport => {
                format!("{label} runs an older GOAT 2; update it to import its Codex conversations")
            }
            Self::ProviderAccounts => format!(
                "{label} runs an older GOAT 2; update it to change its provider accounts from this machine"
            ),
            Self::CloudAgents => {
                format!("{label} runs an older GOAT 2; update it to use its cloud agents")
            }
            Self::ProviderFlows => format!(
                "{label} runs an older GOAT 2; update it to install or sign in to providers there from this machine"
            ),
        }
    }

    pub(super) fn supported(self, client: &PeerRpcClient) -> bool {
        if !client.supports_ui_remote_settings && self != Self::ProviderFlows {
            return false;
        }
        match self {
            Self::Settings => true,
            Self::ProviderSetup => client.supports_ui_remote_provider_setup,
            Self::SkillsMcp => client.supports_ui_remote_skills_mcp,
            Self::SourceControl => client.supports_ui_remote_source_control,
            Self::ComputerUse => client.supports_ui_remote_computer_use,
            Self::Devices => client.supports_ui_remote_devices,
            Self::PhoneRelay => {
                client.supports_ui_remote_devices && client.supports_ui_remote_phone_relay
            }
            Self::FleetRouting => client.supports_ui_remote_fleet_routing,
            Self::Memory => client.supports_ui_remote_memory,
            Self::BotsChannels => client.supports_ui_remote_bots,
            Self::HubBot(cap) => client.supports_ui_remote_bots && client.supports(cap),
            Self::Secrets => client.supports_ui_remote_secrets,
            Self::SecretProviders => {
                client.supports(goat2_host_peer::peer::MESH_CAP_UI_SECRET_PROVIDERS)
            }
            Self::McpEdit => {
                client.supports_ui_remote_skills_mcp && client.supports_ui_remote_mcp_edit
            }
            Self::CodexHooks => client.supports_ui_remote_codex_hooks,
            Self::CodexImport => client.supports_ui_remote_codex_import,
            Self::WatchPolicy => client.supports_ui_watch_policy,
            Self::LiveAccess => client.supports_live_access,
            Self::ProviderFlows => client.supports_ui_remote_provider_flows,
            Self::Storage => client.supports_ui_remote_storage,
            Self::CloudAgents => client.supports_cloud_agents,
            Self::ProviderAccounts => client.supports_multi_account_settings,
        }
    }
}

pub(super) async fn ui_remote_machine_rpc(
    host: &Host,
    machine: &MachineRef,
    body: PeerRpcBody,
    mutating: bool,
    surface: RemoteMachineSurface,
) -> Result<(Value, MachineRef), goat2_contracts::CommandError> {
    let label = if machine.name.trim().is_empty() {
        machine.node_id.as_str()
    } else {
        machine.name.trim()
    };
    let surface_error = |result: SurfaceResult| match result {
        SurfaceResult::Error { error } => {
            let reason = if error.reason == "peer_unreachable" {
                "remote_unreachable".to_owned()
            } else {
                error.reason
            };
            let message = if reason == "remote_unreachable" {
                format!("{label} is offline or unreachable")
            } else if reason == "remote_outdated" {
                surface.outdated_message(label)
            } else {
                error.message
            };
            goat2_contracts::CommandError {
                code: error.code,
                reason,
                message,
                retryable: error.retryable,
                details: error.details,
            }
        }
        _ => crate::api::command_error(crate::api::Reason::Internal, "Invalid peer error"),
    };
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(surface_error)?;
    if client.peer_device_id != machine.node_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !surface.supported(&client) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: surface.outdated_message(label),
            retryable: false,
            details: None,
        });
    }
    let actual_machine = client.peer_machine.clone();
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    let mut allowed = host.inner.mesh.remote_dispatch().rpc_timeout();
    if surface == RemoteMachineSurface::CodexImport {
        // Reading a large Codex home takes longer than a settings step. A little below the
        // client's own limits (60 s for the list, 180 s for a batch).
        allowed = Duration::from_secs(if mutating { 170 } else { 55 });
        client.deadline = tokio::time::Instant::now() + allowed;
    }
    let answer_by = client.deadline;
    let (response, _, _) = Box::pin(send_peer_rpc(client, body))
        .await
        .map_err(|result| {
            if matches!(&result, SurfaceResult::Error { error } if error.reason == "payload_too_large" || (error.code == ErrorCode::Internal && error.reason == "internal")) {
                return surface_error(result);
            }
            if mutating {
                let mut error = crate::api::command_error(
                    crate::api::Reason::UnknownOutcome,
                    "The remote machine may have applied this command; retry with the same request key",
                );
                error.retryable = true;
                error
            } else if tokio::time::Instant::now() >= answer_by {
                unanswered_read(label, allowed)
            } else {
                goat2_contracts::CommandError {
                    code: ErrorCode::Unavailable,
                    reason: "remote_unreachable".into(),
                    message: format!("{label} is offline or unreachable"),
                    retryable: true,
                    details: None,
                }
            }
        })?;
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                format!("{label} returned no result"),
            )
        })?;
        return Err(goat2_contracts::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        });
    }
    let inner: Result<Value, goat2_contracts::CommandError> =
        serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                format!("{label} returned an invalid settings result"),
            )
        })?;
    inner.map(|value| (value, actual_machine))
}
