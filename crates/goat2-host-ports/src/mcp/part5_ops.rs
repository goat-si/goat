//! The Part 5 MCP argument types and validators (moved from goat2-host `mcp/part5_ops.rs`, PART_HOT
//! Wave 2 W2-mcp): the router (goat2-host-mcp) validates with them before reserving a key, and the host
//! handlers decode and re-check with them.

use std::path::{Component, Path, PathBuf};

use goat2_contracts::{InputId, ProjectId, ThreadId, WorkspaceRestoreMode};
use serde::{Deserialize, Serialize};

pub const MAX_PATCH_BYTES_CAP: usize = 262_144;
// ------------------------------------------------------------------ Typed Arguments

/// `worktree.status` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeStatusArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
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

/// `worktree.restore` arguments (P5-07): the person's Restore (`mode: restore`, the default) or
/// Start fresh (`mode: fresh`) of a thread's cleaned or missing worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeRestoreArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub mode: Option<WorkspaceRestoreMode>,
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

/// `thread.delete` arguments (local owned threads only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadDeleteArgs {
    pub thread_id: ThreadId,
    pub confirm: bool,
    pub client_request_id: String,
}

/// `thread.delete_finished` arguments. Without `threads` it only lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadDeleteFinishedArgs {
    #[serde(default)]
    pub threads: Option<Vec<goat2_contracts::ThreadCleanupTarget>>,
    #[serde(default)]
    pub confirm: Option<bool>,
    #[serde(default)]
    pub cursor: Option<ThreadId>,
    pub client_request_id: String,
}

impl ThreadDeleteFinishedArgs {
    /// # Errors
    /// What is wrong with the call.
    pub fn check(&self) -> Result<(), &'static str> {
        let Some(threads) = &self.threads else {
            return if self.confirm == Some(true) {
                Err("confirm:true needs threads: list first, then name the threads to delete")
            } else {
                Ok(())
            };
        };
        if self.confirm != Some(true) || self.cursor.is_some() {
            return Err("deleting needs threads with confirm:true and no cursor");
        }
        let ids: std::collections::HashSet<_> = threads.iter().map(|t| &t.thread_id).collect();
        if threads.is_empty()
            || threads.len() > goat2_contracts::THREAD_CLEANUP_BATCH_MAX
            || ids.len() < threads.len()
        {
            return Err("threads must name 1 to 50 different threads");
        }
        Ok(())
    }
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
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `queue.promote_to_steer` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuePromoteToSteerArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub queued_run_id: InputId,
    pub client_request_id: String,
}

// ------------------------------------------------------------------ Validation & URL Safety

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedRepository {
    pub clone_url: String,
    pub repo_name: String,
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
