//! Part 5 modular MCP operations (`worktree.status`, `worktree.handoff`, `project.clone`,
//! `project.delete`, `thread.diff`, `queue.promote_to_steer`).
//!
//! Every handler is backed by real [`Host`] state, git/worktree machinery, project service,
//! checkpoint diffing, and queue/steer commands — zero stubs or placeholders.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::{
    InputId, KeyedClientRequestId, ProjectCloneInput, ProjectId, ProjectText, RuntimeMode,
    ThreadCard, ThreadId, ThreadStatus, WorkspaceStrategy, WorktreePreparation,
    project_args_digest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{Caller, Command, ErrorCode, SurfaceError, SurfaceResult, WsHost};
use crate::checkpoint::{
    capture::is_work_tree,
    diff::{
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, CHECKPOINT_DIFF_TRUNCATED_MARKER, DiffFormat,
        capped_patch, checkpoint_ref, diff_checkpoints, parse_raw_numstat,
    },
    git::{Git as CheckpointGit, Overflow},
};
use crate::core::Host;
use crate::projects::{
    ProjectCreate, ProjectKey,
    clone::{CloneOptions, clone_repository},
    frames::{HostThreads, project_error},
    infer_project_title_from_path,
};
use crate::worktree::{
    directory::{is_managed_worktree_path, managed_worktrees_directories},
    git::{Git as WorktreeGit, GitOptions},
    prepare::{PrepareExtras, PrepareRequest, prepare},
    setup_script::default_shell,
    space::disk_space,
    wiring::workspace_changed,
};

const DEFAULT_MAX_PATCH_BYTES: usize = 65_536;
const MAX_PATCH_BYTES_CAP: usize = 262_144;
const MAX_UNTRACKED_INSPECT_BYTES: usize = 512 * 1024;
const GIT_EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// All canonical Part 5 MCP paths owned by this module.
pub const PART5_PATHS: &[&str] = &[
    "worktree.status",
    "worktree.handoff",
    "project.clone",
    "project.delete",
    "thread.diff",
    "queue.promote_to_steer",
];

/// Whether `path` belongs to the Part 5 modular ops surface.
pub(super) fn is_part5_path(path: &str) -> bool {
    PART5_PATHS.contains(&path)
}

// ------------------------------------------------------------------ Typed Arguments

/// `worktree.status` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeStatusArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
}

/// `worktree.handoff` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeHandoffArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub start_from_origin: Option<bool>,
    pub client_request_id: String,
}

/// `project.clone` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCloneArgs {
    pub repository: String,
    #[serde(default)]
    pub target_dir: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub client_request_id: String,
}

/// `project.delete` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectDeleteArgs {
    pub project_id: ProjectId,
    pub confirm: bool,
    pub client_request_id: String,
}

/// `thread.diff` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadDiffArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub from_checkpoint: Option<u32>,
    #[serde(default)]
    pub to_checkpoint: Option<u32>,
    #[serde(default)]
    pub include_patch: Option<bool>,
    #[serde(default)]
    pub max_patch_bytes: Option<u32>,
}

/// `queue.promote_to_steer` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuePromoteToSteerArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    pub queued_run_id: InputId,
    pub client_request_id: String,
}

// ------------------------------------------------------------------ Validation & URL Safety

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedRepository {
    pub clone_url: String,
    pub repo_name: String,
}

fn valid_request_key(id: &str) -> bool {
    !id.trim().is_empty() && id.encode_utf16().count() <= 256
}

fn valid_nonblank_id(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control) && s.encode_utf16().count() <= 256
}

fn valid_git_ref_input(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('-')
        && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        && trimmed.encode_utf16().count() <= 256
}

