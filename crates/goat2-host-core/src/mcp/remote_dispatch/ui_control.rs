//! UI thread control and asset reads on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;
use goat2_host_peer::rpc::outdated_if_bad_frame;

pub(crate) async fn ui_thread_control(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
    from_phone: bool,
    device: Option<Box<goat2_host_peer::rpc::EnvelopeDevice>>,
) -> crate::api::CommandReply {
    let surface_error = |result: SurfaceResult| match result {
        SurfaceResult::Error { error } => goat2_contracts::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        },
        _ => crate::api::command_error(crate::api::Reason::Internal, "Invalid peer error"),
    };
    let artifact_command = matches!(
        frame,
        goat2_contracts::ClientFrame::ArtifactList { .. }
            | goat2_contracts::ClientFrame::ArtifactGet { .. }
            | goat2_contracts::ClientFrame::ArtifactReadText { .. }
            | goat2_contracts::ClientFrame::ArtifactCreate { .. }
            | goat2_contracts::ClientFrame::ArtifactPromote { .. }
            | goat2_contracts::ClientFrame::ArtifactRestore { .. }
            | goat2_contracts::ClientFrame::ArtifactDelete { .. }
            | goat2_contracts::ClientFrame::ArtifactRename { .. }
            | goat2_contracts::ClientFrame::ArtifactUpdate { .. }
            | goat2_contracts::ClientFrame::ArtifactSetStarred { .. }
            | goat2_contracts::ClientFrame::ArtifactSaveToWorkspace { .. }
            | goat2_contracts::ClientFrame::ArtifactSetPinned { .. }
    );
    let mut client =
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
            .await
            .map_err(|result| {
                let mut error = surface_error(result);
                if artifact_command && error.code == ErrorCode::Unavailable {
                    error.reason = "not_available".into();
                }
                if error.reason == "remote_outdated" {
                    error.message = format!(
                        "Update GOAT 2 on {}",
                        if machine.name.trim().is_empty() {
                            &machine.node_id
                        } else {
                            &machine.name
                        }
                    );
                }
                error
            })?;
    if client.peer_device_id != machine.node_id {
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !client.supports_ui_thread_control {
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!(
                "Update GOAT 2 on {}",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            ),
            retryable: false,
            details: None,
        });
    }
    use goat2_host_peer::thread_commands::{ThreadCommandKind, clear_thread_command_machine};
    let outdated = |message: &str| goat2_contracts::CommandError {
        code: ErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message: message.into(),
        retryable: false,
        details: None,
    };
    // An older peer would refuse the frame shape; say so instead of an opaque refusal (checked before the
    // machine is cleared, so nothing is sent).
    match goat2_host_peer::thread_commands::thread_command_machine(&frame).map(|(_, kind)| kind) {
        Some(ThreadCommandKind::Artifacts) if !client.supports_ui_thread_artifacts => {
            return Err(outdated("Update the remote machine to use its artifacts"));
        }
        Some(ThreadCommandKind::MergeReceipts) if !client.supports_ui_merge_receipts => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {}",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::RemoveWorktree) if !client.supports_ui_remove_worktree => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {}",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        // An older owner refuses the frame shape: the person approves on that machine instead.
        Some(ThreadCommandKind::WorktreeScript) if !client.supports_ui_worktree_scripts => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {} to approve its setup scripts and Git hooks from another machine",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::Workspace) if !client.supports_ui_thread_workspace => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {}",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::MarkRead) if !client.supports_ui_mark_read => {
            return Err(outdated(
                "Update the remote machine to share read state with it",
            ));
        }
        // The client sends single marks then.
        Some(ThreadCommandKind::MarkReadMany)
            if !client.supports(goat2_host_peer::peer::MESH_CAP_UI_MARK_READ_MANY) =>
        {
            return Err(outdated(&format!("Update GOAT 2 on {}", client.peer_name)));
        }
        Some(ThreadCommandKind::Command) if !client.supports_ui_thread_commands => {
            return Err(outdated(
                "Update the remote machine to change its threads from here",
            ));
        }
        Some(ThreadCommandKind::DeleteArchive) if !client.supports_ui_delete_archive => {
            // GOAT 1 addresses archive and delete to the thread's own environment
            // (useThreadActionMenu.ts:346); an older owner refuses the frame shape.
            return Err(outdated(&format!(
                "Update GOAT 2 on {} to delete or archive its threads from another machine",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::SecretAnswer) if !client.supports_ui_secret_answers => {
            return Err(outdated(
                "Update the remote machine to answer its secret requests from here",
            ));
        }
        Some(ThreadCommandKind::SecretEnvelope) if !client.supports_ui_secret_envelopes => {
            return Err(outdated(
                "Update the remote machine to send it sealed answers from here",
            ));
        }
        Some(ThreadCommandKind::RemoteVault)
            if !client.supports(goat2_host_peer::peer::MESH_CAP_REMOTE_VAULT) =>
        {
            return Err(outdated(&format!("Update GOAT 2 on {}", client.peer_name)));
        }
        Some(ThreadCommandKind::MoreCommand) if !client.supports_ui_more_thread_commands => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {} to reorder its pinned threads or stop its held Codex turns from another machine",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::SideChatFork) if !client.supports_ui_side_chat_fork => {
            // GOAT 1 creates a side chat or fork in the thread's own environment
            // (SideChatSurface.tsx:92-105, useForkThread.ts:80-82); an older owner refuses the frame.
            return Err(outdated(&format!(
                "Update GOAT 2 on {} to start side chats and forks of its threads from another machine",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::Offload)
            if !client.supports(goat2_host_peer::peer::MESH_CAP_UI_OFFLOAD) =>
        {
            return Err(outdated(&format!("Update GOAT 2 on {}", client.peer_name)));
        }
        // An older owner refuses the frame shape: say so before anything is sent.
        Some(ThreadCommandKind::McpApp) if !client.supports_ui_mcp_apps => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {} to use the app views of its threads from another machine",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(ThreadCommandKind::Branch) if !client.supports_ui_branch => {
            return Err(outdated(&format!(
                "Update GOAT 2 on {} to edit earlier messages and switch versions of its threads from another machine",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        Some(_) => {}
        None => {
            return Err(crate::api::command_error(
                crate::api::Reason::InvalidRequest,
                "Unsupported remote command",
            ));
        }
    }
    // An owner without Plan enforcement on change would take a Plan change and keep running
    // Default with writes: refuse it here, before anything is sent.
    if let goat2_contracts::ClientFrame::ChangeThread {
        interaction_mode,
        runtime_mode,
        model_selection,
        ..
    } = &frame
        && selects_plan(
            interaction_mode.as_ref(),
            runtime_mode.as_ref(),
            model_selection.as_ref(),
        )
        && !client.supports_ui_thread_interaction
    {
        return Err(outdated(&format!(
            "Update GOAT 2 on {} to turn on Plan mode for its threads from another machine",
            if machine.name.trim().is_empty() {
                &machine.node_id
            } else {
                &machine.name
            }
        )));
    }
    // A typed decision answer (outcome answered with text, no answers or option) is new with
    // remote_dispatch.decisions/1: an older machine's actor refuses it, so say so before sending.
    if let goat2_contracts::ClientFrame::ResolveRequest {
        outcome,
        text,
        answers,
        option_id,
        ..
    } = &frame
        && *outcome == goat2_contracts::RequestOutcome::Answered
        && text.is_some()
        && answers.is_none()
        && option_id.is_none()
        && !client.supports_remote_decisions
    {
        return Err(outdated(&format!(
            "Update GOAT 2 on {} to answer its decisions in your own words; pick an option instead",
            if machine.name.trim().is_empty() {
                &machine.node_id
            } else {
                &machine.name
            }
        )));
    }
    // A peer without the bot model policy would ignore a one-reply override and answer on the
    // thread's own model: refuse it here, before anything is sent.
    if matches!(
        &frame,
        goat2_contracts::ClientFrame::SendInput {
            model_override: Some(_),
            ..
        }
    ) && !client.supports_bot_model_policy
    {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            format!(
                "{} does not run one-reply model overrides; send the message without one",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            ),
        ));
    }
    // Normalize empty contextRecords so older peers without `contextRecords` in their closed
    // `send_input` allowlist are never sent an empty `"contextRecords": []` key.
    if let goat2_contracts::ClientFrame::SendInput {
        context_records, ..
    } = &mut frame
        && context_records.as_ref().is_some_and(Vec::is_empty)
    {
        *context_records = None;
    }
    let has_send_context_records = matches!(
        &frame,
        goat2_contracts::ClientFrame::SendInput {
            context_records: Some(records),
            ..
        } if !records.is_empty()
    );
    let has_send_model_override = matches!(
        &frame,
        goat2_contracts::ClientFrame::SendInput {
            model_override: Some(_),
            ..
        }
    );
    let detaches = matches!(&frame, goat2_contracts::ClientFrame::SetThreadParent { detach, .. } if *detach == Some(true));
    let is_delete = matches!(frame, goat2_contracts::ClientFrame::DeleteThread { .. });
    let is_artifact_read = matches!(frame, goat2_contracts::ClientFrame::ArtifactReadText { .. });
    // GOAT 1 #3148: read the caller's authority again before the bytes go and before the message goes.
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    // The person's files are this host's draft uploads: the thread's machine gets the bytes first, on
    // this stream, and the message names its own uploads (ui_thread_control.attachments/1).
    let uploads = match &mut frame {
        goat2_contracts::ClientFrame::SendInput {
            thread_id,
            attachments,
            ..
        } => attachments.as_mut().map(|list| (&*thread_id, list)),
        goat2_contracts::ClientFrame::RewindBranch {
            thread_id,
            attachments,
            ..
        } => Some((&*thread_id, attachments)),
        _ => None,
    };
    if let Some((thread_id, list)) = uploads.filter(|(_, list)| !list.is_empty()) {
        if !client.supports_ui_attachments {
            return Err(outdated(&format!(
                "Update {} to send attachments to its threads. Send the message without them, or update that machine first.",
                if machine.name.trim().is_empty() {
                    &machine.node_id
                } else {
                    &machine.name
                }
            )));
        }
        *list = Box::pin(crate::mcp::remote_attachments::forward(
            host,
            &mut client,
            machine,
            thread_id,
            std::mem::take(list),
        ))
        .await?;
        // The transfer had its own deadlines; the message gets a full one of its own.
        client.deadline =
            tokio::time::Instant::now() + host.inner.mesh.remote_dispatch().rpc_timeout();
    }
    let from_phone = from_phone
        && matches!(
            goat2_host_peer::thread_commands::thread_command_machine(&frame),
            Some((_, ThreadCommandKind::Workspace))
        );
    // A rewind may fork the provider session (up to 20 s) and restore files before it answers.
    if matches!(frame, goat2_contracts::ClientFrame::RewindBranch { .. }) {
        client.deadline = tokio::time::Instant::now()
            + host.inner.mesh.remote_dispatch().rpc_timeout() * FILE_RESTORE_DEADLINES;
    }
    clear_thread_command_machine(&mut frame);
    if let Some(ended) = caller_authority_ended() {
        return Err(ended);
    }
    // A secret answer has no replay (the owner keeps no receipt for it): after a lost reply the
    // person checks the request, which says whether the answer arrived.
    let retry_hint = if matches!(
        frame,
        goat2_contracts::ClientFrame::AnswerSecretRequest { .. }
            | goat2_contracts::ClientFrame::AnswerSecretEnvelope { .. }
    ) {
        "The remote machine may have taken this answer; check the request before answering again"
    } else {
        "The remote machine may have applied this command; retry with the same request key"
    };
    let (response, _, _) = send_peer_rpc(client, PeerRpcBody::UiThreadControl { frame, from_phone, device })
        .await
        .map_err(|result| {
            if matches!(&result, SurfaceResult::Error { error } if error.reason == "payload_too_large" || (error.code == ErrorCode::Internal && error.reason == "internal")) {
                return surface_error(result);
            }
            let mut error = crate::api::command_error(crate::api::Reason::UnknownOutcome, retry_hint);
            error.retryable = true;
            error
        })?;
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            crate::api::command_error(
                crate::api::Reason::UnknownOutcome,
                "The remote machine returned no result; retry with the same request key",
            )
        })?;
        if let Some(outdated_err) = translate_send_input_bad_frame_if_outdated(
            &error,
            machine,
            has_send_context_records,
            has_send_model_override,
        )
        .or_else(|| {
            detaches.then(|| outdated_if_bad_frame(&error, machine, "detach its threads"))?
        }) {
            return Err(outdated_err);
        }
        return Err(goat2_contracts::CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        });
    }
    let reply: crate::api::CommandReply =
        serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::UnknownOutcome,
                "The remote machine returned an invalid result; retry with the same request key",
            )
        })?;
    if is_artifact_read
        && let Ok(value) = &reply
        && !verify_artifact_text(value)
    {
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "integrity_failed".into(),
            message: "The remote artifact text failed its integrity check".into(),
            retryable: false,
            details: None,
        });
    }
    // A delete receipt names the owning machine's recovery shelf; this host cannot restore it, so
    // a client must not offer Undo against it here.
    reply.map(|mut value| {
        if is_delete {
            value.delete_receipt = None;
        }
        value
    })
}

