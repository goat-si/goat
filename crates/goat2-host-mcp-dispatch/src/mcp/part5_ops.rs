//! Part 5 modular MCP operations (`worktree.status`, `worktree.handoff`, `worktree.restore`,
//! `project.clone`, `project.delete`, `thread.diff`, `queue.promote_to_steer`).
//!
//! Every handler is backed by real [`Host`] state, git/worktree machinery, project service,
//! checkpoint diffing, and queue/steer commands — zero stubs or placeholders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use goat2_contracts::{
    KeyedClientRequestId, ProjectId, RuntimeMode, ThreadCard, ThreadId, ThreadKind,
    limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS},
    project_args_digest,
    text::clamp_chars,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::core::commands::worktree_handoff::{git_read, invalid_params};
use crate::projects::ProjectKey;
use crate::worktree::git::Git as WorktreeGit;

const DEFAULT_MAX_PATCH_BYTES: usize = 65_536;
const MAX_UNTRACKED_INSPECT_BYTES: usize = 512 * 1024;
const MAX_DIFF_FILES: usize = 500;
const GIT_EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

// The typed arguments and validators (with `MAX_PATCH_BYTES_CAP`) live in goat2-host-ports.
pub use goat2_host_ports::mcp::part5_ops::*;
// The router half (`PART5_PATHS`, `validate`, `dispatch`) lives in goat2-host-mcp (PART_HOT Wave 2 W2-mcp).
// goat2-host re-exports it beside this half at `goat2_host::mcp::part5_ops` (PART_HOT Wave 2 W2-core).

mod worktree;
use worktree::{handle_worktree_handoff, handle_worktree_restore, handle_worktree_status};
mod project_clone;
use project_clone::handle_project_clone;
pub(crate) mod project_delete_approval;
use project_delete_approval::{
    caller_live_for_approval, ensure_delete_human_approval, ensure_project_delete_human_approval,
};
mod project_delete;
use project_delete::{
    check_project_delete_preconditions, handle_project_delete, lookup_project_delete_replay,
};
mod thread_diff;
use thread_diff::handle_thread_diff;

/// Per-key in-flight fence preventing concurrent approved `project.delete` calls from racing.
static PROJECT_DELETE_IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

struct ProjectDeleteGuard {
    key: String,
}

impl ProjectDeleteGuard {
    fn acquire(key: &str) -> Result<Self, Box<SurfaceError>> {
        let set = PROJECT_DELETE_IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
        let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.insert(key.to_owned()) {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Conflict,
                "in_progress",
                "A project.delete call with this clientRequestId is already in progress.",
                true,
            )));
        }
        Ok(Self {
            key: key.to_owned(),
        })
    }
}

impl Drop for ProjectDeleteGuard {
    fn drop(&mut self) {
        if let Some(set) = PROJECT_DELETE_IN_FLIGHT.get() {
            set.lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.key);
        }
    }
}

/// Resolve `path` to its canonical real path by canonicalizing its nearest existing ancestor
/// (using `symlink_metadata` so broken symlinks are caught and rejected instead of skipped)
/// and re-attaching any non-existent trailing path components.
fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf, String> {
    let mut probe = path;
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match std::fs::symlink_metadata(probe) {
            Ok(_) => {
                let mut resolved = std::fs::canonicalize(probe).map_err(|err| {
                    format!("path '{}' could not be resolved: {err}", probe.display())
                })?;
                for seg in tail.into_iter().rev() {
                    if seg == ".." || seg == "." {
                        return Err("path must not contain traversal segments".to_owned());
                    }
                    resolved.push(seg);
                }
                return Ok(resolved);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = probe.file_name() else {
                    return Err(format!(
                        "path '{}' has no existing ancestor",
                        path.display()
                    ));
                };
                tail.push(name.to_os_string());
                let Some(parent) = probe.parent() else {
                    return Err(format!(
                        "path '{}' has no existing ancestor",
                        path.display()
                    ));
                };
                probe = parent;
            }
            Err(err) => {
                return Err(format!(
                    "failed to inspect path '{}': {err}",
                    probe.display()
                ));
            }
        }
    }
}