/// Strictly validate and normalize a repository URL or `owner/repo` shorthand for `project.clone`.
///
/// Rejects:
/// - empty/blank values, control characters, embedded whitespace
/// - leading `-` (git option injection such as `--upload-pack=...`)
/// - git remote helper prefixes (`ext::`, `fd::`, `git::`, or any `::`)
/// - `file://` and any scheme other than `https`, `http`, or `ssh`
/// - relative filesystem paths or `..` traversal segments
pub fn validate_and_normalize_repository(raw: &str) -> Result<NormalizedRepository, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err("repository must not be empty".to_owned());
    }
    if raw.chars().any(char::is_control) {
        return Err("repository must not contain control characters".to_owned());
    }
    let s = raw.trim();
    if s.chars().any(char::is_whitespace) {
        return Err("repository must not contain whitespace".to_owned());
    }
    if s.starts_with('-') {
        return Err("repository must not start with '-'".to_owned());
    }
    if s.contains("::") {
        return Err("git remote helper syntax ('::') is not allowed".to_owned());
    }

    if let Some((scheme, rest)) = s.split_once("://") {
        let scheme_lower = scheme.to_ascii_lowercase();
        if !matches!(scheme_lower.as_str(), "https" | "http" | "ssh") {
            return Err(format!(
                "unsupported repository scheme '{scheme}': only https, http, and ssh are allowed"
            ));
        }
        // Reject raw dot/traversal segments before `url::Url::parse` normalizes them away.
        let raw_path_and_more = rest.split_once('/').map(|(_, p)| p).unwrap_or("");
        let raw_path = raw_path_and_more.split(['?', '#']).next().unwrap_or("");
        if raw_path.contains('\\')
            || raw_path.split('/').any(|seg| {
                let lower = seg.to_ascii_lowercase();
                matches!(
                    lower.as_str(),
                    "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e."
                )
            })
        {
            return Err("repository URL must not contain path traversal segments".to_owned());
        }
        let parsed = url::Url::parse(s).map_err(|err| format!("invalid repository URL: {err}"))?;
        if parsed.host_str().is_none_or(str::is_empty) {
            return Err("repository URL must include a host".to_owned());
        }
        let segments: Vec<&str> = parsed
            .path_segments()
            .map(|iter| iter.filter(|seg| !seg.is_empty()).collect())
            .unwrap_or_default();
        if segments.is_empty() {
            return Err("repository URL must include a repository path".to_owned());
        }
        if segments.iter().any(|seg| *seg == "." || *seg == "..") {
            return Err("repository URL must not contain path traversal segments".to_owned());
        }
        let last = segments.last().copied().unwrap_or("repo");
        let repo_name = last.strip_suffix(".git").unwrap_or(last);
        if repo_name.is_empty() || repo_name == "." || repo_name == ".." {
            return Err("repository URL has an invalid repository name".to_owned());
        }
        return Ok(NormalizedRepository {
            clone_url: s.to_owned(),
            repo_name: repo_name.to_owned(),
        });
    }

    // Reject file:/path or other colon schemes without //
    if s.to_ascii_lowercase().starts_with("file:") {
        return Err("file: URLs are not allowed".to_owned());
    }

    // SCP-like SSH form: git@host:owner/repo(.git)?
    if let Some((left, right)) = s.split_once(':') {
        if s.starts_with('/') || s.starts_with('~') || s.starts_with('.') || s.contains('\\') {
            return Err("local filesystem paths are not allowed as repository".to_owned());
        }
        let Some((user, host)) = left.split_once('@') else {
            return Err(
                "invalid repository format; expected URL, git@host:owner/repo, or owner/repo"
                    .to_owned(),
            );
        };
        let valid_ident = |part: &str| {
            !part.is_empty()
                && !part.starts_with('-')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        if !valid_ident(user) || !valid_ident(host) || host.contains("..") {
            return Err("invalid SSH user or host in repository".to_owned());
        }
        if right.is_empty()
            || right.starts_with('/')
            || right.starts_with('-')
            || right.contains('\\')
        {
            return Err("invalid SSH repository path".to_owned());
        }
        let segments: Vec<&str> = right.split('/').collect();
        if segments.len() < 2
            || segments.iter().any(|seg| {
                seg.is_empty()
                    || *seg == "."
                    || *seg == ".."
                    || seg.starts_with('-')
                    || !seg
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            })
        {
            return Err("invalid SSH repository path segments".to_owned());
        }
        let last = segments.last().copied().unwrap_or("repo");
        let repo_name = last.strip_suffix(".git").unwrap_or(last);
        if repo_name.is_empty() || repo_name == "." || repo_name == ".." {
            return Err("invalid repository name".to_owned());
        }
        return Ok(NormalizedRepository {
            clone_url: s.to_owned(),
            repo_name: repo_name.to_owned(),
        });
    }

    // Strict owner/repo shorthand -> https://github.com/<owner>/<repo>.git
    if s.starts_with('/') || s.starts_with('~') || s.contains('\\') {
        return Err("local filesystem paths are not allowed as repository".to_owned());
    }
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() != 2 {
        return Err(
            "repository must be an https/http/ssh URL, git@host:owner/repo, or owner/repo shorthand"
                .to_owned(),
        );
    }
    let (owner, repo_raw) = (parts[0], parts[1]);
    let valid_slug = |seg: &str| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && !seg.starts_with('-')
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    if !valid_slug(owner) || !valid_slug(repo_raw) {
        return Err("owner/repo shorthand contains invalid characters or traversal".to_owned());
    }
    let repo_clean = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    if !valid_slug(repo_clean) {
        return Err("repository name is invalid".to_owned());
    }
    Ok(NormalizedRepository {
        clone_url: format!("https://github.com/{owner}/{repo_clean}.git"),
        repo_name: repo_clean.to_owned(),
    })
}

