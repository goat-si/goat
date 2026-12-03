//! Part 5 modular MCP operations (`worktree.status`, `worktree.handoff`, `project.clone`,
//! `project.delete`, `thread.diff`, `queue.promote_to_steer`).
//!
//! Every handler is backed by real [`Host`] state, git/worktree machinery, project service,
//! checkpoint diffing, and queue/steer commands — zero stubs or placeholders.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, InputId, ItemId, KeyedClientRequestId, LogEvent, Project,
    ProjectCloneInput, ProjectId, ProjectReceiptToolKnown, ProjectText, ProviderRequestKind,
    RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RunId, RuntimeMode,
    ThreadCard, ThreadId, ThreadKind, ThreadStatus, TurnItem, TurnItemBody, TurnItemStatus,
    WorkspaceStrategy, WorktreePreparation,
    limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS},
    project_args_digest,
    text::clamp_chars,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{
    Caller, Command, ErrorCode, Handoff, NextCall, SurfaceError, SurfaceResult, WsHost,
};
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
    ProjectCreate, ProjectKey, ProjectThreads,
    clone::{
        Claim, CloneEffect, CloneOptions, ClonePathPolicy, StagedCloneResult,
        admit_clone_with_policy, execute_admitted_clone_staged, redact_url_credentials,
    },
    clone_cleanup::{StagedCloneHandle, clamp_leftover_notice_bytes, format_error_with_leftover},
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
const MAX_DIFF_FILES: usize = 500;
const GIT_EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Per-target-thread in-flight fence preventing concurrent `worktree.handoff` calls (e.g. parent
/// and child) from racing or double-binding the same thread.
static HANDOFF_IN_FLIGHT: OnceLock<Mutex<HashSet<ThreadId>>> = OnceLock::new();

struct HandoffGuard {
    thread_id: ThreadId,
}

impl HandoffGuard {
    fn acquire(thread_id: &ThreadId) -> Result<Self, Box<SurfaceError>> {
        let set = HANDOFF_IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
        let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.insert(thread_id.clone()) {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Conflict,
                "handoff_in_progress",
                format!("A worktree handoff is already in progress for thread '{thread_id}'."),
                true,
            )));
        }
        Ok(Self {
            thread_id: thread_id.clone(),
        })
    }
}