/// Validate `raw` and verify that it resolves strictly inside `projects_root` (preventing `..`
/// traversal, symlink escapes through any existing ancestor, or targeting `projects_root` itself).
pub fn resolve_contained_target_dir(
    projects_root: &Path,
    raw: &str,
) -> Result<PathBuf, Box<SurfaceError>> {
    let parsed = validate_target_dir(raw).map_err(|msg| {
        Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_params",
            msg,
            false,
        ))
    })?;
    let canonical_root = canonicalize_with_nonexistent_tail(projects_root).map_err(|msg| {
        Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "target_dir_outside_projects_root",
            format!("Unable to resolve host projects root: {msg}"),
            false,
        ))
    })?;
    let canonical_target = canonicalize_with_nonexistent_tail(&parsed).map_err(|msg| {
        Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "target_dir_outside_projects_root",
            format!("targetDir could not be resolved safely: {msg}"),
            false,
        ))
    })?;
    if !canonical_target.starts_with(&canonical_root) || canonical_target == canonical_root {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "target_dir_outside_projects_root",
            format!(
                "targetDir must resolve strictly inside the host projects root '{}'.",
                canonical_root.display()
            ),
            false,
        )));
    }
    Ok(canonical_target)
}

/// Pre-key authorization and pre-flight precondition checks for Part 5 paths.
///
/// Called by `mcp::Service::call` BEFORE reserving `clientRequestId` so unauthorized or
/// precondition-refused calls never burn a caller's idempotency key.
pub(crate) async fn authorize_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<(), SurfaceError> {
    match path {
        "thread.delete_finished" => super::thread_cleanup::authorize(host, caller).map_err(|e| *e),
        "thread.delete" => {
            let decoded: ThreadDeleteArgs = serde_json::from_value(args.clone()).map_err(|e| {
                SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    e.to_string(),
                    false,
                )
            })?;
            if !decoded.confirm {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "confirm must be true",
                    false,
                ));
            }
            authorize_thread_delete_caller(host, caller).map_err(|e| *e)?;
            // Missing targets must reach the keyed replay before ownership is checked again.
            if host.store().card(&decoded.thread_id).is_some() {
                authorize_thread_delete(host, caller, &decoded.thread_id).map_err(|e| *e)?;
            }
            Ok(())
        }
        "project.clone" => {
            let decoded: ProjectCloneArgs = serde_json::from_value(args.clone()).map_err(|e| {
                SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    e.to_string(),
                    false,
                )
            })?;
            require_bot_caller(caller, "bots_only", "Only bots can clone projects.")
                .map_err(|e| *e)?;
            require_full_access(host, caller, "Project cloning").map_err(|e| *e)?;
            let projects = host.forge_state().projects().as_ref().map_err(|reason| {
                SurfaceError::new(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                    false,
                )
            })?;
            if let Some(raw) = decoded.target_dir.as_deref() {
                let root = projects.named_projects_root();
                let raw_owned = raw.to_owned();
                tokio::task::spawn_blocking(move || {
                    resolve_contained_target_dir(&root, &raw_owned)
                })
                .await
                .map_err(|err| {
                    SurfaceError::new(ErrorCode::Internal, "internal", err.to_string(), false)
                })?
                .map_err(|e| *e)?;
            }
            Ok(())
        }
        "project.delete" => {
            let decoded: ProjectDeleteArgs = serde_json::from_value(args.clone()).map_err(|e| {
                SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    e.to_string(),
                    false,
                )
            })?;
            require_bot_caller(caller, "bots_only", "Only bots can delete projects.")
                .map_err(|e| *e)?;
            require_full_access(host, caller, "Project deletion").map_err(|e| *e)?;
            if !decoded.confirm {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "confirm must be true to delete a project",
                    false,
                ));
            }
            let projects = host.forge_state().projects().as_ref().map_err(|reason| {
                SurfaceError::new(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                    false,
                )
            })?;
            // If this `(caller, "project.delete", clientRequestId)` already has a durable record
            // (completed replay or mismatch from this start or before a host restart), let
            // `handle_project_delete` answer it directly instead of failing `project_not_found`.
            if lookup_project_delete_replay(host, caller, projects, &decoded)
                .await
                .is_some()
            {
                return Ok(());
            }
            check_project_delete_preconditions(
                host,
                projects,
                &decoded.project_id,
                decoded.force.unwrap_or(false),
            )
            .map_err(|e| *e)?;
            Ok(())
        }
        "worktree.handoff" => {
            let decoded: WorktreeHandoffArgs =
                serde_json::from_value(args.clone()).map_err(|e| {
                    SurfaceError::new(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    )
                })?;
            require_full_access(host, caller, "Worktree handoff").map_err(|e| *e)?;
            let card =
                resolve_thread_target(host, caller, decoded.thread_id.as_ref()).map_err(|e| *e)?;
            let workspace_root = card
                .workspace
                .as_ref()
                .map(|w| w.root.clone())
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| card.engine.cwd.clone());
            let git = WorktreeGit::default();
            let Some(toplevel) = git_read(
                &git,
                Path::new(&workspace_root),
                &["rev-parse", "--show-toplevel"],
            )
            .await
            else {
                return Err(SurfaceError::new(
                    ErrorCode::FailedPrecondition,
                    "not_a_git_repo",
                    "Thread workspace is not a git repository.",
                    false,
                ));
            };
            if let Some(branch) = decoded.branch.as_deref() {
                let trimmed = branch.trim();
                let repo_root = PathBuf::from(toplevel.trim());
                if git_read(&git, &repo_root, &["check-ref-format", "--branch", trimmed])
                    .await
                    .is_none()
                {
                    return Err(SurfaceError::new(
                        ErrorCode::InvalidRequest,
                        "invalid_branch",
                        format!("Invalid git branch name '{trimmed}'."),
                        false,
                    ));
                }
            }
            Ok(())
        }
        "queue.promote_to_steer" => {
            let decoded: QueuePromoteToSteerArgs =
                serde_json::from_value(args.clone()).map_err(|e| {
                    SurfaceError::new(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    )
                })?;
            require_not_approval_required(host, caller, "Promoting a queued run to steer")
                .map_err(|e| *e)?;
            // A thread on another machine (threadId required) is checked there (queue_with_host).
            let on =
                crate::mcp::remote_dispatch::resolve_target_host(host, decoded.host.as_deref());
            match on {
                Ok(Some(_)) if decoded.thread_id.is_some() => Ok(()),
                Ok(None) => resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                    .map(|_| ())
                    .map_err(|e| *e),
                Err(SurfaceResult::Error { error }) => Err(error),
                _ => Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "threadId is required for a queue on another machine",
                    false,
                )),
            }
        }
        "worktree.restore" => {
            let decoded: WorktreeRestoreArgs =
                serde_json::from_value(args.clone()).map_err(|e| {
                    SurfaceError::new(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    )
                })?;
            require_full_access(host, caller, "Worktree restore").map_err(|e| *e)?;
            resolve_thread_target(host, caller, decoded.thread_id.as_ref()).map_err(|e| *e)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Real host-backed execution for all 6 Part 5 MCP paths.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    match path {
        "worktree.status" => Some(handle_worktree_status(host, caller, args).await),
        "worktree.handoff" => Some(handle_worktree_handoff(host, caller, args).await),
        "worktree.restore" => Some(handle_worktree_restore(host, caller, args).await),
        "project.clone" => Some(handle_project_clone(host, caller, args).await),
        "project.delete" => Some(handle_project_delete(host, caller, args).await),
        "thread.delete" => Some(handle_thread_delete(host, caller, args).await),
        "thread.delete_finished" => Some(super::thread_cleanup::mcp(host, caller, args).await),
        "thread.diff" => Some(handle_thread_diff(host, caller, args).await),
        "queue.promote_to_steer" => Some(handle_queue_promote_to_steer(host, caller, args).await),
        _ => None,
    }
}

