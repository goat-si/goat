//! `git_apply_patch` (the Changes panel's hunk Stage / Unstage / Revert / Reapply): the authorization
//! every other Git write has, then the forge's checked `git apply`.

use std::path::Path;

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, GitApplyPatchAction,
    GitApplyPatchResult, ThreadId,
};

use super::super::git_actions::ApplyPatchError;
use super::super::host::ForgeHost;
use super::{map_forge_error, validate_cwd_and_thread};
use crate::api::{Reason, WsHost, command_error};
use crate::worktree::fs_gate;

/// One decoded `git_apply_patch` frame.
pub struct ApplyPatchRequest {
    pub cwd: String,
    pub thread_id: Option<ThreadId>,
    /// No thread is named and the caller said so (`cwdOnlyIntent`).
    pub cwd_only: bool,
    pub patch: String,
    pub action: GitApplyPatchAction,
}

/// Answers a `git_apply_patch` frame (any other frame is refused as invalid).
#[allow(
    clippy::result_large_err,
    reason = "CommandError is the wire error every forge handler returns"
)]
pub async fn answer(
    host: &dyn WsHost,
    forge: &ForgeHost,
    frame: ClientFrame,
) -> Result<CommandValue, CommandError> {
    let ClientFrame::GitApplyPatch {
        cwd,
        thread_id,
        cwd_only_intent,
        patch,
        action,
        ..
    } = frame
    else {
        return Err(command_error(
            Reason::InvalidRequest,
            "not a git_apply_patch frame",
        ));
    };
    let request = ApplyPatchRequest {
        cwd: cwd.as_str().to_owned(),
        thread_id,
        cwd_only: cwd_only_intent.is_some(),
        patch,
        action,
    };
    let result = git_apply_patch(host, forge, request).await?;
    Ok(CommandValue {
        git_apply_patch: Some(Box::new(result)),
        ..CommandValue::default()
    })
}

/// A thread or explicit cwd-only intent, an absolute folder resolved once (bounded), workspace
/// confinement and thread binding, then the checked apply.
#[allow(
    clippy::result_large_err,
    reason = "CommandError is the wire error every forge handler returns"
)]
pub async fn git_apply_patch(
    host: &dyn WsHost,
    forge: &ForgeHost,
    req: ApplyPatchRequest,
) -> Result<GitApplyPatchResult, CommandError> {
    if req.thread_id.is_none() && !req.cwd_only {
        return Err(command_error(
            Reason::NotAllowed,
            "Git writes require a thread or explicit cwd-only intent.",
        ));
    }
    let requested = Path::new(&req.cwd);
    if !requested.is_absolute() {
        return Err(command_error(
            Reason::InvalidRequest,
            "cwd must be an absolute path.",
        ));
    }
    let probe = requested.to_path_buf();
    let cwd = match fs_gate::probe(requested, move || std::fs::canonicalize(&probe)).await {
        Ok(Ok(path)) => path,
        Ok(Err(_)) => {
            return Err(command_error(
                Reason::NotAvailable,
                "Workspace folder is unavailable.",
            ));
        }
        Err(err) => {
            return Err(command_error(
                Reason::WorkspaceNotResponding,
                err.to_string(),
            ));
        }
    };
    validate_cwd_and_thread(host, cwd.clone(), req.thread_id.as_ref()).await?;
    forge
        .git_apply_patch(cwd, req.patch, req.action)
        .await
        .map_err(apply_patch_error)
}

/// The command error of a refused patch.
fn apply_patch_error(err: ApplyPatchError) -> CommandError {
    let (code, reason, message) = match err {
        ApplyPatchError::InvalidRequest(message) => (
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            message,
        ),
        ApplyPatchError::NotRepository => (
            AgentSurfaceErrorCode::FailedPrecondition,
            "not_repository",
            "The folder is not a Git repository.".to_owned(),
        ),
        ApplyPatchError::DoesNotApply(message) => (
            AgentSurfaceErrorCode::Conflict,
            "patch_does_not_apply",
            message,
        ),
        ApplyPatchError::Git(err) => return map_forge_error(err.into()),
    };
    CommandError {
        code,
        reason: reason.to_owned(),
        message,
        retryable: false,
        details: None,
    }
}