impl Drop for HandoffGuard {
    fn drop(&mut self) {
        if let Some(set) = HANDOFF_IN_FLIGHT.get() {
            set.lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.thread_id);
        }
    }
}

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
    #[serde(default)]
    pub force: Option<bool>,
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
/// - `http://`, `file://`, and any scheme other than `https` or `ssh`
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
        if !matches!(scheme_lower.as_str(), "https" | "ssh") {
            return Err(format!(
                "unsupported repository scheme '{scheme}': only https and ssh are allowed"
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
            "repository must be an https/ssh URL, git@host:owner/repo, or owner/repo shorthand"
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
            let projects = host.inner.projects.as_ref().map_err(|reason| {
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
            let projects = host.inner.projects.as_ref().map_err(|reason| {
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

async fn cleanup_created_worktree(
    git: &WorktreeGit,
    repo_root: &Path,
    wt_path: &str,
    branch: Option<&str>,
    created_branch: bool,
) {
    let _ = git
        .run(
            "part5.worktree_cleanup",
            repo_root,
            &["worktree", "remove", "--force", wt_path],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await;
    if Path::new(wt_path).exists() {
        let _ = tokio::fs::remove_dir_all(wt_path).await;
        let _ = git
            .run(
                "part5.worktree_prune",
                repo_root,
                &["worktree", "prune"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await;
    }
    if created_branch && let Some(branch_name) = branch.map(str::trim).filter(|b| !b.is_empty()) {
        let _ = git
            .run(
                "part5.branch_cleanup",
                repo_root,
                &["branch", "-D", "--", branch_name],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await;
    }
}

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

    // Acquire per-target-thread RAII fence BEFORE checking `already_bound` and BEFORE calling
    // `prepare(...)` so concurrent handoffs on the same thread (e.g. parent + child) cannot race
    // or double-bind.
    let _handoff_guard = match HandoffGuard::acquire(&card.id) {
        Ok(g) => g,
        Err(err) => return (*err).into(),
    };

    // Re-read card under the per-target-thread fence.
    let card = match host.store().card(&card.id) {
        Some(c) => c,
        None => {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("Thread '{}' was not found.", card.id),
                false,
            );
        }
    };
    if card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .is_some_and(|p| !p.trim().is_empty())
    {
        return SurfaceResult::err(
            ErrorCode::Conflict,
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

    let mut branch_existed_before = false;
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
        let ref_name = format!("refs/heads/{trimmed}");
        branch_existed_before = git_read(
            &git,
            &repo_root,
            &["show-ref", "--verify", "--quiet", &ref_name],
        )
        .await
        .is_some();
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
                    ErrorCode::InvalidRequest,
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

    let created_branch = !branch_existed_before;
    let prepared = match prepare(&git, &req).await {
        Ok(p) => p,
        Err(failure) => {
            if let Some(created) = &failure.created {
                cleanup_created_worktree(
                    &git,
                    &repo_root,
                    &created.path,
                    Some(&created.branch),
                    created_branch,
                )
                .await;
            }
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

    let worktree_path = prepared
        .workspace
        .worktree_path
        .clone()
        .unwrap_or_else(|| prepared.workspace.root.clone());
    let prepared_branch = prepared.workspace.branch.clone();

    let fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => {
            cleanup_created_worktree(
                &git,
                &repo_root,
                &worktree_path,
                prepared_branch.as_deref(),
                created_branch,
            )
            .await;
            return *e;
        }
    };

    // Re-check binding under both the target-thread handoff fence and the caller run fence.
    if host
        .store()
        .card(&card.id)
        .and_then(|c| c.workspace)
        .and_then(|w| w.worktree_path)
        .is_some_and(|p| !p.trim().is_empty())
    {
        drop(fenced);
        cleanup_created_worktree(
            &git,
            &repo_root,
            &worktree_path,
            prepared_branch.as_deref(),
            created_branch,
        )
        .await;
        return SurfaceResult::err(
            ErrorCode::Conflict,
            "already_bound",
            "Thread is already bound to a worktree.",
            false,
        );
    }

    if let Err(err) = host.append(
        &card.id,
        vec![workspace_changed(prepared.workspace.clone())],
    ) {
        drop(fenced);
        cleanup_created_worktree(
            &git,
            &repo_root,
            &worktree_path,
            prepared_branch.as_deref(),
            created_branch,
        )
        .await;
        return SurfaceResult::err(
            ErrorCode::Internal,
            "store_write_failed",
            format!("Created worktree but failed to bind thread workspace: {err}"),
            false,
        );
    }

    // Release caller run fence BEFORE asking the target actor to detach any idle session (avoids
    // ABBA deadlock when target == caller).
    drop(fenced);

    // If the target thread is currently idle, detach its old-checkout engine session immediately.
    // If a turn is running (e.g. caller handing off itself mid-turn), `Actor::finish_run_inner`
    // detaches the old session as soon as the turn completes and the next turn starts fresh in the
    // new worktree cwd.
    let session_detached = host.stop_idle_session_for_workspace(&card.id).await.is_ok();

    SurfaceResult::ok(json!({
        "threadId": card.id,
        "workspaceRoot": prepared.workspace.root,
        "worktreePath": worktree_path,
        "branch": prepared.workspace.branch,
        "baseRef": prepared.workspace.base_ref,
        "managed": prepared.workspace.managed,
        "bound": true,
        "sessionDetached": session_detached,
        "sessionRestartOnNextTurn": true,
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

async fn cleanup_staged_clone(
    staged: Option<StagedCloneHandle>,
    claim: Arc<Claim>,
    policy: ClonePathPolicy,
) -> Option<String> {
    let Some(handle) = staged else {
        drop(claim);
        return None;
    };
    if handle.is_published() {
        let redacted = redact_url_credentials(&handle.dest_display_path().display().to_string());
        drop(claim);
        return Some(format!("Cloned repository remains on disk at {redacted}."));
    }
    match tokio::task::spawn_blocking(move || {
        let _claim = claim;
        handle.discard(&policy)
    })
    .await
    {
        Ok(Ok(())) => None,
        Ok(Err(err)) => {
            let redacted =
                redact_url_credentials(err.leftover_notice.as_deref().unwrap_or(&err.detail));
            tracing::warn!(detail = %redacted, "Could not clean up aborted MCP clone staging directory");
            Some(redacted)
        }
        Err(_) => {
            tracing::warn!("Could not clean up aborted MCP clone staging directory");
            None
        }
    }
}

/// Attach a redacted cleanup leftover notice to an MCP error result, placing the leftover notice
/// first and clamping long notices so the identifying path tail survives outbound 256-byte error
/// compaction (`outbound::preserved_error`).
fn attach_cleanup_leftover(res: SurfaceResult, leftover: Option<String>) -> SurfaceResult {
    let Some(note) = leftover else {
        return res;
    };
    let compact_note = clamp_leftover_notice_bytes(&note, 220);
    match res {
        SurfaceResult::Error { error: mut err } => {
            let redacted_msg = redact_url_credentials(err.message.trim());
            let combined = if redacted_msg.is_empty() {
                compact_note
            } else if compact_note.is_empty() {
                redacted_msg
            } else {
                format!("{compact_note} {redacted_msg}")
            };
            err.message = format_error_with_leftover(
                &combined,
                "",
                goat2_contracts::PROJECT_CLONE_ERROR_MAX_LENGTH,
            );
            SurfaceResult::Error { error: err }
        }
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
async fn clone_and_register_destination(
    host: &Host,
    caller: &Caller,
    projects: Arc<crate::projects::Projects>,
    projects_root: &Path,
    remote_url: &str,
    target_dir: &Path,
    explicit_title: Option<&str>,
    client_request_id: &str,
    clone_opts: CloneOptions,
) -> SurfaceResult {
    // Check caller run liveness before starting git clone, then drop across network/disk I/O.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let clone_input: ProjectCloneInput = match serde_json::from_value(json!({
        "remoteUrl": remote_url,
        "destinationPath": target_dir.to_string_lossy(),
    })) {
        Ok(v) => v,
        Err(err) => return invalid_params(format!("invalid clone input: {err}")),
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let data_dir = host.options().data_dir.clone();
    let managed_worktrees =
        managed_worktrees_directories("", &[], &data_dir.join("worktrees"), home.as_deref());
    let policy = ClonePathPolicy::new(
        home,
        vec![projects_root.to_path_buf()],
        data_dir,
        projects_root.to_path_buf(),
        managed_worktrees,
    );
    let permit = match admit_clone_with_policy(&clone_input, policy.clone()) {
        Ok(permit) => permit,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "clone_failed",
                redact_url_credentials(&err.detail),
                false,
            );
        }
    };
    let StagedCloneResult {
        result: cloned,
        staged,
        claim,
    } = match execute_admitted_clone_staged(permit, clone_opts).await {
        Ok(res) => res,
        Err((err, staged, claim)) => {
            let leftover = if err.effect != CloneEffect::None {
                cleanup_staged_clone(staged, claim, policy).await
            } else {
                drop(claim);
                None
            };
            return attach_cleanup_leftover(
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "clone_failed",
                    redact_url_credentials(&err.detail),
                    false,
                ),
                leftover,
            );
        }
    };

    // Hold the run liveness fence across title validation, idempotency key derivation, atomic
    // publication, and project registration so the run cannot end in between.
    let fence_guard = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => {
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            return attach_cleanup_leftover(*e, leftover);
        }
    };

    let raw_title = explicit_title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| infer_project_title_from_path(cloned.cwd.as_str()));
    let title = match ProjectText::parse(&raw_title) {
        Ok(t) => t,
        Err(_) => {
            drop(fence_guard);
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            return attach_cleanup_leftover(
                invalid_params("derived project title is empty"),
                leftover,
            );
        }
    };

    let key_str = mcp_command_key(caller, "project.clone", client_request_id);
    let project_id = derived_project_id("project.clone", &key_str);
    let project_key = match make_project_key(
        &key_str,
        &json!({
            "repository": remote_url,
            "workspaceRoot": cloned.cwd.as_str(),
            "title": title.as_str(),
        }),
    ) {
        Ok(k) => k,
        Err(res) => {
            drop(fence_guard);
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            return attach_cleanup_leftover(*res, leftover);
        }
    };

    let workspace_root_str = cloned.cwd.as_str().to_owned();
    let publish_policy = policy.clone();
    let created = tokio::task::spawn_blocking(move || {
        let mut staged = staged;
        let fallback_path = PathBuf::from(&workspace_root_str);
        let res = projects.create_with_publish(
            ProjectCreate {
                project_id,
                title,
                workspace_root: workspace_root_str,
                create_workspace_root_if_missing: false,
                scripts: None,
                key: Some(project_key),
            },
            |expected_path| match expected_path {
                None => match staged.as_ref() {
                    Some(handle) => handle.verify_publish_path(&publish_policy),
                    None => Ok(fallback_path.clone()),
                },
                Some(expected) => match staged.as_mut() {
                    Some(handle) => handle.publish_at(&publish_policy, Some(expected)),
                    None => Ok(expected.to_path_buf()),
                },
            },
        );
        (res, staged, claim)
    })
    .await;
    drop(fence_guard);

    match created {
        Ok((Ok(Ok(project)), staged, claim)) => {
            // If an idempotency replay succeeded without publishing the fresh stage, discard the
            // unused private staging directory cleanly instead of leaking it on disk.
            if staged.as_ref().is_some_and(|h| !h.is_published()) {
                let _ = cleanup_staged_clone(staged, claim, policy).await;
            } else {
                drop(claim);
            }
            SurfaceResult::ok(json!({
                "project": project,
                "workspaceRoot": project.workspace_root,
                "remoteUrl": cloned.remote_url,
            }))
        }
        Ok((Err(publish_err), staged, claim)) => {
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            attach_cleanup_leftover(
                SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "clone_failed",
                    redact_url_credentials(&publish_err.detail),
                    false,
                ),
                leftover,
            )
        }
        Ok((Ok(Err(err)), staged, claim)) => {
            let leftover = cleanup_staged_clone(staged, claim, policy).await;
            let cmd_err = project_error(err);
            let res: SurfaceResult = SurfaceError {
                code: cmd_err.code,
                reason: cmd_err.reason,
                message: cmd_err.message,
                retryable: cmd_err.retryable,
                details: cmd_err.details,
            }
            .into();
            attach_cleanup_leftover(res, leftover)
        }
        Err(err) => SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false),
    }
}

async fn handle_project_clone(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ProjectCloneArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = require_bot_caller(caller, "bots_only", "Only bots can clone projects.") {
        return (*err).into();
    }
    if let Err(err) = require_full_access(host, caller, "Project cloning") {
        return (*err).into();
    }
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
    let projects_root = projects.named_projects_root();
    let root_for_resolve = projects_root.clone();
    let opt_target = args.target_dir.clone();
    let repo_name = normalized.repo_name.clone();
    let target_dir = match tokio::task::spawn_blocking(move || {
        let candidate = match opt_target {
            Some(raw) => raw,
            None => default_clone_destination(&root_for_resolve, &repo_name)
                .to_string_lossy()
                .into_owned(),
        };
        resolve_contained_target_dir(&root_for_resolve, &candidate)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err(err)) => return (*err).into(),
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false);
        }
    };

    clone_and_register_destination(
        host,
        caller,
        projects,
        &projects_root,
        &normalized.clone_url,
        &target_dir,
        args.title.as_deref(),
        &args.client_request_id,
        CloneOptions::default(),
    )
    .await
}

// ------------------------------------------------------------------ 4. project.delete

const PROJECT_DELETE_GRANT_PREFIX: &str = "grant_";

#[derive(Debug, Clone, PartialEq, Eq)]
enum DeleteApprovalStanding {
    Allowed,
    Declined,
    Pending(RequestId),
    Ask(RequestId),
}

fn project_delete_approval_scope(
    client_request_id: &str,
    project_id: &ProjectId,
    force: bool,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> String {
    let mut scope = format!("project.delete:{client_request_id}:{project_id}:force={force}");
    if let Some(ctx) = active_code_cell {
        scope.push_str(&format!(
            ":codecell:{}:{}:{}",
            ctx.lineage_id, ctx.step_index, ctx.fingerprint
        ));
    }
    scope
}

fn project_delete_request_id(thread: &ThreadId, run: &RunId, scope: &str) -> RequestId {
    RequestId::new(format!(
        "{PROJECT_DELETE_GRANT_PREFIX}{}",
        crate::util::stable_id(&[thread.as_str(), "grant", scope, run.as_str()])
    ))
}

fn grant_attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        let digits = rest.strip_prefix('_')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    }
}

fn grant_attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

fn delete_approval_standing_in(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    scope: &str,
) -> DeleteApprovalStanding {
    let base = project_delete_request_id(thread, run, scope);
    let mut open_ids: HashSet<RequestId> = HashSet::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut latest: Option<(u32, DeleteApprovalStanding)> = None;

    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && crate::grants::is_grant_request(&opened.request_id) =>
            {
                if resolved_ids.contains(&opened.request_id) {
                    continue;
                }
                if let Some(n) = grant_attempt_of(&base, &opened.request_id) {
                    open_ids.insert(opened.request_id.clone());
                    if latest.as_ref().is_none_or(|(m, _)| n > *m) {
                        latest = Some((
                            n,
                            DeleteApprovalStanding::Pending(opened.request_id.clone()),
                        ));
                    }
                }
            }
            LogEvent::RequestResolved(resolved) => {
                if !open_ids.remove(&resolved.request_id) {
                    continue;
                }
                resolved_ids.insert(resolved.request_id.clone());
                if let Some(n) = grant_attempt_of(&base, &resolved.request_id)
                    && latest.as_ref().is_some_and(|(m, _)| *m == n)
                {
                    // Strictly single-call confirmation: only explicit `Accept` approves this
                    // exact call; `AcceptForSession` is never offered and never accepted.
                    let state = match resolved.outcome {
                        RequestOutcome::Accept => DeleteApprovalStanding::Allowed,
                        RequestOutcome::Decline => DeleteApprovalStanding::Declined,
                        _ => DeleteApprovalStanding::Ask(grant_attempt_id(
                            &base,
                            n.saturating_add(1),
                        )),
                    };
                    latest = Some((n, state));
                }
            }
            _ => {}
        }
    }

    match latest {
        Some((_, state)) => state,
        None => DeleteApprovalStanding::Ask(base),
    }
}

fn caller_live_for_approval(host: &Host, caller: &Caller) -> bool {
    !host.is_shutting_down()
        && host.runtime_of(&caller.thread_id).is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&caller.run_id)
                && rt.process_generation == caller.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
}

/// Require an explicit single-call person-only approval card on the caller's thread before
/// `project.delete` executes, regardless of runtime mode (including `RuntimeMode::FullAccess`).
#[allow(clippy::result_large_err)]
async fn ensure_project_delete_human_approval(
    host: &Host,
    caller: &Caller,
    project: &Project,
    force: bool,
    idle_thread_count: usize,
    client_request_id: &str,
) -> Result<(), SurfaceResult> {
    let active_code_cell = super::code_run::current_active_code_cell();
    let scope = project_delete_approval_scope(
        client_request_id,
        &project.id,
        force,
        active_code_cell.as_ref(),
    );
    let summary = clamp_chars(
        &format!("Delete project '{}'?", project.title.as_str()),
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let thread_clause = if force && idle_thread_count > 0 {
        format!(
            " This has force:true and will also delete {idle_thread_count} idle non-bot thread(s)."
        )
    } else {
        String::new()
    };
    let reason = clamp_chars(
        &format!(
            "The agent wants to soft-delete project '{}' ({}, workspace '{}') via project.delete (clientRequestId '{}').{thread_clause} Approve: this exact single delete call only. Decline: refuse this delete.",
            project.title.as_str(),
            project.id,
            project.workspace_root.as_str(),
            client_request_id,
        ),
        REQUEST_CONTEXT_MAX_CHARS,
    );
    let handoff_title = format!(
        "Deleting project '{}' ({}) always requires a person's explicit single-call approval. GOAT asked them on the needs-you card; call again once they answer.",
        project.title.as_str(),
        project.id,
    );

    let _fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    if !caller_live_for_approval(host, caller) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "the calling run has ended, so nothing was written",
            false,
        ));
    }

    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let summary_for_task = summary.clone();
    let reason_for_task = reason.clone();
    let standing = tokio::task::spawn_blocking(move || {
        let lines = cloned_host.store().read_after(&thread, 0).map_err(|_| ())?;
        let events: Vec<&LogEvent> = lines.iter().map(|l| &l.event).collect();
        let standing = delete_approval_standing_in(&events, &thread, &run, &scope);
        let DeleteApprovalStanding::Ask(id) = standing else {
            return Ok(standing);
        };
        let code_cell_approval = active_code_cell
            .as_ref()
            .map(|ctx| Box::new(cloned_host.code_cell_approval_for_request(&thread, &id, ctx)));
        let options = vec![
            ApprovalOption {
                decision: ApprovalDecision::Accept,
                label: "Approve".to_owned(),
                warning: None,
            },
            ApprovalOption {
                decision: ApprovalDecision::Decline,
                label: "Decline".to_owned(),
                warning: None,
            },
        ];
        let now = crate::util::now_rfc3339();
        let item = TurnItem {
            id: ItemId::new(id.to_string()),
            thread_id: thread.clone(),
            run_id: Some(run.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Waiting,
            title: Some(summary_for_task.clone()),
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body: TurnItemBody::ApprovalRequest {
                request_id: id.clone(),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(summary_for_task.clone()),
                reason: Some(reason_for_task.clone()),
                options: Some(options),
            },
        };
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary: summary_for_task,
            context: Some(reason_for_task),
            options: None,
            recommended: None,
            item: Some(Box::new(item)),
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval,
        };
        cloned_host
            .append(&thread, vec![LogEvent::RequestOpened(opened)])
            .map_err(|e| {
                tracing::warn!(
                    target: "goat2_host::mcp",
                    "project.delete approval request not opened: {e}"
                );
            })?;
        Ok(DeleteApprovalStanding::Pending(id))
    })
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            "Project deletion approval could not be checked; nothing ran. Try again.",
            true,
        )
    })?
    .map_err(|_: ()| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            "Project deletion approval could not be checked; nothing ran. Try again.",
            true,
        )
    })?;

    match standing {
        DeleteApprovalStanding::Allowed => Ok(()),
        DeleteApprovalStanding::Declined => Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "A person declined project.delete for this call.",
            false,
        )),
        DeleteApprovalStanding::Pending(id) | DeleteApprovalStanding::Ask(id) => {
            Err(SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    kind: "approval".to_owned(),
                    title: handoff_title,
                    state: "pending".to_owned(),
                    expires_at: None,
                    target_path: "project.delete".to_owned(),
                },
                next: Some(NextCall {
                    after: "approval".to_owned(),
                    path: "project.delete".to_owned(),
                    args: None,
                }),
                cell_abort: None,
            })
        }
    }
}