/// Strictly validate an optional `targetDir`: must be an absolute path without `..` or control chars.
pub fn validate_target_dir(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err("targetDir must not be empty".to_owned());
    }
    if raw.chars().any(char::is_control) {
        return Err("targetDir must not contain control characters".to_owned());
    }
    let trimmed = raw.trim();
    if trimmed.starts_with('-') {
        return Err("targetDir must not start with '-'".to_owned());
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err("targetDir must be an absolute path".to_owned());
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err("targetDir must not contain '..' traversal components".to_owned());
        }
    }
    Ok(path.to_path_buf())
}

/// Pre-key validation run by `mcp::Service::call` before reserving any idempotency key.
pub(super) fn validate(path: &str, args: &Value) -> Result<(), String> {
    match path {
        "worktree.status" => {
            let decoded: WorktreeStatusArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            Ok(())
        }
        "worktree.handoff" => {
            let decoded: WorktreeHandoffArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            if decoded
                .branch
                .as_deref()
                .is_some_and(|b| !valid_git_ref_input(b))
            {
                return Err("branch must be a valid non-empty git branch name".to_owned());
            }
            if decoded
                .base_ref
                .as_deref()
                .is_some_and(|r| !valid_git_ref_input(r))
            {
                return Err("baseRef must be a valid non-empty git ref".to_owned());
            }
            Ok(())
        }
        "project.clone" => {
            let decoded: ProjectCloneArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            validate_and_normalize_repository(&decoded.repository)?;
            if let Some(target_dir) = decoded.target_dir.as_deref() {
                validate_target_dir(target_dir)?;
            }
            if decoded
                .title
                .as_deref()
                .is_some_and(|t| t.trim().is_empty() || t.chars().any(char::is_control))
            {
                return Err(
                    "title must be a non-empty string without control characters".to_owned(),
                );
            }
            Ok(())
        }
        "project.delete" => {
            let decoded: ProjectDeleteArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if !valid_nonblank_id(decoded.project_id.as_str()) {
                return Err("projectId is required".to_owned());
            }
            if !decoded.confirm {
                return Err("confirm must be true to delete a project".to_owned());
            }
            Ok(())
        }
        "thread.diff" => {
            let decoded: ThreadDiffArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            if decoded.to_checkpoint.is_some() && decoded.from_checkpoint.is_none() {
                return Err("fromCheckpoint is required when toCheckpoint is set".to_owned());
            }
            if let (Some(from), Some(to)) = (decoded.from_checkpoint, decoded.to_checkpoint)
                && from > to
            {
                return Err("fromCheckpoint must not exceed toCheckpoint".to_owned());
            }
            if decoded
                .max_patch_bytes
                .is_some_and(|n| n == 0 || (n as usize) > MAX_PATCH_BYTES_CAP)
            {
                return Err(format!(
                    "maxPatchBytes must be between 1 and {MAX_PATCH_BYTES_CAP}"
                ));
            }
            Ok(())
        }
        "queue.promote_to_steer" => {
            let decoded: QueuePromoteToSteerArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            if !valid_nonblank_id(decoded.queued_run_id.as_str()) {
                return Err("queuedRunId is required".to_owned());
            }
            Ok(())
        }
        _ => Err(format!("Unknown Part 5 path: {path}")),
    }
}