fn authorize_thread_delete_caller(host: &Host, caller: &Caller) -> Result<(), Box<SurfaceError>> {
    let denied = || {
        Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_your_child",
            "Only a bot may delete its own local worker or launched thread.",
            false,
        ))
    };
    if goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some()
        || crate::auth::active_remote_mcp().is_some()
    {
        return Err(denied());
    }
    let owner = host.store().card(&caller.thread_id).ok_or_else(denied)?;
    if caller.kind != ThreadKind::Bot || owner.kind != ThreadKind::Bot {
        return Err(denied());
    }
    Ok(())
}

fn authorize_thread_delete(
    host: &Host,
    caller: &Caller,
    thread: &ThreadId,
) -> Result<(), Box<SurfaceError>> {
    authorize_thread_delete_caller(host, caller)?;
    let denied = || {
        Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_your_child",
            "Only a bot may delete its own local worker or launched thread.",
            false,
        ))
    };
    if thread == &caller.thread_id {
        return Err(denied());
    }
    let target = resolve_thread_target(host, caller, Some(thread))?;
    let worker = target.kind == ThreadKind::Worker
        && target
            .parent
            .as_ref()
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
    let launch = host
        .remote_dispatch()
        .is_local_launch_of(&caller.thread_id, thread)
        || target.launched_by.as_ref().is_some_and(|launch| {
            launch.environment_id.is_none()
                && launch.thread_id.as_str() == caller.thread_id.as_str()
        });
    if target.kind == ThreadKind::Bot || !(worker || launch) {
        return Err(denied());
    }
    Ok(())
}