/// Defense-in-depth `ProjectThreads` wrapper that refuses deleting any `ThreadKind::Bot` thread
/// even under `force: true`.
struct NonBotProjectThreads {
    host: Host,
    inner: HostThreads,
}

impl NonBotProjectThreads {
    fn new(host: Host) -> Self {
        let inner = HostThreads::new(host.clone());
        Self { host, inner }
    }
}

impl ProjectThreads for NonBotProjectThreads {
    fn thread_ids(&self, project_id: &ProjectId) -> Result<Vec<ThreadId>, String> {
        let ids = self.inner.thread_ids(project_id)?;
        let mut bot_ids: Vec<String> = ids
            .iter()
            .filter(|id| {
                self.host
                    .store()
                    .card(id)
                    .is_some_and(|c| c.kind == ThreadKind::Bot)
            })
            .map(ToString::to_string)
            .collect();
        if !bot_ids.is_empty() {
            bot_ids.sort();
            return Err(format!(
                "Cannot delete project '{project_id}': bot thread(s) belong to it: {}.",
                bot_ids.join(", ")
            ));
        }
        Ok(ids)
    }

    fn delete_thread(&self, thread_id: &ThreadId) -> Result<(), String> {
        if self
            .host
            .store()
            .card(thread_id)
            .is_some_and(|c| c.kind == ThreadKind::Bot)
        {
            return Err(format!(
                "Cannot delete bot thread '{thread_id}' during project deletion."
            ));
        }
        self.inner.delete_thread(thread_id)
    }
}