/// Dispatch from `mcp::Service` into `McpHost::dispatch_part5`.
pub(super) async fn dispatch(
    service: &super::Service,
    caller: &Caller,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    if let Err(message) = validate(path, &args) {
        return super::invalid(e, message);
    }
    match service.host.dispatch_part5(caller, path, args).await {
        Some(result) => result,
        None => SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            format!("{path} is not supported on this host"),
            false,
        ),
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
        "project.clone" => Some(handle_project_clone(host, caller, args).await),
        "project.delete" => Some(handle_project_delete(host, caller, args).await),
        "thread.diff" => Some(handle_thread_diff(host, caller, args).await),
        "queue.promote_to_steer" => Some(handle_queue_promote_to_steer(host, caller, args).await),
        _ => None,
    }
}

// ------------------------------------------------------------------ Shared Helpers

fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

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

async fn git_read(git: &WorktreeGit, cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git
        .run(
            "part5.git",
            cwd,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if out.success() && !out.stdout_truncated {
        Some(out.stdout)
    } else {
        None
    }
}

// ------------------------------------------------------------------ 1. worktree.status

async fn handle_worktree_status(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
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
    let home = std::env::var_os("HOME").map(PathBuf::from);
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

async fn handle_worktree_handoff(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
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
    if card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .is_some_and(|p| !p.trim().is_empty())
    {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "already_bound",
            "Thread is already bound to a worktree.",
            false,
        );
    }

    // Check caller run liveness before git I/O, then release across git worktree creation.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let workspace_root = card
        .workspace
        .as_ref()
        .map(|w| w.root.clone())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| card.engine.cwd.clone());
    let root_path = PathBuf::from(&workspace_root);
    let git = WorktreeGit::default();

    let Some(toplevel) = git_read(&git, &root_path, &["rev-parse", "--show-toplevel"]).await else {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_a_git_repo",
            "Thread workspace is not a git repository.",
            false,
        );
    };
    let repo_root = PathBuf::from(toplevel.trim());

    if let Some(branch) = args.branch.as_deref() {
        let trimmed = branch.trim();
        let valid = git_read(&git, &repo_root, &["check-ref-format", "--branch", trimmed])
            .await
            .is_some();
        if !valid {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_branch",
                format!("Invalid git branch name '{trimmed}'."),
                false,
            );
        }
    }

    let base_ref = match args.base_ref.as_deref().map(str::trim) {
        Some(explicit) => {
            let verify_arg = format!("{explicit}^{{commit}}");
            if git_read(
                &git,
                &repo_root,
                &["rev-parse", "--verify", "--end-of-options", &verify_arg],
            )
            .await
            .is_none()
            {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "invalid_base_ref",
                    format!("Base ref '{explicit}' could not be resolved to a commit."),
                    false,
                );
            }
            explicit.to_owned()
        }
        None => match git_read(
            &git,
            &repo_root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
        )
        .await
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        {
            Some(current) => current,
            None => {
                if git_read(&git, &repo_root, &["rev-parse", "--verify", "HEAD"])
                    .await
                    .is_none()
                {
                    return SurfaceResult::err(
                        ErrorCode::FailedPrecondition,
                        "empty_repository",
                        "Repository has no commits yet; create an initial commit before handing off to a worktree.",
                        false,
                    );
                }
                "HEAD".to_owned()
            }
        },
    };

    let start_from_origin = args.start_from_origin.unwrap_or(false);
    let mut strategy_json = json!({
        "type": "worktree",
        "baseRef": base_ref,
        "startFromOrigin": start_from_origin,
    });
    if let Some(branch) = args.branch.as_deref().map(str::trim) {
        strategy_json["branch"] = json!(branch);
    }
    let strategy: WorkspaceStrategy = match serde_json::from_value(strategy_json) {
        Ok(s) => s,
        Err(err) => return invalid_params(format!("invalid worktree strategy: {err}")),
    };

    let project_title = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_owned());
    let req = PrepareRequest {
        project_title,
        project_root: repo_root.clone(),
        strategy,
        default_dir: host.options().data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: std::env::var_os("HOME").map(PathBuf::from),
        shell: default_shell(),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };

    let prepared = match prepare(&git, &req).await {
        Ok(p) => p,
        Err(failure) => {
            use goat2_contracts::PreparationFailureReason as R;
            let (code, reason) = match failure.reason {
                R::DiskSpace => (ErrorCode::ResourceExhausted, "disk_space"),
                R::BranchConflict => (ErrorCode::Conflict, "branch_conflict"),
                R::InvalidInput => (ErrorCode::InvalidRequest, "invalid_params"),
                _ => (ErrorCode::FailedPrecondition, "worktree_prepare_failed"),
            };
            return SurfaceResult::err(code, reason, failure.error, false);
        }
    };

    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };

    // Re-check binding under fence so two distinct keys cannot double-bind one thread.
    if host
        .store()
        .card(&card.id)
        .and_then(|c| c.workspace)
        .and_then(|w| w.worktree_path)
        .is_some_and(|p| !p.trim().is_empty())
    {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "already_bound",
            "Thread is already bound to a worktree.",
            false,
        );
    }

    if let Err(err) = host.append(
        &card.id,
        vec![workspace_changed(prepared.workspace.clone())],
    ) {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "store_write_failed",
            format!("Created worktree but failed to bind thread workspace: {err}"),
            false,
        );
    }

    let worktree_path = prepared
        .workspace
        .worktree_path
        .clone()
        .unwrap_or_else(|| prepared.workspace.root.clone());

    SurfaceResult::ok(json!({
        "threadId": card.id,
        "workspaceRoot": prepared.workspace.root,
        "worktreePath": worktree_path,
        "branch": prepared.workspace.branch,
        "baseRef": prepared.workspace.base_ref,
        "managed": prepared.workspace.managed,
        "bound": true,
    }))
}

