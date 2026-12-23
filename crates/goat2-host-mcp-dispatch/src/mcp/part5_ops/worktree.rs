//! `worktree.status`, `worktree.handoff` and `worktree.restore` MCP operations.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::api::{Caller, Command, ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;
use crate::core::commands::worktree_handoff::{bind_worktree, git_read, invalid_params};
use crate::worktree::wiring::WorkspaceChangeGuard;
use crate::worktree::{
    directory::{is_managed_worktree_path, managed_worktrees_directories},
    git::Git as WorktreeGit,
    space::disk_space,
};

use goat2_host_ports::mcp::part5_ops::*;

use super::{
    command_surface, count_status_entries, mcp_command_key, nearest_existing_ancestor,
    require_full_access, resolve_thread_target,
};

// ------------------------------------------------------------------ 1. worktree.status

pub(super) async fn handle_worktree_status(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: WorktreeStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };

    let workspace_root = card
        .workspace
        .as_ref()
        .map(|w| w.root.clone())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| card.engine.cwd.clone());
    let worktree_path = card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.clone())
        .filter(|p| !p.trim().is_empty());
    let bound = worktree_path.is_some();

    let default_dir = host.options().data_dir.join("worktrees");
    let home = goat2_engine_api::home::home_dir();
    let managed_roots = managed_worktrees_directories("", &[], &default_dir, home.as_deref());
    let managed = match &worktree_path {
        Some(wt) => {
            card.workspace.as_ref().is_some_and(|w| w.managed)
                || is_managed_worktree_path(Path::new(wt), &managed_roots)
        }
        None => false,
    };

    let active_path_str = worktree_path.as_deref().unwrap_or(&workspace_root);
    let active_path = PathBuf::from(active_path_str);

    let git = WorktreeGit::default();
    let is_repo = active_path.exists()
        && git_read(&git, &active_path, &["rev-parse", "--is-inside-work-tree"])
            .await
            .is_some_and(|s| s.trim() == "true");

    let (branch, head_sha, dirty_count, ahead_count, behind_count) = if is_repo {
        let branch = git_read(
            &git,
            &active_path,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
        )
        .await
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
        let head_sha = git_read(&git, &active_path, &["rev-parse", "--verify", "HEAD"])
            .await
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let dirty_count = git_read(&git, &active_path, &["status", "--porcelain=v1", "-z"])
            .await
            .map(|s| count_status_entries(&s))
            .unwrap_or(0);
        let (ahead_count, behind_count) = match git_read(
            &git,
            &active_path,
            &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
        )
        .await
        {
            Some(line) => {
                let mut parts = line.split_whitespace();
                let behind = parts.next().and_then(|v| v.parse::<u64>().ok());
                let ahead = parts.next().and_then(|v| v.parse::<u64>().ok());
                (ahead, behind)
            }
            None => (None, None),
        };
        (branch, head_sha, dirty_count, ahead_count, behind_count)
    } else {
        (None, None, 0, None, None)
    };

    let disk = nearest_existing_ancestor(&active_path).and_then(|probe| {
        let space = disk_space(&probe)?;
        Some(json!({
            "availableBytes": space.available,
            "totalBytes": space.total,
            "path": probe.to_string_lossy(),
        }))
    });

    SurfaceResult::ok(json!({
        "threadId": card.id,
        "workspaceRoot": workspace_root,
        "worktreePath": worktree_path,
        "bound": bound,
        "managed": managed,
        "isRepo": is_repo,
        "branch": branch,
        "headSha": head_sha,
        "dirtyCount": dirty_count,
        "aheadCount": ahead_count,
        "behindCount": behind_count,
        "disk": disk,
    }))
}

// ------------------------------------------------------------------ 2. worktree.handoff

pub(super) async fn handle_worktree_handoff(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: WorktreeHandoffArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = require_full_access(host, caller, "Worktree handoff") {
        return (*err).into();
    }
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };

    let Some(_change) = WorkspaceChangeGuard::acquire(host, &card.id) else {
        return SurfaceResult::err(
            ErrorCode::Conflict,
            "handoff_in_progress",
            "A workspace change is in progress",
            true,
        );
    };
    let bound = match bind_worktree(
        host,
        Some(caller),
        &card.id,
        args.branch,
        args.base_ref,
        args.start_from_origin,
        None,
    )
    .await
    {
        Ok(bound) => bound,
        Err(error) => return *error,
    };
    SurfaceResult::ok(json!({
        "threadId": card.id,
        "workspaceRoot": bound.workspace.root,
        "worktreePath": bound.workspace.worktree_path,
        "branch": bound.workspace.branch,
        "baseRef": bound.workspace.base_ref,
        "managed": bound.workspace.managed,
        "bound": true,
        "sessionDetached": bound.session_detached,
        "sessionRestartOnNextTurn": true,
    }))
}

/// `worktree.restore` (P5-07): the person's Restore or Start fresh (`RestoreThreadWorkspace`, its
/// lease, busy and fence checks) for this thread or one it owns; the command receipt is keyed by the
/// caller's `clientRequestId`, so a retry replays the first outcome.
pub(super) async fn handle_worktree_restore(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: WorktreeRestoreArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = require_full_access(host, caller, "Worktree restore") {
        return (*err).into();
    }
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let mode = args
        .mode
        .unwrap_or(goat2_contracts::WorkspaceRestoreMode::Restore);
    let key = mcp_command_key(caller, "worktree.restore", &args.client_request_id);
    let command = Command::RestoreThreadWorkspace {
        machine: None,
        req_id: crate::util::new_id("mcp"),
        client_request_id: key,
        thread_id: card.id.clone(),
        mode,
    };
    match WsHost::command(host, command).await {
        Ok(value) => match value.thread_workspace_restore {
            Some(restored) => SurfaceResult::ok(restored),
            None => SurfaceResult::err(ErrorCode::Internal, "internal", "no restore result", false),
        },
        Err(err) => command_surface(Err(err)),
    }
}