/// Refuse text which does not match the version metadata returned by the owner.
fn verify_artifact_text(value: &crate::api::CommandValue) -> bool {
    value.artifact_text.as_ref().is_some_and(|item| {
        let digest = Sha256::digest(item.text.as_bytes());
        item.text.len() as u64 <= goat2_contracts::ARTIFACT_MAX_TEXT_BYTES
            && format!("{digest:x}") == item.version.content_sha256
    })
}

/// A person's asset URL (`create_asset_url` / `workspace_asset_url` with `machine`) for a thread on
/// another machine (H3, [goat2_host_peer::peer::MESH_CAP_UI_ASSETS]): that machine mints its own URL
/// with its own checks (`ui_asset_open`), and this host answers a URL of its own that serves the
/// owner's bytes over the direct peer link ([PeerAssetReader]). The owner's token stays here.
pub(crate) async fn ui_asset_url(
    host: &Host,
    machine: &MachineRef,
    mut frame: goat2_contracts::ClientFrame,
) -> crate::api::CommandReply {
    let label = if machine.name.trim().is_empty() {
        machine.node_id.clone()
    } else {
        machine.name.trim().to_owned()
    };
    let client = open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), &machine.node_id)
        .await
        .map_err(|result| match result {
            SurfaceResult::Error { error } => goat2_contracts::CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: None,
            },
            _ => crate::api::command_error(crate::api::Reason::Internal, "Invalid peer error"),
        })?;
    if client.peer_device_id != machine.node_id {
        return Err(crate::api::command_error(
            crate::api::Reason::IdentityChanged,
            "The remote machine identity changed",
        ));
    }
    if !client.supports_ui_assets {
        return Err(goat2_contracts::CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to show its images and files here"),
            retryable: false,
            details: None,
        });
    }
    match &mut frame {
        goat2_contracts::ClientFrame::CreateAssetUrl { machine, .. }
        | goat2_contracts::ClientFrame::WorkspaceAssetUrl { machine, .. } => *machine = None,
        _ => {
            return Err(crate::api::command_error(
                crate::api::Reason::InvalidRequest,
                "not an asset URL request",
            ));
        }
    }
    let (response, _, _) = send_peer_rpc(client, PeerRpcBody::UiAssetOpen { frame })
        .await
        .map_err(|_| {
            let mut error = crate::api::command_error(
                crate::api::Reason::NotAvailable,
                format!("{label} did not answer; try again"),
            );
            error.retryable = true;
            error
        })?;
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                "The remote machine returned no result",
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
    let owner: goat2_contracts::mcp_app::AssetUrl =
        serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                "The remote machine returned an invalid asset URL",
            )
        })?;
    let url = host
        .inner
        .files
        .assets()
        .mint_remote(&machine.node_id, &owner)
        .map_err(|_| {
            crate::api::command_error(
                crate::api::Reason::Internal,
                "the asset could not be prepared",
            )
        })?;
    Ok(crate::api::CommandValue {
        asset_url: Some(Box::new(url)),
        ..Default::default()
    })
}