// ------------------------------------------------------------------ 3. project.clone

fn default_clone_destination(projects_root: &Path, repo_name: &str) -> PathBuf {
    let sanitized: String = repo_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let folder_name = if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "repo".to_owned()
    } else {
        sanitized
    };
    let candidate = projects_root.join(&folder_name);
    if !candidate.exists() {
        return candidate;
    }
    let suffix = crate::util::new_id("clone");
    projects_root.join(format!("{folder_name}-{suffix}"))
}

async fn handle_project_clone(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ProjectCloneArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let normalized = match validate_and_normalize_repository(&args.repository) {
        Ok(n) => n,
        Err(msg) => return invalid_params(msg),
    };
    let projects = match &host.inner.projects {
        Ok(p) => p.clone(),
        Err(reason) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "projects_unavailable",
                format!("Projects service unavailable: {reason}"),
                false,
            );
        }
    };
    let target_dir = match args.target_dir.as_deref() {
        Some(raw) => match validate_target_dir(raw) {
            Ok(p) => p,
            Err(msg) => return invalid_params(msg),
        },
        None => default_clone_destination(&projects.named_projects_root(), &normalized.repo_name),
    };

    // Check caller run liveness before starting git clone, then drop across network/disk I/O.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let clone_input: ProjectCloneInput = match serde_json::from_value(json!({
        "remoteUrl": normalized.clone_url,
        "destinationPath": target_dir.to_string_lossy(),
    })) {
        Ok(v) => v,
        Err(err) => return invalid_params(format!("invalid clone input: {err}")),
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let cloned =
        match clone_repository(&clone_input, home.as_deref(), CloneOptions::default()).await {
            Ok(res) => res,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "clone_failed",
                    err.detail,
                    false,
                );
            }
        };

    // Re-check run liveness before registering the project.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let raw_title = args
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| infer_project_title_from_path(cloned.cwd.as_str()));
    let title = match ProjectText::parse(&raw_title) {
        Ok(t) => t,
        Err(_) => return invalid_params("derived project title is empty"),
    };

    let key_str = mcp_command_key(caller, "project.clone", &args.client_request_id);
    let project_id = derived_project_id("project.clone", &key_str);
    let project_key = match make_project_key(
        &key_str,
        &json!({
            "repository": normalized.clone_url,
            "workspaceRoot": cloned.cwd.as_str(),
            "title": title.as_str(),
        }),
    ) {
        Ok(k) => k,
        Err(res) => return *res,
    };

    let workspace_root_str = cloned.cwd.as_str().to_owned();
    let created = tokio::task::spawn_blocking(move || {
        projects.create(ProjectCreate {
            project_id,
            title,
            workspace_root: workspace_root_str,
            create_workspace_root_if_missing: false,
            scripts: None,
            key: Some(project_key),
        })
    })
    .await;

    match created {
        Ok(Ok(project)) => SurfaceResult::ok(json!({
            "project": project,
            "workspaceRoot": project.workspace_root,
            "remoteUrl": cloned.remote_url,
        })),
        Ok(Err(err)) => {
            let cmd_err = project_error(err);
            SurfaceError {
                code: cmd_err.code,
                reason: cmd_err.reason,
                message: cmd_err.message,
                retryable: cmd_err.retryable,
                details: cmd_err.details,
            }
            .into()
        }
        Err(err) => SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false),
    }
}

