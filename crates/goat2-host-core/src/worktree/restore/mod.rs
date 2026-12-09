//! Host worktree status and restore (`Command::GetThreadWorkspaceStatus`,
//! `Command::RestoreThreadWorkspace`; Part 5 S7c / P5-W Slice A4).
//!
//! Lifted from GOAT v1 at `916b5ccc1b2`:
//! - `apps/server/src/orchestration-v2/goat/ThreadWorkspaceService.ts` (`load`, `status`,
//!   `restoreInPlace`, `startFresh`, `replace`),
//! - `apps/server/src/orchestration-v2/goat/restoreThreadWorkspace.ts` (`verifyInterruptedRestore`,
//!   `archiveIncomplete`, `restoreMissing`),
//! - `apps/server/src/orchestration-v2/goat/RecreateWorktree.ts` (`recreateMissingWorktree`),
//! - `apps/server/src/orchestration-v2/goat/restoreSnapshot.ts` (`applySnapshotToWorktree`,
//!   `verifyWorktreeRegistration`, `verifyRestoredWorktree`),
//! - `apps/server/src/orchestration-v2/goat/restorePending.ts` (`RestorePending`),
//! - `apps/server/src/orchestration-v2/goat/setAsideFolder.ts` (`SetAsideFolder`).
//!
//! GOAT 2 addition: interrupted rename-to-trash recovery (`worktree/removal.rs` moves worktrees to
//! `<data dir>/trash/worktrees/<name>-<stamp>-<id>` before removing git's admin entry). When a
//! removal stopped before forgetting the admin entry and a trash entry still unambiguously matches
//! both the worktree's admin entry and branch, restore moves it back atomically before falling
//! back to 30-day snapshot or branch recreation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::storage_cleanup::{
    ThreadWorkspaceRestoreResult, ThreadWorkspaceState, ThreadWorkspaceStatus,
    WorkspaceRestoreMode, WorkspaceRestoredFrom, WorkspaceSetupScript, WorkspaceStartedFrom,
};
use goat2_contracts::{
    ProjectScript, ThreadCard, ThreadEnvMode, ThreadId, ThreadStatus, ThreadWorkspace,
    WorktreePreparation,
};

use super::create::{CreateWorktreeInput, create_worktree, primary_remote, release_worktree};
use super::directory::{managed_worktrees_directories, normalize};
use super::git::{Git, QUICK_TIMEOUT};
use super::setup_script::{ProjectScriptSpec, default_shell, resolve_project_setup_with_source};
use super::snapshot::now_ms;
use super::wiring::workspace_changed;

mod fresh;
mod in_place;

use super::restore_core::*;
pub use super::restore_core::{
    RestoreError, RestoreErrorKind, restore_notice, verify_restore_setup_script,
};
use fresh::{spawn_async_setup, start_fresh};
use in_place::restore_in_place;

struct LoadedThread {
    card: ThreadCard,
    project_root: PathBuf,
    raw_worktree_path: String,
    worktree_path: PathBuf,
    branch: String,
    project_scripts: Vec<ProjectScript>,
}

fn managed_roots(host: &crate::core::Host) -> Vec<PathBuf> {
    let default_dir = host.inner.opts.data_dir.join("worktrees");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    managed_worktrees_directories("", &[], &default_dir, home.as_deref())
}