/// The owner side of `ui_asset_open`: this host's own URL for one of its threads' files, with the
/// checks a local request gets (the thread must be here; a workspace file must resolve inside that
/// thread's workspace).
pub(super) async fn ui_asset_open(
    host: &Host,
    frame: goat2_contracts::ClientFrame,
) -> Result<goat2_contracts::mcp_app::AssetUrl, goat2_contracts::CommandError> {
    match frame {
        goat2_contracts::ClientFrame::CreateAssetUrl { .. } => WsHost::command(host, frame)
            .await?
            .asset_url
            .map(|url| *url)
            .ok_or_else(|| crate::api::command_error(crate::api::Reason::Internal, "no asset URL")),
        goat2_contracts::ClientFrame::WorkspaceAssetUrl {
            thread_id: Some(thread_id),
            cwd,
            relative_path,
            ..
        } => {
            crate::ws::remote_panel::mint_peer_workspace_asset(
                host,
                &thread_id,
                cwd.as_str(),
                relative_path,
            )
            .await
        }
        _ => Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "unsupported asset URL request",
        )),
    }
}

/// The owner side of `ui_asset_read`: at most [goat2_host_peer::rpc::REMOTE_ASSET_CHUNK_BYTES] of
/// one of this host's own asset URLs.
pub(super) async fn ui_asset_read(
    host: &Host,
    req_id: String,
    token: String,
    offset: u64,
    len: u32,
) -> PeerRpcResponse {
    use base64::Engine as _;
    let assets = host.inner.files.assets().clone();
    let read = tokio::task::spawn_blocking(move || assets.read_chunk(&token, offset, len)).await;
    match read {
        Ok(Ok(chunk)) => {
            let value = goat2_host_peer::rpc::UiAssetChunk {
                data: base64::engine::general_purpose::STANDARD.encode(&chunk.bytes),
                total: chunk.total,
                content_type: chunk.content_type,
                etag: chunk.etag,
            };
            PeerRpcResponse::ok(req_id, serde_json::to_value(value).unwrap_or_default())
        }
        Ok(Err(crate::assets::AssetError::Busy)) => PeerRpcResponse::err(
            req_id,
            ErrorCode::ResourceExhausted,
            "busy",
            "Too many file reads at once; try again",
            true,
        ),
        Ok(Err(crate::assets::AssetError::TooLarge)) => PeerRpcResponse::err(
            req_id,
            ErrorCode::FailedPrecondition,
            "too_large",
            "This file is too large to preview",
            false,
        ),
        Ok(Err(crate::assets::AssetError::Unsatisfiable(_))) => PeerRpcResponse::err(
            req_id,
            ErrorCode::InvalidRequest,
            "range_not_satisfiable",
            "The range is past the end of the file",
            false,
        ),
        _ => PeerRpcResponse::err(
            req_id,
            ErrorCode::NotFound,
            "asset_not_found",
            "This file is no longer available",
            false,
        ),
    }
}