// ------------------------------------------------------------------ 4. project.delete

async fn handle_project_delete(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ProjectDeleteArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !args.confirm {
        return invalid_params("confirm must be true to delete a project");
    }
    if let Err(err) = require_full_access(host, caller, "Project deletion") {
        return (*err).into();
    }
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let projects = match &host.inner.projects {
        Ok(p) => p.clone(),
        Err(reason) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "projects_unavailable",
                format!("Projects service unavailable: {reason}"),
                false,
            );
        }
    };

    if projects.get(&args.project_id, false).is_none() {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "project_not_found",
            format!("Project '{}' was not found.", args.project_id),
            false,
        );
    }

    let mut active_threads: Vec<String> = host
        .store()
        .cards()
        .into_iter()
        .filter(|card| card.project_id.as_ref() == Some(&args.project_id))
        .filter(|card| {
            let runtime_active = host
                .runtime_of(&card.id)
                .is_some_and(|rt| rt.active_run.is_some());
            let preparing = card.workspace.as_ref().is_some_and(|w| {
                matches!(
                    w.preparation,
                    Some(WorktreePreparation::Preparing | WorktreePreparation::Unknown(_))
                )
            });
            card.active_run_id.is_some()
                || runtime_active
                || matches!(
                    card.status,
                    ThreadStatus::Running
                        | ThreadStatus::Queued
                        | ThreadStatus::NeedsYou
                        | ThreadStatus::Unknown(_)
                )
                || preparing
                || card.open_asks > 0
                || card.open_resends.unwrap_or(0) > 0
        })
        .map(|card| card.id.to_string())
        .collect();
    active_threads.sort();
    if !active_threads.is_empty() {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "project_has_active_runs",
            format!(
                "Cannot delete project '{}': active thread(s) are still running: {}.",
                args.project_id,
                active_threads.join(", ")
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": args.project_id,
            "activeThreadIds": active_threads,
        }));
        return error.into();
    }

    let key_str = mcp_command_key(caller, "project.delete", &args.client_request_id);
    let project_key = match make_project_key(
        &key_str,
        &json!({
            "projectId": args.project_id,
            "confirm": args.confirm,
        }),
    ) {
        Ok(k) => k,
        Err(res) => return *res,
    };

    let project_id = args.project_id.clone();
    let threads = HostThreads::new(host.clone());
    // Soft-deletes the project record (and removes idle thread records); never deletes files on disk.
    let deleted = tokio::task::spawn_blocking(move || {
        projects.delete(&project_id, true, Some(&project_key), &threads)
    })
    .await;

    match deleted {
        Ok(Ok(project)) => SurfaceResult::ok(json!({
            "deleted": true,
            "projectId": project.id,
            "deletedAt": project.deleted_at,
            "workspaceRoot": project.workspace_root,
            "filesPreservedOnDisk": true,
        })),
        Ok(Err(err)) => {
            let cmd_err = project_error(err);
            SurfaceError {
                code: cmd_err.code,
                reason: cmd_err.reason,
                message: cmd_err.message,
                retryable: cmd_err.retryable,
                details: cmd_err.details,
            }
            .into()
        }
        Err(err) => SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false),
    }
}

// ------------------------------------------------------------------ 5. thread.diff

fn map_diff_status(change_type: Option<&str>) -> &'static str {
    match change_type {
        Some("new") => "added",
        Some("deleted") => "deleted",
        Some("rename-pure" | "rename-changed") => "renamed",
        _ => "modified",
    }
}

fn truncate_patch_utf8(mut bytes: Vec<u8>, max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(&bytes).into_owned(), false);
    }
    let keep = max_bytes.saturating_sub(CHECKPOINT_DIFF_TRUNCATED_MARKER.len());
    bytes.truncate(keep);
    let mut text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let mut buf = e.into_bytes();
            if std::str::from_utf8(&buf[valid..]).is_err() && buf.len() - valid < 4 {
                buf.truncate(valid);
            }
            String::from_utf8_lossy(&buf).into_owned()
        }
    };
    text.push_str(CHECKPOINT_DIFF_TRUNCATED_MARKER);
    (text, true)
}