fn is_fenced(host: &crate::core::Host, thread_id: &ThreadId) -> bool {
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .get(thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
}

pub(crate) fn card_is_busy(host: &crate::core::Host, card: &ThreadCard) -> bool {
    let preparing = card.workspace.as_ref().is_some_and(|w| {
        matches!(
            w.preparation,
            Some(WorktreePreparation::Preparing | WorktreePreparation::Unknown(_))
        )
    });
    if card.active_run_id.is_some()
        || card.open_asks > 0
        || card.open_resends.unwrap_or(0) > 0
        || preparing
        || matches!(
            card.status,
            ThreadStatus::Queued
                | ThreadStatus::Running
                | ThreadStatus::NeedsYou
                | ThreadStatus::Unknown(_)
        )
    {
        return true;
    }
    if host
        .inner
        .store
        .fold(&card.id)
        .is_some_and(|fold| fold.active_run_id.is_some())
    {
        return true;
    }
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .get(&card.id)
        .is_some_and(|rt| {
            rt.busy || rt.active_run.is_some() || rt.start_gate.is_some() || rt.live_subagents > 0
        })
}

/// Ask an existing thread actor to stop its warm idle engine session before restoring or rebinding
/// the thread's worktree. If the actor is not idle (running, pending start, open session request,
/// or live subagent), refuses with `Busy` (passing).
async fn stop_idle_session(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<(), RestoreError> {
    host.stop_idle_session_for_workspace(thread_id)
        .await
        .map_err(|()| {
            RestoreError::passing(
                RestoreErrorKind::Busy,
                "The thread is running or has an active session. Try again when it is idle.",
            )
        })
}

fn load_thread(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<LoadedThread, RestoreError> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ThreadNotFound,
            "thread not found",
        ));
    };
    let Some(workspace) = card.workspace.as_ref() else {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            "This thread does not use a worktree.",
        ));
    };
    let (Some(raw_wt), Some(branch)) = (
        workspace.worktree_path.as_deref().filter(|s| !s.is_empty()),
        workspace.branch.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            "This thread does not use a worktree.",
        ));
    };
    if !is_valid_abs_path(raw_wt) {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            "This thread's worktree path is not valid.",
        ));
    }
    let (project_root, project_scripts) = if let Some(pid) = &card.project_id {
        let Ok(projects) = host.inner.forge.projects() else {
            return Err(RestoreError::passing(
                RestoreErrorKind::ProjectUnavailable,
                "The thread's project is no longer available.",
            ));
        };
        let Some(project) = projects.get(pid, false) else {
            return Err(RestoreError::passing(
                RestoreErrorKind::ProjectUnavailable,
                "The thread's project is no longer available.",
            ));
        };
        (
            PathBuf::from(project.workspace_root.as_str()),
            project.scripts,
        )
    } else if let Ok(projects) = host.inner.forge.projects()
        && let Ok(Some(project)) = projects.get_by_workspace_root(&workspace.root, false)
    {
        (
            PathBuf::from(project.workspace_root.as_str()),
            project.scripts,
        )
    } else if is_valid_abs_path(&workspace.root) {
        (PathBuf::from(&workspace.root), Vec::new())
    } else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ProjectUnavailable,
            "The thread's project is no longer available.",
        ));
    };
    let raw_worktree_path = raw_wt.to_string();
    let worktree_path = normalize(Path::new(&raw_worktree_path));
    let branch = branch.to_string();
    Ok(LoadedThread {
        card,
        project_root,
        raw_worktree_path,
        worktree_path,
        branch,
        project_scripts,
    })
}

// ---------------------------------------------------------------------------
// Public host API: GetThreadWorkspaceStatus & RestoreThreadWorkspace
// ---------------------------------------------------------------------------