/// Reads the bytes of an asset another machine minted ([ui_asset_url]) over one direct peer stream
/// per response (the asset service's [crate::assets::remote::RemoteAssetReader]).
pub(crate) struct PeerAssetReader {
    pub(crate) svc: Arc<RemoteDispatchService>,
}

pub(super) struct PeerAssetSession {
    client: PeerRpcClient,
    svc: Arc<RemoteDispatchService>,
}

impl crate::assets::remote::RemoteAssetReader for PeerAssetReader {
    fn open(
        &self,
        node_id: String,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<Box<dyn crate::assets::remote::RemoteAssetSession>, crate::assets::AssetError>,
    > {
        let svc = self.svc.clone();
        Box::pin(async move {
            let client = open_and_handshake_peer_rpc(&svc, &node_id)
                .await
                .map_err(|_| crate::assets::AssetError::Remote)?;
            if client.peer_device_id != node_id || !client.supports_ui_assets {
                return Err(crate::assets::AssetError::Remote);
            }
            Ok(Box::new(PeerAssetSession { client, svc })
                as Box<dyn crate::assets::remote::RemoteAssetSession>)
        })
    }
}

impl crate::assets::remote::RemoteAssetSession for PeerAssetSession {
    fn read(
        &mut self,
        owner_token: String,
        offset: u64,
        len: u32,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<crate::assets::remote::RemoteAssetChunk, crate::assets::AssetError>,
    > {
        Box::pin(async move {
            use crate::assets::AssetError;
            use base64::Engine as _;
            let deadline = tokio::time::Instant::now() + self.svc.rpc_timeout();
            let body = PeerRpcBody::UiAssetRead {
                token: owner_token,
                offset,
                len,
            };
            let response = rpc_round_trip(&mut self.client, body, deadline)
                .await
                .map_err(|_| AssetError::Remote)?;
            if !response.ok {
                return Err(match response.error.as_ref().map(|e| e.reason.as_str()) {
                    Some("asset_not_found") => AssetError::NotFound,
                    Some("too_large") => AssetError::TooLarge,
                    Some("busy") => AssetError::Busy,
                    _ => AssetError::Remote,
                });
            }
            let chunk: goat2_host_peer::rpc::UiAssetChunk =
                serde_json::from_value(response.value.unwrap_or(Value::Null))
                    .map_err(|_| AssetError::Remote)?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(chunk.data)
                .map_err(|_| AssetError::Remote)?;
            if bytes.len() > len as usize {
                return Err(AssetError::Remote);
            }
            Ok(crate::assets::remote::RemoteAssetChunk {
                bytes,
                total: chunk.total,
                content_type: chunk.content_type,
                etag: chunk.etag,
            })
        })
    }
}

/// Peers before #4450 reject `send_input` carrying `contextRecords` or `modelOverride` during
/// `PeerRpcRequest` deserialization with `InvalidRequest` / `"bad_frame"` (before anything runs on
/// that machine). Surface an actionable `remote_outdated` error instead of an opaque frame refusal.
fn translate_send_input_bad_frame_if_outdated(
    error: &goat2_host_peer::rpc::PeerRpcError,
    machine: &MachineRef,
    has_context_records: bool,
    has_model_override: bool,
) -> Option<goat2_contracts::CommandError> {
    let feature = match (has_context_records, has_model_override) {
        (true, true) => "send context mentions and one-reply model overrides to its threads",
        (true, false) => "send context mentions to its threads",
        (false, true) => "send one-reply model overrides to its threads",
        (false, false) => return None,
    };
    outdated_if_bad_frame(error, machine, feature)
}

#[cfg(test)]
mod artifact_integrity_tests {
    use super::*;