fn canonical_project_delete_payload(args: &ProjectDeleteArgs) -> Value {
    json!({
        "projectId": args.project_id,
        "confirm": args.confirm,
        "force": args.force.unwrap_or(false),
        "clientRequestId": args.client_request_id,
    })
}

fn project_delete_idempotency_key(
    caller: &Caller,
    args: &ProjectDeleteArgs,
) -> Result<(String, ProjectKey), Box<SurfaceResult>> {
    let force = args.force.unwrap_or(false);
    let key_str = mcp_command_key(caller, "project.delete", &args.client_request_id);
    let project_key = make_project_key(
        &key_str,
        &json!({
            "projectId": args.project_id,
            "confirm": args.confirm,
            "force": force,
        }),
    )?;
    Ok((key_str, project_key))
}

fn project_delete_ok_result(
    project: &Project,
    force: bool,
    deleted_thread_count: usize,
) -> SurfaceResult {
    let notes = if force && deleted_thread_count > 0 {
        format!(
            "Project soft-deleted and {deleted_thread_count} idle thread(s) deleted; thread state/worktrees may be removed per host retention policy. The project workspace root directory was not directly removed."
        )
    } else {
        "Empty project soft-deleted; zero threads were deleted and the project workspace root directory was not directly removed.".to_owned()
    };
    SurfaceResult::ok(json!({
        "deleted": true,
        "projectId": project.id,
        "deletedAt": project.deleted_at,
        "workspaceRoot": project.workspace_root,
        "force": force,
        "deletedThreadCount": deleted_thread_count,
        "notes": notes,
    }))
}

async fn lookup_projects_delete_receipt(
    caller: &Caller,
    projects: &Arc<crate::projects::Projects>,
    args: &ProjectDeleteArgs,
) -> Option<SurfaceResult> {
    let (_, project_key) = match project_delete_idempotency_key(caller, args) {
        Ok(pair) => pair,
        Err(res) => return Some(*res),
    };
    let projects = projects.clone();
    let project_id = args.project_id.clone();
    let force = args.force.unwrap_or(false);
    match tokio::task::spawn_blocking(move || {
        projects.replayed(&project_key, ProjectReceiptToolKnown::Delete, &project_id)
    })
    .await
    {
        Ok(Some(Ok(project))) => Some(project_delete_ok_result(&project, force, 0)),
        Ok(Some(Err(err))) => {
            let cmd_err = project_error(err);
            Some(
                SurfaceError {
                    code: cmd_err.code,
                    reason: cmd_err.reason,
                    message: cmd_err.message,
                    retryable: cmd_err.retryable,
                    details: cmd_err.details,
                }
                .into(),
            )
        }
        Ok(None) => None,
        Err(err) => Some(SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            err.to_string(),
            false,
        )),
    }
}

