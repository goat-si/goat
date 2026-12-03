//! Peer workspace confinement, git repository root boundary, and terminal ownership validation.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{CommandError, ProjectText, ThreadId, ThreadKind, WorktreePreparation};

use crate::api::{Reason, command_error};
use crate::terminal::{TerminalInfo, TerminalService};
use crate::ws::WsHost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceAccess {
    Read,
    ReadWorkspace,
    Terminal,
    Write,
}

#[derive(Clone, Debug)]
pub(crate) struct ValidatedWorkspace {
    pub(crate) canonical_root: PathBuf,
    pub(crate) canonical_cwd: String,
}

#[allow(clippy::result_large_err)]
pub(crate) fn canonical_project_text(path: &str) -> Result<ProjectText, CommandError> {
    ProjectText::parse(path)
        .map_err(|_| command_error(Reason::NotAllowed, "resolved workspace path is invalid"))
}

/// Validates that `thread_id` exists on this host and (when `cwd` is supplied or workspace access
/// requires a folder) resolves and canonicalizes both the thread's workspace root and `cwd` so
/// handlers consume the exact canonical directory that passed confinement.
#[allow(clippy::result_large_err)]
pub(crate) async fn validate_peer_thread_cwd(
    host: &dyn WsHost,
    thread_id: &ThreadId,
    cwd: Option<&str>,
    access: WorkspaceAccess,
) -> Result<Option<ValidatedWorkspace>, CommandError> {
    let card = host
        .store()
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "no such thread"))?;
    let needs_workspace = cwd.is_some()
        || matches!(
            access,
            WorkspaceAccess::ReadWorkspace | WorkspaceAccess::Terminal | WorkspaceAccess::Write
        );
    // Bot/Worker threads without a workspace fall back to `$HOME` in `resolve_existing_thread_cwd`;
    // refuse all workspace reads, terminals, and writes on them (matches `forge/ws.rs:197` and `commands.rs:4133`).
    if needs_workspace && card.kind != ThreadKind::User && card.workspace.is_none() {
        return Err(crate::files::file_io::FileFailure::WorkspacePathOutsideRoot.to_command_error());
    }
    if matches!(access, WorkspaceAccess::Terminal | WorkspaceAccess::Write) {
        if card.archived_at.is_some() {
            return Err(command_error(Reason::NotAllowed, "thread is archived"));
        }
        if card.workspace.as_ref().is_some_and(|w| {
            w.preparation.is_some() && w.preparation != Some(WorktreePreparation::Ready)
        }) {
            return Err(command_error(
                Reason::NotAvailable,
                "Thread workspace preparation is not ready.",
            ));
        }
    }
    if !needs_workspace {
        return Ok(None);
    }
    let resolved = crate::worktree::wiring::resolve_existing_thread_cwd(&card)
        .map_err(|err| command_error(Reason::NotAvailable, err.to_string()))?;
    if resolved.trim().is_empty() {
        return Err(command_error(
            Reason::NotAvailable,
            "Thread has no workspace folder.",
        ));
    }
    let requested = cwd.map(str::to_owned);
    let root = PathBuf::from(resolved);
    let validated =
        tokio::task::spawn_blocking(move || -> Result<ValidatedWorkspace, CommandError> {
            let canonical_root = std::fs::canonicalize(&root).map_err(|_| {
                command_error(
                    Reason::NotAvailable,
                    "Thread workspace folder does not exist.",
                )
            })?;
            let canonical_cwd_path = match requested {
                Some(req) => {
                    let req_path = PathBuf::from(&req);
                    if !req_path.is_absolute() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "cwd does not belong to the specified thread",
                        ));
                    }
                    let canonical_req = std::fs::canonicalize(&req_path).map_err(|_| {
                        command_error(
                            Reason::NotAllowed,
                            "cwd does not belong to the specified thread",
                        )
                    })?;
                    if !canonical_req.starts_with(&canonical_root) {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "cwd does not belong to the specified thread",
                        ));
                    }
                    canonical_req
                }
                None => canonical_root.clone(),
            };
            let canonical_cwd = canonical_cwd_path
                .to_str()
                .ok_or_else(|| {
                    command_error(Reason::NotAllowed, "workspace path is not valid UTF-8")
                })?
                .to_owned();
            Ok(ValidatedWorkspace {
                canonical_root,
                canonical_cwd,
            })
        })
        .await
        .map_err(|_| command_error(Reason::Internal, "workspace check did not finish"))??;
    Ok(Some(validated))
}

/// Ensures any Git repository discovered from `ws.canonical_cwd` has its worktree root inside
/// `ws.canonical_root`, preventing a subdirectory workspace from mutating a parent repository.
/// Uses the same bounded, selector-stripped Git runner as `checkpoint` so discovery and execution
/// always resolve the exact same repository.
#[allow(clippy::result_large_err)]
pub(crate) async fn validate_peer_git_repo_boundary(
    ws: &ValidatedWorkspace,
) -> Result<(), CommandError> {
    let out = crate::checkpoint::git::Git::new(&ws.canonical_cwd, ["rev-parse", "--show-toplevel"])
        .allow_nonzero()
        .run()
        .await
        .map_err(|_| command_error(Reason::Internal, "failed to verify git repository root"))?;
    if out.code != 0 {
        return Ok(());
    }
    let toplevel = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if toplevel.is_empty() {
        return Ok(());
    }
    let canonical_root = ws.canonical_root.clone();
    tokio::task::spawn_blocking(move || -> Result<(), CommandError> {
        let canonical_top = std::fs::canonicalize(&toplevel).map_err(|_| {
            command_error(
                Reason::NotAllowed,
                "git repository root is outside the thread workspace",
            )
        })?;
        if !canonical_top.starts_with(&canonical_root) {
            return Err(command_error(
                Reason::NotAllowed,
                "git repository root is outside the thread workspace",
            ));
        }
        Ok(())
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "git repository check did not finish"))?
}

/// Verifies `terminal_id` belongs to `thread_id` on this host and returns the service and record.
#[allow(clippy::result_large_err)]
pub(crate) async fn validate_peer_terminal_owner_info(
    host: &dyn WsHost,
    thread_id: &ThreadId,
    terminal_id: &str,
) -> Result<(Arc<TerminalService>, TerminalInfo), CommandError> {
    let _card = host
        .store()
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "no such thread"))?;
    let service = host.terminals().ok_or_else(|| {
        command_error(
            Reason::NotAvailable,
            "terminals are not available in this host",
        )
    })?;
    let info = service
        .record(terminal_id)
        .await
        .map_err(crate::terminal::ws::command_err)?;
    if info.thread_id != thread_id.as_str() {
        return Err(command_error(
            Reason::NotAllowed,
            "terminal does not belong to the specified thread",
        ));
    }
    Ok((service, info))
}

/// Verifies `terminal_id` belongs to `thread_id` on this host before any peer terminal action.
#[allow(clippy::result_large_err)]
pub(crate) async fn validate_peer_terminal_owner(
    host: &dyn WsHost,
    thread_id: &ThreadId,
    terminal_id: &str,
) -> Result<Arc<TerminalService>, CommandError> {
    let (service, _) = validate_peer_terminal_owner_info(host, thread_id, terminal_id).await?;
    Ok(service)
}
