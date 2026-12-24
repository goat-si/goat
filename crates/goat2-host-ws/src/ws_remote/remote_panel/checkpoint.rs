//! A peer's checkpoint restore plan, apply and undo on a thread of this machine
//! (`ui_thread_control.branch/1`).

use std::sync::Arc;

use super::*;
use goat2_host_mesh::caller_authority::CallerAuthority;

/// Runs the same functions as a local request, behind the workspace checks every peer panel gets. The
/// sender's access is read again right before the first file is written.
pub(super) async fn execute_checkpoint_panel(
    host: &Host,
    thread_id: &ThreadId,
    frame: Box<ClientFrame>,
    allow: Option<crate::terminal::client::FrameGuard>,
) -> Result<Value, CommandError> {
    let Some(allow) = allow else {
        return Err(command_error(
            Reason::NotAllowed,
            "Peer is not permitted to access thread panels on this machine",
        ));
    };
    let writes = goat2_host_ports::ws::remote_panel::is_checkpoint_write_panel_frame(&frame);
    let access = if writes {
        WorkspaceAccess::Write
    } else {
        WorkspaceAccess::ReadWorkspace
    };
    let ws = validate_peer_thread_cwd(host, thread_id, None, access)
        .await?
        .ok_or_else(|| command_error(Reason::NotAvailable, "Thread has no workspace folder."))?;
    validate_peer_git_repo_boundary(&ws).await?;
    // A plan scans the whole worktree, like a diff read. A write waits for the thread's own locks.
    let _permit = if writes {
        None
    } else {
        Some(PEER_VCS_READS.try_acquire().map_err(|_| CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
            reason: "busy".into(),
            message: "too many diff reads in flight".into(),
            retryable: true,
            details: None,
        })?)
    };
    let svc = host
        .checkpoints()
        .ok_or_else(|| command_error(Reason::NotAvailable, "this host serves no checkpoints"))?;
    let owner: Arc<dyn WsHost> = Arc::new(host.clone());
    let answer = CallerAuthority::new(move || allow())
        .scope(async {
            use goat2_host_ports::checkpoint_restore as restore;
            match *frame {
                ClientFrame::CheckpointRestore {
                    checkpoint_id,
                    dry_run,
                    expected_plan_hash,
                    ..
                } => {
                    let hash = expected_plan_hash.as_deref();
                    Box::pin(restore::serve_checkpoint_restore(
                        owner,
                        &svc,
                        thread_id,
                        &checkpoint_id,
                        dry_run,
                        hash,
                    ))
                    .await
                }
                ClientFrame::CheckpointRedo { redo_id, .. } => {
                    Box::pin(restore::serve_checkpoint_redo(
                        owner, &svc, thread_id, &redo_id,
                    ))
                    .await
                }
                _ => Err(("bad_frame", "unsupported remote panel frame".into())),
            }
        })
        .await
        .map_err(|(code, message)| CommandError {
            code: if code == "not_allowed" {
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied
            } else {
                goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
            },
            reason: code.to_owned(),
            message,
            retryable: false,
            details: None,
        })?;
    serde_json::to_value(answer).map_err(|e| command_error(Reason::Internal, e.to_string()))
}