enum DeleteKeyLookup {
    None,
    Replay(Box<SurfaceResult>),
    Mismatch,
    InProgress,
    Unknown,
}

async fn lookup_project_delete_replay(
    host: &Host,
    caller: &Caller,
    projects: &Arc<crate::projects::Projects>,
    args: &ProjectDeleteArgs,
) -> Option<SurfaceResult> {
    let keys = host.keys();
    if matches!(keys.0, super::keys::Keys::Unavailable) {
        return Some(SurfaceResult::err(
            ErrorCode::Unavailable,
            "storage_failed",
            "The call could not be recorded, so nothing ran",
            true,
        ));
    }
    if let Some(store) = keys.durable().cloned() {
        let key = super::keys::key_for(
            caller.thread_id.as_str(),
            "project.delete",
            &args.client_request_id,
        );
        let payload = canonical_project_delete_payload(args);
        let now = super::keys::now_ms();
        let lookup = tokio::task::spawn_blocking(move || {
            let digest = store.digest(&payload);
            let boot = store.boot().to_owned();
            store.with_db(|db| {
                let row: Option<(String, String, Option<String>, String, i64)> = db
                    .query_row(
                        "SELECT args_digest, state, result, boot, expires_at FROM mcp_keys
                         WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3",
                        params![key.0, key.1, key.2],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?;
                let Some((stored_digest, state, result, row_boot, expires_at)) = row else {
                    return Ok(DeleteKeyLookup::None);
                };
                if state == "completed" && expires_at <= now {
                    return Ok(DeleteKeyLookup::None);
                }
                if stored_digest != digest {
                    return Ok(DeleteKeyLookup::Mismatch);
                }
                if state == "completed" {
                    return Ok(match result.and_then(|s| serde_json::from_str(&s).ok()) {
                        Some(res) => DeleteKeyLookup::Replay(Box::new(res)),
                        None => DeleteKeyLookup::Unknown,
                    });
                }
                if state == "running" && row_boot == boot {
                    return Ok(DeleteKeyLookup::InProgress);
                }
                Ok(DeleteKeyLookup::Unknown)
            })
        })
        .await;
        match lookup {
            Ok(Ok(DeleteKeyLookup::Replay(res))) => return Some(*res),
            Ok(Ok(DeleteKeyLookup::Mismatch)) => {
                return Some(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "Key already used with different arguments",
                    false,
                ));
            }
            Ok(Ok(DeleteKeyLookup::InProgress)) => {
                return Some(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "in_progress",
                    "A project.delete call with this clientRequestId is already in progress.",
                    true,
                ));
            }
            Ok(Ok(DeleteKeyLookup::Unknown)) => {
                if let Some(res) = lookup_projects_delete_receipt(caller, projects, args).await {
                    return Some(res);
                }
                return Some(SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "outcome_unknown",
                    "The original call did not complete",
                    false,
                ));
            }
            Ok(Ok(DeleteKeyLookup::None)) => {}
            Ok(Err(_)) | Err(_) => {
                return Some(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "storage_failed",
                    "The call could not be recorded, so nothing ran",
                    true,
                ));
            }
        }
    }

    lookup_projects_delete_receipt(caller, projects, args).await
}

fn check_project_delete_preconditions(
    host: &Host,
    projects: &Arc<crate::projects::Projects>,
    project_id: &ProjectId,
    force: bool,
) -> Result<(Project, usize), Box<SurfaceError>> {
    let Some(project) = projects.get(project_id, false) else {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "project_not_found",
            format!("Project '{project_id}' was not found."),
            false,
        )));
    };

    let project_cards: Vec<ThreadCard> = host
        .store()
        .cards()
        .into_iter()
        .filter(|card| card.project_id.as_ref() == Some(project_id))
        .collect();

    let mut active_threads: Vec<String> = project_cards
        .iter()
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
                "Cannot delete project '{project_id}': active thread(s) are still running: {}.",
                active_threads.join(", ")
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": project_id,
            "activeThreadIds": active_threads,
        }));
        return Err(Box::new(error));
    }

    let mut bot_threads: Vec<String> = project_cards
        .iter()
        .filter(|card| card.kind == ThreadKind::Bot)
        .map(|card| card.id.to_string())
        .collect();
    bot_threads.sort();
    if !bot_threads.is_empty() {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "project_has_bot_threads",
            format!(
                "Cannot delete project '{project_id}': bot thread(s) belong to it and cannot be deleted via project.delete (even with force: true): {}.",
                bot_threads.join(", ")
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": project_id,
            "botThreadIds": bot_threads,
        }));
        return Err(Box::new(error));
    }

    let mut all_thread_ids: Vec<String> = project_cards.iter().map(|c| c.id.to_string()).collect();
    all_thread_ids.sort();
    if !all_thread_ids.is_empty() && !force {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "project_not_empty",
            format!(
                "Cannot delete project '{project_id}': {} idle thread(s) still belong to it. Pass force: true to delete the project and its idle threads.",
                all_thread_ids.len()
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": project_id,
            "threadCount": all_thread_ids.len(),
            "threadIds": all_thread_ids,
        }));
        return Err(Box::new(error));
    }

    Ok((project, all_thread_ids.len()))
}