async fn handle_thread_delete(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ThreadDeleteArgs = match serde_json::from_value(args) {
        Ok(args) => args,
        Err(e) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                e.to_string(),
                false,
            );
        }
    };
    if !args.confirm {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "confirm must be true",
            false,
        );
    }
    if let Err(e) = authorize_thread_delete(host, caller, &args.thread_id) {
        return SurfaceResult::Error { error: *e };
    }
    let cell = super::code_run::current_active_code_cell();
    let mut scope = format!(
        "thread.delete:{}",
        json!([args.client_request_id, args.thread_id])
    );
    if let Some(ctx) = cell {
        scope.push_str(&format!(
            ":codecell:{}:{}:{}",
            ctx.lineage_id, ctx.step_index, ctx.fingerprint
        ));
    }
    let title = host
        .store()
        .card(&args.thread_id)
        .map(|card| card.title.to_string())
        .unwrap_or_default();
    let summary = clamp_chars(
        &format!(
            "Delete thread '{}' ({})?",
            clamp_chars(&title, 100),
            args.thread_id
        ),
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let reason = clamp_chars(
        &format!(
            "Approve this exact deletion of thread '{}' ({}) via thread.delete (clientRequestId '{}').",
            clamp_chars(&title, 100),
            args.thread_id,
            args.client_request_id
        ),
        REQUEST_CONTEXT_MAX_CHARS,
    );
    if let Err(result) = ensure_delete_human_approval(
        host,
        caller,
        scope,
        summary,
        reason,
        "A person must approve this thread deletion.".into(),
        "thread.delete",
    )
    .await
    {
        return result;
    }
    let _fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    if !caller_live_for_approval(host, caller) {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "The calling run has ended.",
            false,
        );
    }
    if let Err(e) = authorize_thread_delete(host, caller, &args.thread_id) {
        return SurfaceResult::Error { error: *e };
    }
    match host
        .delete_idle_thread_maybe_receipt(&args.thread_id, Default::default())
        .await
    {
        Ok(_) => SurfaceResult::ok(json!({"deleted": true, "threadId": args.thread_id})),
        Err(e) => SurfaceResult::err(e.code.code(), e.code.as_str(), e.message, false),
    }
}

// ------------------------------------------------------------------ Shared Helpers

fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    format!(
        "mcp_{}",
        crate::util::stable_id(&[caller.thread_id.as_str(), path, id])
    )
}