fn inspect_untracked_file(cwd: &Path, rel: &str) -> (u64, Option<String>) {
    let full = cwd.join(rel);
    let Ok(meta) = std::fs::metadata(&full) else {
        return (0, None);
    };
    if !meta.is_file() || meta.len() as usize > MAX_UNTRACKED_INSPECT_BYTES {
        return (0, None);
    }
    let Ok(bytes) = std::fs::read(&full) else {
        return (0, None);
    };
    if bytes.contains(&0) {
        return (0, None);
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return (0, None);
    };
    let lines: Vec<&str> = text.lines().collect();
    let additions = lines.len() as u64;
    let mut patch =
        format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n");
    if !lines.is_empty() {
        patch.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
        for line in lines {
            patch.push('+');
            patch.push_str(line);
            patch.push('\n');
        }
    }
    (additions, Some(patch))
}

async fn handle_thread_diff(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ThreadDiffArgs = match serde_json::from_value(args) {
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
        .and_then(|w| w.worktree_path.clone())
        .filter(|p| !p.trim().is_empty())
        .or_else(|| {
            card.workspace
                .as_ref()
                .map(|w| w.root.clone())
                .filter(|p| !p.trim().is_empty())
        })
        .unwrap_or_else(|| card.engine.cwd.clone());
    let cwd = PathBuf::from(&workspace_root);

    if !cwd.exists() || !is_work_tree(&cwd).await {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_a_git_repo",
            "Thread workspace is not a git repository.",
            false,
        );
    }

    let include_patch = args.include_patch.unwrap_or(true);
    let max_patch_bytes = args
        .max_patch_bytes
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_MAX_PATCH_BYTES)
        .clamp(1, MAX_PATCH_BYTES_CAP);

    if let Some(from_turn) = args.from_checkpoint {
        let from_ref = checkpoint_ref(card.id.as_str(), from_turn);
        let to_ref = match args.to_checkpoint {
            Some(to_turn) => checkpoint_ref(card.id.as_str(), to_turn),
            None => "HEAD".to_owned(),
        };
        let (raw_bytes, _) = match diff_checkpoints(
            &cwd,
            &from_ref,
            &to_ref,
            false,
            DiffFormat::RawNumstat,
            CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
            None,
        )
        .await
        {
            Ok(out) => out,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "checkpoint_diff_failed",
                    err.to_string(),
                    false,
                );
            }
        };
        let stats = parse_raw_numstat(&raw_bytes);
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let files: Vec<Value> = stats
            .iter()
            .map(|f| {
                total_additions = total_additions.saturating_add(u64::from(f.additions));
                total_deletions = total_deletions.saturating_add(u64::from(f.deletions));
                json!({
                    "path": f.path,
                    "status": map_diff_status(f.change_type.as_deref()),
                    "additions": f.additions,
                    "deletions": f.deletions,
                })
            })
            .collect();

        let (patch, truncated) = if include_patch {
            match capped_patch(&cwd, &from_ref, &to_ref, false, &[None], max_patch_bytes).await {
                Ok((p, t)) => (Some(p), t),
                Err(err) => {
                    return SurfaceResult::err(
                        ErrorCode::FailedPrecondition,
                        "checkpoint_diff_failed",
                        err.to_string(),
                        false,
                    );
                }
            }
        } else {
            (None, false)
        };

        return SurfaceResult::ok(json!({
            "threadId": card.id,
            "workspaceRoot": workspace_root,
            "mode": "checkpoint_range",
            "files": files,
            "totalAdditions": total_additions,
            "totalDeletions": total_deletions,
            "patch": patch,
            "truncated": truncated,
        }));
    }

    // Working-tree mode: tracked changes vs HEAD (or empty tree on unborn HEAD) + untracked files.
    let head_exists = CheckpointGit::new(&cwd, ["rev-parse", "--verify", "HEAD"])
        .allow_nonzero()
        .run()
        .await
        .is_ok_and(|out| out.code == 0);
    let base_ref = if head_exists {
        "HEAD"
    } else {
        GIT_EMPTY_TREE_SHA
    };

    let raw_out = match CheckpointGit::new(
        &cwd,
        [
            "-c",
            "diff.relative=false",
            "-c",
            "diff.suppressBlankEmpty=false",
            "diff",
            "--raw",
            "--numstat",
            "-z",
            "--no-abbrev",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base_ref,
        ],
    )
    .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, Overflow::Error)
    .allow_nonzero()
    .run()
    .await
    {
        Ok(out) if out.code == 0 => out,
        Ok(out) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "diff_failed",
                out.stderr.trim().to_owned(),
                false,
            );
        }
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "diff_failed",
                err.to_string(),
                false,
            );
        }
    };

    let stats = parse_raw_numstat(&raw_out.stdout);
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut files: Vec<Value> = Vec::new();
    let mut total_additions = 0u64;
    let mut total_deletions = 0u64;
    for f in stats {
        seen_paths.insert(f.path.clone());
        total_additions = total_additions.saturating_add(u64::from(f.additions));
        total_deletions = total_deletions.saturating_add(u64::from(f.deletions));
        files.push(json!({
            "path": f.path,
            "status": map_diff_status(f.change_type.as_deref()),
            "additions": f.additions,
            "deletions": f.deletions,
        }));
    }

    let untracked_paths: Vec<String> =
        CheckpointGit::new(&cwd, ["ls-files", "--others", "--exclude-standard", "-z"])
            .allow_nonzero()
            .run()
            .await
            .ok()
            .filter(|out| out.code == 0)
            .map(|out| {
                out.stdout
                    .split(|b| *b == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .filter(|p| !seen_paths.contains(p))
                    .collect()
            })
            .unwrap_or_default();

    let mut untracked_patches: Vec<String> = Vec::new();
    for rel in untracked_paths {
        let (additions, patch_snippet) = inspect_untracked_file(&cwd, &rel);
        total_additions = total_additions.saturating_add(additions);
        files.push(json!({
            "path": rel,
            "status": "untracked",
            "additions": additions,
            "deletions": 0,
        }));
        if include_patch && let Some(snippet) = patch_snippet {
            untracked_patches.push(snippet);
        }
    }

    let (patch, truncated) = if include_patch {
        let patch_out = match CheckpointGit::new(
            &cwd,
            [
                "-c",
                "diff.relative=false",
                "-c",
                "diff.suppressBlankEmpty=false",
                "diff",
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--submodule=short",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                base_ref,
            ],
        )
        .max_output(max_patch_bytes.saturating_add(1), Overflow::Truncate)
        .allow_nonzero()
        .run()
        .await
        {
            Ok(out) if out.code == 0 => out,
            Ok(out) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "diff_failed",
                    out.stderr.trim().to_owned(),
                    false,
                );
            }
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "diff_failed",
                    err.to_string(),
                    false,
                );
            }
        };

        let mut combined = patch_out.stdout;
        if !patch_out.truncated {
            for snippet in untracked_patches {
                if combined.len() > max_patch_bytes {
                    break;
                }
                combined.extend_from_slice(snippet.as_bytes());
            }
        }
        let (text, was_truncated) = truncate_patch_utf8(combined, max_patch_bytes);
        (Some(text), patch_out.truncated || was_truncated)
    } else {
        (None, false)
    };

    SurfaceResult::ok(json!({
        "threadId": card.id,
        "workspaceRoot": workspace_root,
        "mode": "working_tree",
        "files": files,
        "totalAdditions": total_additions,
        "totalDeletions": total_deletions,
        "patch": patch,
        "truncated": truncated,
    }))
}