async fn handle_project_delete(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ProjectDeleteArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !args.confirm {
        return invalid_params("confirm must be true to delete a project");
    }
    if let Err(err) = require_bot_caller(caller, "bots_only", "Only bots can delete projects.") {
        return (*err).into();
    }
    if let Err(err) = require_full_access(host, caller, "Project deletion") {
        return (*err).into();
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

    // 1. Cross-restart durable replay check FIRST so replaying an already-completed
    //    `clientRequestId` succeeds without re-prompting the human or failing `project_not_found`.
    if let Some(replayed) = lookup_project_delete_replay(host, caller, &projects, &args).await {
        return replayed;
    }

    let force = args.force.unwrap_or(false);

    // 2. Check preconditions before opening any human confirmation card (never burns the key).
    let (project, idle_thread_count) =
        match check_project_delete_preconditions(host, &projects, &args.project_id, force) {
            Ok(pair) => pair,
            Err(err) => return (*err).into(),
        };

    // 3. Single-call person-only confirmation is ALWAYS required (even in `RuntimeMode::FullAccess`)
    //    and never burns `clientRequestId` while pending.
    if let Err(needs_or_denied) = ensure_project_delete_human_approval(
        host,
        caller,
        &project,
        force,
        idle_thread_count,
        &args.client_request_id,
    )
    .await
    {
        return needs_or_denied;
    }

    let (key_str, project_key) = match project_delete_idempotency_key(caller, &args) {
        Ok(pair) => pair,
        Err(res) => return *res,
    };

    // 4. Serialize concurrent approved executions for the same key.
    let _delete_guard = match ProjectDeleteGuard::acquire(&key_str) {
        Ok(g) => g,
        Err(err) => return (*err).into(),
    };

    // Re-check durable replay under the per-key guard.
    if let Some(replayed) = lookup_project_delete_replay(host, caller, &projects, &args).await {
        return replayed;
    }

    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let (_, idle_thread_count) =
        match check_project_delete_preconditions(host, &projects, &args.project_id, force) {
            Ok(pair) => pair,
            Err(err) => return (*err).into(),
        };

    // 5. Reserve the durable MCP key now that authorization, preconditions, and human approval
    //    have all succeeded.
    let keys = host.keys();
    if matches!(keys.0, super::keys::Keys::Unavailable) {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "storage_failed",
            "The call could not be recorded, so nothing ran",
            true,
        );
    }
    let durable_store = keys.durable().cloned();
    let mcp_key = super::keys::key_for(
        caller.thread_id.as_str(),
        "project.delete",
        &args.client_request_id,
    );
    if let Some(store) = durable_store.clone() {
        let k = mcp_key.clone();
        let payload = canonical_project_delete_payload(&args);
        let reserved =
            tokio::task::spawn_blocking(move || store.reserve(&k, &payload, super::keys::now_ms()))
                .await;
        match reserved {
            Ok(Ok(super::keys::Found::Reserved)) => {}
            Ok(Ok(super::keys::Found::Replay(res))) => return *res,
            Ok(Ok(super::keys::Found::Mismatch)) => {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "Key already used with different arguments",
                    false,
                );
            }
            Ok(Ok(super::keys::Found::Unknown)) => {
                if let Some(res) = lookup_projects_delete_receipt(caller, &projects, &args).await {
                    return res;
                }
                return SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "outcome_unknown",
                    "The original call did not complete",
                    false,
                );
            }
            Ok(Err(_)) | Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "storage_failed",
                    "The call could not be recorded, so nothing ran",
                    true,
                );
            }
        }
    }

    let project_id = args.project_id.clone();
    let threads = NonBotProjectThreads::new(host.clone());
    let projects_for_delete = projects.clone();
    let deleted = tokio::task::spawn_blocking(move || {
        projects_for_delete.delete(&project_id, force, Some(&project_key), &threads)
    })
    .await;

    let result = match deleted {
        Ok(Ok(project)) => {
            let deleted_thread_count = if force { idle_thread_count } else { 0 };
            project_delete_ok_result(&project, force, deleted_thread_count)
        }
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
    };

    if let Some(store) = durable_store {
        let k = mcp_key;
        let r = result.clone();
        let (settle_release, settle_unknown) = match &r {
            SurfaceResult::Error { error } => {
                let fc = super::failure_classes::class_of(&error.reason)
                    .unwrap_or_else(|| super::failure_classes::c(error.code));
                let transient = matches!(
                    fc.code,
                    ErrorCode::Unavailable
                        | ErrorCode::Timeout
                        | ErrorCode::ResourceExhausted
                        | ErrorCode::Internal
                );
                let unknown = error.code == ErrorCode::UnknownOutcome
                    || fc.code == ErrorCode::UnknownOutcome
                    || (transient && !fc.nothing_ran);
                let release = !unknown
                    && if transient {
                        fc.nothing_ran
                    } else {
                        fc.releases_key
                    };
                (release, unknown)
            }
            _ => (false, false),
        };
        let _ = tokio::task::spawn_blocking(move || {
            if settle_release {
                store.release(&k)
            } else if settle_unknown {
                store.unknown(&k)
            } else {
                store.complete(&k, &r, super::keys::now_ms())
            }
        })
        .await;
    }

    result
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