fn derived_project_id(tool: &str, key: &str) -> ProjectId {
    let digest = Sha256::digest(format!("{tool}\0{key}").as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    ProjectId::new(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn make_project_key<T: Serialize>(
    key_str: &str,
    payload: &T,
) -> Result<ProjectKey, Box<SurfaceResult>> {
    let client_request_id: KeyedClientRequestId =
        serde_json::from_value(Value::String(key_str.to_owned()))
            .map_err(|e| Box::new(invalid_params(e.to_string())))?;
    let args_digest =
        project_args_digest(payload).map_err(|e| Box::new(invalid_params(e.to_string())))?;
    Ok(ProjectKey {
        client_request_id,
        args_digest,
    })
}

/// Resolve and authorize `opt_tid` (defaults to caller's thread).
/// Allows self, direct child, or locally launched thread.
fn resolve_thread_target(
    host: &Host,
    caller: &Caller,
    opt_tid: Option<&ThreadId>,
) -> Result<ThreadCard, Box<SurfaceError>> {
    let tid = opt_tid.unwrap_or(&caller.thread_id);
    let Some(card) = host.store().card(tid) else {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            format!("Thread '{tid}' was not found."),
            false,
        )));
    };
    let is_self = tid == &caller.thread_id;
    let is_child = card
        .parent
        .as_ref()
        .is_some_and(|parent| parent.thread_id == caller.thread_id);
    let is_local_launch = host
        .remote_dispatch()
        .is_local_launch_of(&caller.thread_id, tid)
        || card.launched_by.as_ref().is_some_and(|l| {
            l.environment_id.is_none() && l.thread_id.as_str() == caller.thread_id.as_str()
        });
    if !is_self && !is_child && !is_local_launch {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_your_child",
            "A thread may only act on itself, its children, or threads it launched.",
            false,
        )));
    }
    Ok(card)
}

fn require_bot_caller(
    caller: &Caller,
    reason: &str,
    message: &str,
) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            reason,
            message,
            false,
        )))
    }
}

fn require_full_access(
    host: &Host,
    caller: &Caller,
    action: &str,
) -> Result<(), Box<SurfaceError>> {
    let card = host.store().card(&caller.thread_id).ok_or_else(|| {
        Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "Calling thread not found.",
            false,
        ))
    })?;
    if !matches!(card.engine.runtime_mode, RuntimeMode::FullAccess) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            format!("{action} requires full-access runtime mode."),
            false,
        )));
    }
    Ok(())
}

fn require_not_approval_required(
    host: &Host,
    caller: &Caller,
    action: &str,
) -> Result<(), Box<SurfaceError>> {
    let card = host.store().card(&caller.thread_id).ok_or_else(|| {
        Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "Calling thread not found.",
            false,
        ))
    })?;
    if matches!(
        card.engine.runtime_mode,
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_)
    ) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            format!("{action} is not allowed in approval-required runtime mode."),
            false,
        )));
    }
    Ok(())
}

async fn fence_for_target_actor(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, Box<SurfaceResult>> {
    let guard = host.fence(caller).await?;
    // Never hold the caller's own fence while awaiting the caller's own actor (avoids ABBA deadlock).
    if target == &caller.thread_id {
        drop(guard);
        Ok(None)
    } else {
        Ok(Some(guard))
    }
}

fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    Some(probe.to_path_buf())
}

fn count_status_entries(stdout: &str) -> u64 {
    let records: Vec<&str> = stdout.split('\0').filter(|r| !r.is_empty()).collect();
    let mut count = 0;
    let mut i = 0;
    while i < records.len() {
        count += 1;
        let b = records[i].as_bytes();
        if matches!(b.first(), Some(b'R' | b'C')) || matches!(b.get(1), Some(b'R' | b'C')) {
            i += 1;
        }
        i += 1;
    }
    count
}

// ------------------------------------------------------------------ 6. queue.promote_to_steer

async fn handle_queue_promote_to_steer(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Err(err) = require_not_approval_required(host, caller, "Promoting a queued run to steer")
    {
        return (*err).into();
    }
    let path = "queue.promote_to_steer";
    if let Some(remote) =
        crate::mcp::extra_dispatch::queue_with_host(host, caller, path, &args).await
    {
        return remote;
    }
    let args: QueuePromoteToSteerArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(refused) = crate::core::scope_ceiling::refuse_wider_thread(host, caller, &card) {
        return refused.into();
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let call = goat2_host_ports::remote_symmetry::RemoteQueueCall::PromoteToSteer(args);
    crate::core::queue_ops::queue_effect(host, &card, call, &|k| mcp_command_key(caller, path, k))
        .await
}

#[cfg(test)]
mod tests;