// ------------------------------------------------------------------ 6. queue.promote_to_steer

async fn handle_queue_promote_to_steer(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueuePromoteToSteerArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };

    let fold_before = host.store().fold(&card.id).unwrap_or_default();
    let exists_pending = fold_before.queued_inputs.iter().any(|q| {
        q.input_id == args.queued_run_id && !fold_before.active_run_input_ids.contains(&q.input_id)
    });
    if !exists_pending {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!(
                "Queued run '{}' was not found on thread '{}'.",
                args.queued_run_id, card.id
            ),
            false,
        );
    }

    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };

    let client_request_id =
        mcp_command_key(caller, "queue.promote_to_steer", &args.client_request_id);
    let reply = WsHost::command(
        host,
        Command::PromoteToSteer {
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id.clone(),
            input_id: args.queued_run_id.clone(),
        },
    )
    .await;

    if let Err(err) = reply {
        return command_surface(Err(err));
    }

    let fold_after = host.store().fold(&card.id).unwrap_or_default();
    let remaining_queued = fold_after
        .queued_inputs
        .iter()
        .filter(|q| !fold_after.active_run_input_ids.contains(&q.input_id))
        .count();

    SurfaceResult::ok(json!({
        "promoted": true,
        "threadId": card.id,
        "queuedRunId": args.queued_run_id,
        "mode": "steer",
        "remainingQueued": remaining_queued,
    }))
}