fn truncate_patch_utf8(
    mut bytes: Vec<u8>,
    max_bytes: usize,
    force_truncated: bool,
) -> (String, bool) {
    if bytes.len() <= max_bytes && !force_truncated {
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

struct UntrackedEntry {
    path: String,
    status: &'static str,
    additions: u64,
}

struct UntrackedInspection {
    entries: Vec<UntrackedEntry>,
    files_truncated: bool,
    total_additions: u64,
    patch_bytes: Vec<u8>,
    patch_truncated: bool,
}

/// Inspect untracked paths strictly inside `spawn_blocking`, using `symlink_metadata` so symlinks
/// are NEVER followed or read, skipping file reads when `include_patch` is false or once the
/// remaining patch byte budget is exhausted, and capping file entries to `remaining_file_slots`.
fn inspect_untracked_files_blocking(
    cwd: &Path,
    untracked_paths: Vec<String>,
    include_patch: bool,
    mut remaining_patch_bytes: usize,
    patch_already_truncated: bool,
    remaining_file_slots: usize,
) -> UntrackedInspection {
    let mut entries = Vec::new();
    let mut files_truncated = false;
    let mut total_additions = 0u64;
    let mut patch_bytes = Vec::new();
    let mut budget_exhausted =
        patch_already_truncated || (include_patch && remaining_patch_bytes == 0);
    let mut patch_truncated = patch_already_truncated;

    for rel in untracked_paths {
        let full = cwd.join(&rel);
        let meta = std::fs::symlink_metadata(&full).ok();
        let is_symlink = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());

        let (status, additions, snippet_opt) = if is_symlink {
            let snippet = if include_patch && !budget_exhausted {
                let target_str = std::fs::read_link(&full)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Some(format!(
                    "diff --git a/{rel} b/{rel}\nnew file mode 120000\n--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1 @@\n+{target_str}\n\\ No newline at end of file\n"
                ))
            } else {
                if include_patch && budget_exhausted {
                    patch_truncated = true;
                }
                None
            };
            ("added", 1u64, snippet)
        } else if !include_patch {
            ("untracked", 0u64, None)
        } else if budget_exhausted {
            patch_truncated = true;
            ("untracked", 0u64, None)
        } else if let Some(ref m) = meta
            && m.is_file()
            && (m.len() as usize) <= MAX_UNTRACKED_INSPECT_BYTES
        {
            match std::fs::read(&full) {
                Ok(bytes) if !bytes.contains(&0) => match std::str::from_utf8(&bytes) {
                    Ok(text) => {
                        let lines: Vec<&str> = text.lines().collect();
                        let adds = lines.len() as u64;
                        let mut patch = format!(
                            "diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n"
                        );
                        if !lines.is_empty() {
                            patch.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
                            for line in lines {
                                patch.push('+');
                                patch.push_str(line);
                                patch.push('\n');
                            }
                        }
                        ("untracked", adds, Some(patch))
                    }
                    Err(_) => ("untracked", 0u64, None),
                },
                _ => ("untracked", 0u64, None),
            }
        } else {
            ("untracked", 0u64, None)
        };

        total_additions = total_additions.saturating_add(additions);
        if entries.len() < remaining_file_slots {
            entries.push(UntrackedEntry {
                path: rel,
                status,
                additions,
            });
        } else {
            files_truncated = true;
        }

        if include_patch && let Some(snippet) = snippet_opt {
            let bytes = snippet.as_bytes();
            if bytes.len() > remaining_patch_bytes {
                patch_bytes.extend_from_slice(&bytes[..remaining_patch_bytes]);
                remaining_patch_bytes = 0;
                budget_exhausted = true;
                patch_truncated = true;
            } else {
                patch_bytes.extend_from_slice(bytes);
                remaining_patch_bytes -= bytes.len();
                if remaining_patch_bytes == 0 {
                    budget_exhausted = true;
                }
            }
        }
    }

    UntrackedInspection {
        entries,
        files_truncated,
        total_additions,
        patch_bytes,
        patch_truncated,
    }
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
        let files_truncated = stats.len() > MAX_DIFF_FILES;
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let mut files: Vec<Value> = Vec::with_capacity(stats.len().min(MAX_DIFF_FILES));
        for f in &stats {
            total_additions = total_additions.saturating_add(u64::from(f.additions));
            total_deletions = total_deletions.saturating_add(u64::from(f.deletions));
            if files.len() < MAX_DIFF_FILES {
                files.push(json!({
                    "path": f.path,
                    "status": map_diff_status(f.change_type.as_deref()),
                    "additions": f.additions,
                    "deletions": f.deletions,
                }));
            }
        }

        let (patch, patch_truncated) = if include_patch {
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
            "truncated": patch_truncated || files_truncated,
            "filesTruncated": files_truncated,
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
    let mut files: Vec<Value> = Vec::with_capacity(stats.len().min(MAX_DIFF_FILES));
    let mut files_truncated = false;
    let mut total_additions = 0u64;
    let mut total_deletions = 0u64;
    for f in stats {
        seen_paths.insert(f.path.clone());
        total_additions = total_additions.saturating_add(u64::from(f.additions));
        total_deletions = total_deletions.saturating_add(u64::from(f.deletions));
        if files.len() < MAX_DIFF_FILES {
            files.push(json!({
                "path": f.path,
                "status": map_diff_status(f.change_type.as_deref()),
                "additions": f.additions,
                "deletions": f.deletions,
            }));
        } else {
            files_truncated = true;
        }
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

    // Run tracked patch FIRST when requested so we know the exact remaining patch byte budget
    // before touching any untracked files on disk.
    let (mut combined_patch, tracked_patch_truncated) = if include_patch {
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
        (patch_out.stdout, patch_out.truncated)
    } else {
        (Vec::new(), false)
    };

    let remaining_file_slots = MAX_DIFF_FILES.saturating_sub(files.len());
    let remaining_patch_bytes = max_patch_bytes.saturating_sub(combined_patch.len());
    let cwd_for_blocking = cwd.clone();
    let inspection = match tokio::task::spawn_blocking(move || {
        inspect_untracked_files_blocking(
            &cwd_for_blocking,
            untracked_paths,
            include_patch,
            remaining_patch_bytes,
            tracked_patch_truncated,
            remaining_file_slots,
        )
    })
    .await
    {
        Ok(res) => res,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false);
        }
    };

    files_truncated |= inspection.files_truncated;
    total_additions = total_additions.saturating_add(inspection.total_additions);
    for entry in inspection.entries {
        files.push(json!({
            "path": entry.path,
            "status": entry.status,
            "additions": entry.additions,
            "deletions": 0,
        }));
    }

    let (patch, patch_truncated) = if include_patch {
        if !tracked_patch_truncated {
            combined_patch.extend_from_slice(&inspection.patch_bytes);
        }
        let force_truncate = tracked_patch_truncated || inspection.patch_truncated;
        let (text, was_truncated) =
            truncate_patch_utf8(combined_patch, max_patch_bytes, force_truncate);
        (Some(text), force_truncate || was_truncated)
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
        "truncated": patch_truncated || files_truncated,
        "filesTruncated": files_truncated,
    }))
}

// ------------------------------------------------------------------ 6. queue.promote_to_steer

