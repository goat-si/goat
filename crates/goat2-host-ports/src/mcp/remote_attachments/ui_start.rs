//! Peer-scoped attachment forwarding, ownership verification, and command prep for `UiStartThread`.

use std::sync::Arc;

use goat2_contracts::{ChatAttachment, ClientFrame, CommandError, MachineRef, ThreadKind};
use sha2::{Digest, Sha256};

use super::send::{command_error, forward_start};
use super::{AttachmentSender, hex};
use crate::api::{ErrorCode, Reason, SurfaceResult, command_error as reason_error};
use crate::assets::uploads::AttachmentUploads;
use crate::mcp::remote_dispatch::{PeerRpcError, UiStartRequest};
use crate::ws::peer::Peer;

/// Key prefix of draft uploads staged on this host by Pen-authenticated `peer_node_id` for `UiStartThread`.
pub fn ui_start_peer_prefix(peer_node_id: &str) -> String {
    format!(
        "mesh-start-{}.",
        &hex(&Sha256::digest(peer_node_id.as_bytes()))[..32]
    )
}

/// Whether every attachment named in `UiStartRequest.attachments` is a draft upload staged by
/// Pen-authenticated `peer_node_id` (checked via non-client-controlled `peer_owner` + key prefix).
pub fn ui_start_owned(
    uploads: &AttachmentUploads,
    peer_node_id: &str,
    attachments: &[ChatAttachment],
) -> bool {
    let record = crate::assets::uploads::draft_thread_id();
    let prefix = ui_start_peer_prefix(peer_node_id);
    attachments.iter().all(|a| {
        uploads.upload_peer_owner(&record, &a.id).as_deref() == Some(peer_node_id)
            && uploads
                .upload_key(&record, &a.id)
                .is_some_and(|key| key.starts_with(&prefix))
    })
}

/// Fail-closed refusal when `UiStartRequest.attachments` are not owned by the authenticated peer.
pub fn ui_start_attachments_denied() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "not_allowed",
        "attachments were not uploaded by this peer",
        false,
    )
}

/// Off-thread verification that every attachment in `UiStartRequest.attachments` belongs to `peer_node_id`.
pub async fn verify_ui_start_peer_attachments(
    uploads: Arc<AttachmentUploads>,
    peer_node_id: String,
    attachments: Vec<ChatAttachment>,
) -> bool {
    tokio::task::spawn_blocking(move || ui_start_owned(&uploads, &peer_node_id, &attachments))
        .await
        .unwrap_or(false)
}

/// Builds the peer-scoped receipt key, canonical fingerprint, and local `StartThread` frame for `UiStartThread`.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the peer RPC handler refusal type
#[allow(clippy::type_complexity)] // reason: direct tuple avoids a single-caller wrapper struct
pub fn prepare_ui_start_command(
    peer: &Peer,
    mut request: UiStartRequest,
) -> Result<(String, String, ClientFrame, Option<Vec<ChatAttachment>>), SurfaceResult> {
    if request.attachments.as_ref().is_some_and(Vec::is_empty) {
        request.attachments = None;
    }
    let key = format!("{}:ui:{}", peer.node_id, request.client_request_id);
    let Ok(value) = serde_json::to_vec(&request) else {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "invalid UI launch request",
            false,
        ));
    };
    let fingerprint = format!("{:x}", Sha256::digest(value));
    let attachments = request.attachments.clone();
    let command = ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: request.interaction_mode,
        req_id: key.clone(),
        client_request_id: key.clone(),
        kind: ThreadKind::User,
        title: request.title,
        bot_id: None,
        parent: None,
        side_chat_of: None,
        machine: None,
        model_selection: Some(request.model_selection),
        runtime_mode: request.runtime_mode,
        cwd: request.cwd,
        text: request.text,
        attachments: request.attachments,
        context_records: None,
        mode: None,
        workspace_strategy: request.workspace_strategy,
        project_id: request.project_id,
    };
    Ok((key, fingerprint, command, attachments))
}

/// Validates capability and forwards `request.attachments` to the peer's draft area before `UiStartThread`.
/// Returns `Err((error, passing))` where `passing = true` keeps the key retryable.
pub async fn forward_ui_start_attachments<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    machine: &MachineRef,
    peer_name: &str,
    supports_start_attachments: bool,
    request: &mut UiStartRequest,
) -> Result<(), (CommandError, bool)> {
    if request.attachments.as_ref().is_some_and(Vec::is_empty) {
        request.attachments = None;
    }
    let Some(attachments) = request.attachments.take() else {
        return Ok(());
    };
    if !supports_start_attachments {
        return Err((
            command_error(
                ErrorCode::Unavailable,
                "not_available",
                format!(
                    "Update {peer_name} to start a thread with attachments. Start without them, or update that machine first."
                ),
                false,
            ),
            true,
        ));
    }
    // `UiStartThread` has not been sent yet, so any pre-start attachment transfer refusal is
    // passing (never cached in the relaying host's dedupe table) and retries after fixing the draft.
    let forwarded = forward_start(
        host,
        client,
        machine,
        &request.client_request_id,
        attachments,
    )
    .await
    .map_err(|err| (err, true))?;
    request.attachments = Some(forwarded);
    Ok(())
}

/// Maps a remote `UiStartThread` peer error into `(CommandError, passing)`.
pub fn map_ui_start_remote_error(
    peer_name: &str,
    error: Option<PeerRpcError>,
) -> (CommandError, bool) {
    let Some(error) = error else {
        return (
            reason_error(Reason::UnknownOutcome, "missing remote receipt"),
            true,
        );
    };
    match error.reason.as_str() {
        "idempotency_conflict" | "idempotency_mismatch" => (
            reason_error(Reason::IdempotencyConflict, error.message),
            false,
        ),
        "unknown_outcome" | "outcome_unknown" => {
            (reason_error(Reason::UnknownOutcome, error.message), true)
        }
        "not_available" | "placement_cordoned" | "too_many_requests" => {
            (reason_error(Reason::NotAvailable, error.message), true)
        }
        "project_not_found" | "project_archived" => (
            CommandError {
                code: error.code,
                reason: error.reason,
                message: format!(
                    "{peer_name} no longer has that project (it was removed or archived there); choose another project"
                ),
                retryable: false,
                details: None,
            },
            false,
        ),
        _ => (
            CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: None,
            },
            false,
        ),
    }
}