/// `Command::GetThreadWorkspaceStatus` (v1 `ThreadWorkspaceService.status`).
pub async fn get_thread_workspace_status(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> ThreadWorkspaceStatus {
    let none = || ThreadWorkspaceStatus {
        thread_id: thread_id.clone(),
        state: ThreadWorkspaceState::None,
        worktree_path: None,
        branch: None,
        snapshot: None,
        setup_incomplete: None,
        recreatable: None,
    };
    let Ok(loaded) = load_thread(host, thread_id) else {
        return none();
    };
    let Ok(wire_path) = cleanup_path(&loaded.worktree_path) else {
        return none();
    };
    let Ok(wire_branch) = cleanup_text(loaded.branch.clone()) else {
        return none();
    };
    let git = Git::default();
    let data_dir = host.inner.opts.data_dir.clone();

    if is_present(&git, &data_dir, &loaded.worktree_path, &loaded.project_root).await {
        return ThreadWorkspaceStatus {
            thread_id: thread_id.clone(),
            state: ThreadWorkspaceState::Present,
            worktree_path: Some(wire_path),
            branch: Some(wire_branch),
            snapshot: None,
            setup_incomplete: None,
            recreatable: None,
        };
    }

    if let Ok(Some(interrupted)) = read_pending_strict(
        &git,
        &data_dir,
        &loaded.worktree_path,
        Some(&loaded.project_root),
    )
    .await
        && loaded.worktree_path.join(".git").exists()
        && verify_interrupted_restore(
            &git,
            &loaded.project_root,
            &loaded.worktree_path,
            &loaded.branch,
            &interrupted,
        )
        .await
        .is_ok()
    {
        return ThreadWorkspaceStatus {
            thread_id: thread_id.clone(),
            state: ThreadWorkspaceState::Present,
            worktree_path: Some(wire_path),
            branch: Some(wire_branch),
            snapshot: None,
            setup_incomplete: Some(true),
            recreatable: None,
        };
    }

    let snapshot = host
        .inner
        .forge
        .worktree_snapshots()
        .latest_for_thread(&git, thread_id.as_str())
        .await
        .and_then(|row| wire_snapshot(&row));
    let roots = managed_roots(host);
    let recreatable = is_recreatable_worktree_path(&loaded.raw_worktree_path, &roots);
    ThreadWorkspaceStatus {
        thread_id: thread_id.clone(),
        state: if snapshot.is_some() {
            ThreadWorkspaceState::Cleaned
        } else {
            ThreadWorkspaceState::Missing
        },
        worktree_path: Some(wire_path),
        branch: Some(wire_branch),
        snapshot,
        setup_incomplete: None,
        recreatable: Some(recreatable),
    }
}

/// A missing worktree cannot be canonicalized; validate the project root that restore will use.
pub(crate) async fn validate_peer_restore_workspace(
    host: &crate::core::Host,
    card: &goat2_contracts::ThreadCard,
) -> Result<PathBuf, goat2_contracts::CommandError> {
    let loaded = load_thread(host, &card.id).map_err(|error| {
        use goat2_contracts::AgentSurfaceErrorCode as Code;
        let code = match error.kind {
            RestoreErrorKind::ThreadNotFound | RestoreErrorKind::ProjectUnavailable => {
                Code::NotFound
            }
            RestoreErrorKind::NotAWorktreeThread | RestoreErrorKind::RestartRequired => {
                Code::FailedPrecondition
            }
            RestoreErrorKind::Busy | RestoreErrorKind::SnapshotConflict => Code::Conflict,
            RestoreErrorKind::GitFailed
            | RestoreErrorKind::SetupFailed
            | RestoreErrorKind::VerifyFailed => Code::Internal,
            RestoreErrorKind::Unavailable => Code::Unavailable,
        };
        goat2_contracts::CommandError {
            code,
            reason: error.wire_reason().to_owned(),
            message: error.message,
            retryable: false,
            details: None,
        }
    })?;
    if loaded.card.workspace != card.workspace
        || loaded.card.project_id != card.project_id
        || loaded.card.resolved_cwd() != card.resolved_cwd()
    {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Thread workspace changed during peer authorization",
        ));
    }
    let root = PathBuf::from(&card.workspace.as_ref().expect("loaded workspace").root);
    let project = loaded.project_root;
    let approved_project = project.clone();
    let canonical = goat2_host_worktree::fs_gate::probe(root.clone(), move || {
        let root = std::fs::canonicalize(root)?;
        let project = std::fs::canonicalize(project)?;
        Ok::<_, std::io::Error>((root, project))
    })
    .await
    .map_err(goat2_host_ports::ws::remote_panel::validate::fs_gate_error)?
    .map_err(|_| {
        crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Cannot verify the thread's project workspace",
        )
    })?;
    if canonical.0 != canonical.1 {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "Project root is outside the thread workspace",
        ));
    }
    let cwd = canonical
        .0
        .to_str()
        .ok_or_else(|| {
            crate::api::command_error(crate::api::Reason::NotAllowed, "Invalid workspace path")
        })?
        .to_owned();
    let ws = goat2_host_ports::ws::remote_panel::validate::ValidatedWorkspace {
        canonical_root: canonical.0,
        canonical_cwd: cwd,
    };
    crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await?;
    Ok(approved_project)
}

/// `Command::RestoreThreadWorkspace` (v1 `ThreadWorkspaceService.restore`).
pub async fn restore_thread_workspace(
    host: &crate::core::Host,
    thread_id: &ThreadId,
    mode: WorkspaceRestoreMode,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    if host.is_shutting_down() {
        return Err(RestoreError::passing(
            RestoreErrorKind::Unavailable,
            "host is shutting down",
        ));
    }
    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    match mode {
        WorkspaceRestoreMode::Restore => restore_in_place(host, thread_id, false).await,
        WorkspaceRestoreMode::Fresh => start_fresh(host, thread_id).await,
    }
}

/// The thread's own start found its worktree folder missing: restore it in place before the
/// engine starts there (GOAT 1 `prepareTurnWorkspace.ts:27-86` -> `restoreThreadWorkspace.ts:176-215`
/// @ 916b5ccc1b2, called from `ProviderTurnStartService.ts:532-583` before every local turn start).
/// The same restore a person's Restore runs (snapshot, else the thread's branch, else its pushed
/// copy, else the project base), at the recorded path, only inside the managed worktrees folder.
/// The thread's actor calls it with the start waiting, so the person-only busy checks (queued
/// inputs, an open resend) do not apply and the actor stops its own session; it also refuses a
/// symlinked path and a folder that holds other files.
pub(crate) async fn restore_missing_for_start(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    if host.is_shutting_down() {
        return Err(RestoreError::passing(
            RestoreErrorKind::Unavailable,
            "host is shutting down",
        ));
    }
    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    restore_in_place(host, thread_id, true).await
}