    #[test]
    fn remote_artifact_text_must_match_version_hash() {
        let hash = format!("{:x}", Sha256::digest(b"hello"));
        let mut value: crate::api::CommandValue = serde_json::from_value(json!({
            "artifactText": {
                "artifact": {"artifactId":"art_00000000000000000000000000000000", "title":"a", "kind":"html", "status":"active", "latestVersion":1, "latestVersionId":"artv_00000000000000000000000000000000", "createdAtMs":1, "updatedAtMs":1},
                "version": {"artifactId":"art_00000000000000000000000000000000", "version":1, "versionId":"artv_00000000000000000000000000000000", "contentSha256":hash, "rawBytes":5, "storedBytes":5, "pinned":false, "change":"create", "createdAtMs":1},
                "text":"hello"
            }
        })).unwrap();
        assert!(verify_artifact_text(&value));
        value.artifact_text.as_mut().unwrap().text = "tampered".into();
        assert!(!verify_artifact_text(&value));
        assert!(!verify_artifact_text(&Default::default()));
    }
}

#[cfg(test)]
mod send_input_outdated_tests {
    use super::*;
    use goat2_host_peer::rpc::PeerRpcError;

    #[test]
    fn translates_older_peer_bad_frame_for_context_records_and_model_override() {
        let machine = MachineRef {
            node_id: "cc-09".into(),
            name: "cc-09".into(),
        };
        let bad_frame = PeerRpcError {
            code: ErrorCode::InvalidRequest,
            reason: "bad_frame".into(),
            message: "Invalid peer RPC request".into(),
            retryable: false,
        };

        let ctx_only =
            translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, true, false)
                .expect("contextRecords bad_frame translates to remote_outdated");
        assert_eq!(ctx_only.code, ErrorCode::FailedPrecondition);
        assert_eq!(ctx_only.reason, "remote_outdated");
        assert!(!ctx_only.retryable);
        assert!(ctx_only.message.contains("Update GOAT 2 on cc-09"));
        assert!(ctx_only.message.contains("context mentions"));

        let ov_only = translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, false, true)
            .expect("modelOverride bad_frame translates to remote_outdated");
        assert_eq!(ov_only.reason, "remote_outdated");
        assert!(ov_only.message.contains("one-reply model overrides"));

        let both = translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, true, true)
            .expect("both fields bad_frame translates to remote_outdated");
        assert_eq!(both.reason, "remote_outdated");
        assert!(both.message.contains("context mentions"));
        assert!(both.message.contains("one-reply model overrides"));

        // Plain send_input without either field keeps the raw peer error untouched.
        assert!(
            translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, false, false)
                .is_none()
        );

        // Non-bad_frame errors (e.g. validation invalid_request) are never rewritten.
        let validation_err = PeerRpcError {
            code: ErrorCode::InvalidRequest,
            reason: "invalid_request".into(),
            message: "contextRecords[0].mentionId must be non-empty".into(),
            retryable: false,
        };
        assert!(
            translate_send_input_bad_frame_if_outdated(&validation_err, &machine, true, true)
                .is_none()
        );
    }
}