async fn handle_queue_promote_to_steer(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueuePromoteToSteerArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = require_not_approval_required(host, caller, "Promoting a queued run to steer")
    {
        return (*err).into();
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::McpHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{ClientFrame, ModelSelection};
    use std::process::Command as StdCommand;
    use std::time::{Duration, Instant};

    fn run_git(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "GOAT Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "GOAT Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn url_validation_rejects_http_file_and_injections() {
        for bad in [
            "http://example.com/org/repo.git",
            "http://127.0.0.1:8080/sample.git",
            "HTTP://169.254.169.254/latest/meta-data",
            "file:///tmp/repo",
            "file:/tmp/repo",
            "ext::sh -c id",
            "--upload-pack=sh",
            "../escape",
        ] {
            assert!(
                validate_and_normalize_repository(bad).is_err(),
                "must reject {bad}"
            );
        }
        assert_eq!(
            validate_and_normalize_repository("acme/widgets")
                .unwrap()
                .clone_url,
            "https://github.com/acme/widgets.git"
        );
        assert!(validate_and_normalize_repository("https://github.com/acme/widgets.git").is_ok());
        assert!(validate_and_normalize_repository("ssh://git@github.com/acme/widgets.git").is_ok());
        assert!(validate_and_normalize_repository("git@github.com:acme/widgets.git").is_ok());
    }

    #[test]
    fn target_dir_containment_blocks_outside_root_and_symlink_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("projects");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Inside root -> allowed.
        let valid = resolve_contained_target_dir(&root, root.join("my-repo").to_str().unwrap())
            .expect("inside root must succeed");
        assert_eq!(valid, root.join("my-repo"));

        // Targeting root itself -> refused.
        let err_root = resolve_contained_target_dir(&root, root.to_str().unwrap()).unwrap_err();
        assert_eq!(err_root.reason, "target_dir_outside_projects_root");

        // Outside root -> refused.
        let err_out = resolve_contained_target_dir(&root, outside.join("repo").to_str().unwrap())
            .unwrap_err();
        assert_eq!(err_out.reason, "target_dir_outside_projects_root");

        // Symlink inside projects root pointing outside -> refused!
        #[cfg(unix)]
        {
            let link = root.join("escape-link");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let err_sym = resolve_contained_target_dir(&root, link.join("evil").to_str().unwrap())
                .unwrap_err();
            assert_eq!(err_sym.reason, "target_dir_outside_projects_root");
        }
    }

    #[tokio::test]
    async fn clone_and_register_destination_clones_real_repo_and_cleans_up_on_reg_failure() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let data = base.join("data");
        let seed = base.join("seed");
        let bare = base.join("sample.git");
        std::fs::create_dir_all(&seed).unwrap();
        run_git(&seed, &["init", "-q", "-b", "main"]);
        std::fs::write(seed.join("README.md"), "hello from bare\n").unwrap();
        run_git(&seed, &["add", "README.md"]);
        run_git(&seed, &["commit", "-q", "-m", "init"]);
        run_git(
            &base,
            &[
                "clone",
                "--bare",
                "-q",
                seed.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );

        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            ..HostOptions::new(
                data.clone(),
                1,
                "ui-token".into(),
                base.display().to_string(),
            )
        };
        let (store, _) = LaneAStore::open(&data).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let created_bot = host
            .command(ClientFrame::CreateBot {
                req_id: "create-bot-unit".into(),
                client_request_id: "create-bot-unit".into(),
                name: "Clone Bot".into(),
                purpose: "Clones repos".into(),
                face: goat2_contracts::BotFace {
                    shape: "circle".into(),
                    color: "blue".into(),
                    goat: false,
                },
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                },
            })
            .await
            .unwrap();
        let resp = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "bot-clone".into(),
                client_request_id: "start-bot-clone".into(),
                kind: ThreadKind::Bot,
                title: Some("bot".into()),
                bot_id: created_bot.bot_id,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some(base.display().to_string()),
                text: Some("boot".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = resp.thread_id.unwrap();
        let start = Instant::now();
        let caller = loop {
            if let Some(tok) = fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == tid => Some(mcp_token),
                _ => None,
            }) && let Some(grant) = host.grant(&tok)
                && let Ok(c) = host.caller(&grant).await
            {
                break c;
            }
            assert!(start.elapsed() < Duration::from_secs(15));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };

        let projects = host.inner.projects.as_ref().unwrap().clone();
        let projects_root = projects.named_projects_root();
        let dest = projects_root.join("cloned-ok");

        // 1. Real clone + project registration succeeds.
        let res = clone_and_register_destination(
            &host,
            &caller,
            projects.clone(),
            &projects_root,
            bare.to_str().unwrap(),
            &dest,
            Some("Bare Clone"),
            "unit-clone-1",
            CloneOptions::default(),
        )
        .await;
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("expected ok, got {res:?}");
        };
        assert_eq!(value["project"]["title"], "Bare Clone");
        assert_eq!(
            std::fs::read_to_string(dest.join("README.md")).unwrap(),
            "hello from bare\n"
        );

        // 2. If registration fails after clone succeeds (e.g. duplicate key with mismatched args
        //    on a fresh destination folder), the partial cloned folder is cleaned up!
        let dest_fail = projects_root.join("cloned-cleanup");
        let res_fail = clone_and_register_destination(
            &host,
            &caller,
            projects.clone(),
            &projects_root,
            bare.to_str().unwrap(),
            &dest_fail,
            Some("Different Title"),
            "unit-clone-1",
            CloneOptions::default(),
        )
        .await;
        assert!(
            matches!(res_fail, SurfaceResult::Error { .. }),
            "expected registration failure on key mismatch, got {res_fail:?}"
        );
        assert!(
            !dest_fail.exists(),
            "cloned folder must be cleaned up on registration failure: {}",
            dest_fail.display()
        );

        host.shutdown().await;
    }

    #[test]
    fn project_delete_approval_standing_is_strictly_single_call_and_rejects_session_grants() {
        let thread = ThreadId::new("thr_bot");
        let run = RunId::new("run_1");
        let p1 = ProjectId::new("proj_1");
        let p2 = ProjectId::new("proj_2");

        let scope1 = project_delete_approval_scope("del-1", &p1, false, None);
        let scope1_force = project_delete_approval_scope("del-1", &p1, true, None);
        let scope2 = project_delete_approval_scope("del-2", &p1, false, None);
        let scope_p2 = project_delete_approval_scope("del-1", &p2, false, None);

        let id1 = project_delete_request_id(&thread, &run, &scope1);
        assert!(crate::grants::is_grant_request(&id1));
        assert_ne!(id1, project_delete_request_id(&thread, &run, &scope1_force));
        assert_ne!(id1, project_delete_request_id(&thread, &run, &scope2));
        assert_ne!(id1, project_delete_request_id(&thread, &run, &scope_p2));

        let open_ev = |rid: &RequestId| {
            LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                opened_at: None,
                computer_use_app: None,
                request_id: rid.clone(),
                run_id: Some(run.clone()),
                item_id: None,
                kind: RequestKind::Approval,
                summary: "Delete project?".to_owned(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: Some(RequestOrigin::Engine),
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            })
        };
        let resolve_ev = |rid: &RequestId, outcome: RequestOutcome| {
            LogEvent::RequestResolved(goat2_contracts::RequestResolved {
                request_id: rid.clone(),
                outcome,
                option_id: None,
                text: None,
                answers: None,
            })
        };

        // 1. Fresh scope -> Ask(id1).
        assert_eq!(
            delete_approval_standing_in(&[], &thread, &run, &scope1),
            DeleteApprovalStanding::Ask(id1.clone())
        );

        // 2. AcceptForSession is NOT treated as approval; requires a fresh attempt.
        let session_events = [
            open_ev(&id1),
            resolve_ev(&id1, RequestOutcome::AcceptForSession),
        ];
        let refs: Vec<&LogEvent> = session_events.iter().collect();
        assert_eq!(
            delete_approval_standing_in(&refs, &thread, &run, &scope1),
            DeleteApprovalStanding::Ask(grant_attempt_id(&id1, 1))
        );

        // 3. Explicit Accept approves ONLY scope1 — NOT scope2, scope1_force, or scope_p2.
        let accept_events = [open_ev(&id1), resolve_ev(&id1, RequestOutcome::Accept)];
        let refs: Vec<&LogEvent> = accept_events.iter().collect();
        assert_eq!(
            delete_approval_standing_in(&refs, &thread, &run, &scope1),
            DeleteApprovalStanding::Allowed
        );
        assert!(matches!(
            delete_approval_standing_in(&refs, &thread, &run, &scope2),
            DeleteApprovalStanding::Ask(_)
        ));
        assert!(matches!(
            delete_approval_standing_in(&refs, &thread, &run, &scope1_force),
            DeleteApprovalStanding::Ask(_)
        ));
        assert!(matches!(
            delete_approval_standing_in(&refs, &thread, &run, &scope_p2),
            DeleteApprovalStanding::Ask(_)
        ));

        // 4. Decline refuses this call.
        let decline_events = [open_ev(&id1), resolve_ev(&id1, RequestOutcome::Decline)];
        let refs: Vec<&LogEvent> = decline_events.iter().collect();
        assert_eq!(
            delete_approval_standing_in(&refs, &thread, &run, &scope1),
            DeleteApprovalStanding::Declined
        );
    }
}
