//! Local Git status, commit, push, and stacked PR workflow (Part 3, lane P3-G).
//! Fork-head/base selection behavior adapted from T3 Code (MIT, Copyright (c) 2026 T3 Tools Inc.).
//!
//! Ported to Rust from GOAT v1 @ 916b5ccc1b2 using the host's async `git` CLI runner
//! (`crate::worktree::git::Git`, never libgit2):
//! - `apps/server/src/vcs/GitVcsDriverCore.ts:2040-2235` (`statusDetails`: index.lock check,
//!   `status --porcelain=2 --branch -z`, `diff-index -M --numstat -z HEAD --` with unborn HEAD
//!   fallback, primary remote & default branch, ahead/behind counts)
//! - `apps/server/src/vcs/GitVcsDriverCore.ts:2361-2430,2518-2680` (`stageCommitChanges`: reject
//!   partial commits during merge/cherry-pick/revert, isolate selected paths from pre-staged
//!   index entries, literal repo-top pathspecs; `commit`, `pushCurrentBranch`,
//!   `recordPushedUpstream`)
//! - `apps/server/src/git/GitManager.ts:2102-2347,2955-3150` (`runCommitStep`, `runPrStep`,
//!   `ensurePrHeadIsNotBase`, `runStackedAction`)
//! - `apps/server/src/vcs/refuseOptionLikeRefName.ts` (never pass option-like user refs or paths
//!   to git without `--` and validation).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

mod pull;
#[cfg(test)]
mod pull_tests;
pub use pull::pull_current_branch;
mod apply_patch;
#[cfg(test)]
mod apply_patch_tests;
pub use apply_patch::{
    ApplyPatchError, DiffTier, ParsedDiffHunk, ParsedFileDiff, apply_file_action,
    apply_hunk_action, apply_patch, apply_section_action, build_hunk_patch, build_section_patch,
    parse_file_diff, patch_paths,
};

use async_trait::async_trait;
use goat2_contracts::{
    GitActionProgressEvent, GitActionProgressPhase, GitActionResult, GitBranchStep,
    GitBranchStepStatus, GitCheckoutBranchResult, GitCommitStep, GitCommitStepStatus,
    GitCreateBranchResult, GitDeleteBranchResult, GitInitResult, GitPrStep, GitPrStepStatus,
    GitPushStep, GitPushStepStatus, GitStackedAction, GitStatusFile, GitStatusResult,
    GitWorkingTreeStatus, PullRequestSummary,
};

use crate::worktree::git::{Git, GitCommandError, GitOptions, NON_INTERACTIVE_ENV, QUICK_TIMEOUT};

mod branches;
pub(super) mod git_config;
pub mod pr_create;
pub(crate) use branches::ensure_repo_root;
use branches::read_current_branch;
pub use branches::{checkout_branch, create_branch, delete_branch, init_repository};
mod branch_changes;
pub use branch_changes::{FileDiffTierSummary, read_file_diff_tier_summary};
mod stacked;
pub use stacked::{
    run_stacked_action, run_stacked_action_with_text, run_stacked_action_with_text_options,
};
mod restat_index;
mod status;
pub use status::{GitStatusOptions, read_git_status, read_git_status_with_options};
pub(super) use status::{read_fresh_git_status_with_options, read_status_for_request};
pub mod isolated_fetch;
pub mod progress;
#[cfg(all(test, unix))]
mod progress_tests;
pub mod provider;
mod push;
#[cfg(test)]
mod push_tests;
#[cfg(all(test, unix))]
mod restat_index_tests;
#[cfg(all(test, unix))]
mod status_cache_tests;
#[cfg(all(test, unix))]
mod status_singleflight_tests;
#[cfg(test)]
mod text_action_tests;
mod text_context;
#[cfg(test)]
mod text_context_tests;
pub mod text_generation;
#[cfg(test)]
mod text_generation_tests;
mod trace2;
mod upstream;
#[cfg(test)]
mod upstream_tests;

/// v1 `COMMIT_TIMEOUT_MS` / push network bound: generous timeout for hooks and network pushes.
const COMMIT_TIMEOUT: Duration = Duration::from_secs(120);
const PUSH_TIMEOUT: Duration = Duration::from_secs(180);

/// Input for [`ForgePrDriver::create_pr`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePrInput {
    pub head_branch: String,
    /// The remote that received the head branch.
    pub head_remote: String,
    pub base_branch: String,
    /// The remote whose tracking ref was used to validate the base.
    pub base_remote: String,
    /// Pinned identities for an admitted PR target or an explicitly selected fork parent.
    pub expected_base_repository: Option<String>,
    pub expected_head_repository: Option<String>,
    /// Verify the observed live head against the creation response.
    pub expected_head_sha: Option<String>,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

/// A provider has either returned an existing repository or authoritatively confirmed absence.
#[derive(Debug, Clone)]
pub enum PublishRepositoryLookup {
    Existing {
        full_name: Option<String>,
        owner: Option<String>,
        visibility: Option<String>,
        archived: Option<bool>,
    },
    ConfirmedAbsent,
}

/// Abstract PR readiness, lookup, and creation seam for [`run_stacked_action`].
///
/// Production uses the host's forge adapter; tests inject a deterministic in-memory fake with
/// zero network calls.
#[async_trait]
pub trait ForgePrDriver: Send + Sync + 'static {
    /// Read an exact pushed branch on host/owner/repository. Only confirmed absence is None.
    async fn remote_branch_sha(
        &self,
        _cwd: &Path,
        _repository: &str,
        _branch: &str,
    ) -> Result<Option<String>, GitActionError> {
        Err(GitActionError::Unavailable(
            "Live branch verification is unavailable for this provider.".into(),
        ))
    }

    /// Reconcile an unknown create outcome. Errors never authorize a new create.
    async fn lookup_published_repository(
        &self,
        _cwd: &Path,
        _repository: &str,
    ) -> Result<PublishRepositoryLookup, GitActionError> {
        Err(GitActionError::Unavailable(
            "Repository outcome cannot be reconciled.".into(),
        ))
    }
    async fn publish_account(&self, _cwd: &Path) -> Result<String, GitActionError> {
        Err(GitActionError::Unavailable(
            "Publish account unavailable.".into(),
        ))
    }
    async fn check_publish_ready(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.check_ready(cwd).await
    }
    /// Create a remote repository; unavailable drivers must fail before making a request.
    async fn create_repository(
        &self,
        _cwd: &Path,
        _repository: &str,
        _visibility: goat2_contracts::PublishVisibility,
    ) -> Result<goat2_contracts::PublishedRepository, GitActionError> {
        Err(GitActionError::Unavailable(
            "Repository publishing is unavailable for this provider.".into(),
        ))
    }
    /// Preflight check run BEFORE mutating the repository when an action will create/open a PR.
    async fn check_ready(&self, cwd: &Path) -> Result<(), GitActionError>;

    /// Preflight for a PR action whose pull request will target `base_remote`, run before any commit
    /// or push. A driver that cannot create pull requests where that remote lives refuses here, so the
    /// action never commits and pushes only to fail at the create step.
    async fn check_ready_for_base(
        &self,
        cwd: &Path,
        _base_remote: &str,
    ) -> Result<(), GitActionError> {
        self.check_ready(cwd).await
    }

    async fn find_open_pr(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError>;

    /// Find an existing PR in the repository designated by the base remote.
    async fn find_open_pr_for_base(
        &self,
        cwd: &Path,
        head_branch: &str,
        base_branch: &str,
        _base_remote: &str,
        _head_remote: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(self
            .find_open_pr(cwd, head_branch)
            .await?
            .filter(|pr| pr.base_branch == base_branch))
    }

    /// Discover all open pull requests whose head branch matches `head_branch` (for example,
    /// stacked PRs targeting different bases or multiple open PRs on the same branch).
    async fn find_open_prs(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        Ok(self
            .find_open_pr(cwd, head_branch)
            .await?
            .into_iter()
            .collect())
    }

    async fn create_pr(
        &self,
        cwd: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError>;
}

/// Target admitted by the host using authoritative fork-parent metadata.
#[derive(Debug, Clone)]
pub struct ValidatedForkTarget {
    pub remote: String,
    pub primary_remote: String,
    pub parent: String,
    pub fork: String,
}

/// Input to [`run_stacked_action`] (v1 `GitRunStackedActionInput`, `git.ts:126-136`).
#[derive(Debug, Clone)]
pub struct StackedActionInput {
    pub cwd: PathBuf,
    pub action: GitStackedAction,
    pub commit_message: Option<String>,
    pub feature_branch: bool,
    pub branch_name: Option<String>,
    pub file_paths: Option<Vec<String>>,
    pub pr_title: Option<String>,
    pub pr_body: Option<String>,
    pub pr_base_branch: Option<String>,
    pub pr_template_path: Option<String>,
    pub pr_target_parent: bool,
    pub validated_fork_target: Option<ValidatedForkTarget>,
    pub pr_draft: bool,
}

/// Inputs governing generated Git text for one action.
#[derive(Debug, Clone)]
pub struct GitTextOptions {
    pub style: goat2_contracts::SourceControlWritingStyle,
    pub custom_instructions: String,
    pub follow_templates: bool,
    pub thread_context: Option<String>,
    pub provider_kind: GitTemplateProvider,
    pub claude_writer: bool,
    /// Optional cooperative cancellation token wired into `git push` and pre-push remote fetches.
    pub cancel: Option<goat2_host_kit::cancel::CancellationToken>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GitTemplateProvider {
    #[default]
    Github,
    Gitlab,
    AzureDevops,
    Forgejo,
    None,
}

impl Default for GitTextOptions {
    fn default() -> Self {
        Self {
            style: Default::default(),
            custom_instructions: String::new(),
            follow_templates: true,
            thread_context: None,
            provider_kind: GitTemplateProvider::Github,
            claude_writer: false,
            cancel: None,
        }
    }
}

/// Input to [`create_branch`].
#[derive(Debug, Clone)]
pub struct CreateBranchInput {
    pub cwd: PathBuf,
    pub branch: String,
    pub start_point: Option<String>,
    pub checkout: bool,
}

/// Input to [`checkout_branch`].
#[derive(Debug, Clone)]
pub struct CheckoutBranchInput {
    pub cwd: PathBuf,
    pub branch: String,
}

/// Input to [`delete_branch`].
#[derive(Debug, Clone)]
pub struct DeleteBranchInput {
    pub cwd: PathBuf,
    pub branch: String,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitActionError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    Precondition(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    GitFailed(String),
    #[error("{0}")]
    Cancelled(String),
    #[error("{0}")]
    LockedFile(LockedFileError),
    #[error("{0}")]
    ForgeFailed(String),
}

/// Structured outcome when [`run_stacked_action`] fails, preserving whether any repository
/// mutation occurred and every completed step so callers can invalidate caches and surface
/// partial-failure progress safely.
#[derive(Debug, Clone)]
pub struct GitActionFailure {
    pub error: GitActionError,
    pub mutated: bool,
    pub branch: GitBranchStep,
    pub commit: GitCommitStep,
    pub push: GitPushStep,
    pub pr: GitPrStep,
}

impl GitActionFailure {
    fn pre_mutation(error: GitActionError) -> Self {
        Self {
            error,
            mutated: false,
            branch: GitBranchStep {
                status: GitBranchStepStatus::SkippedNotRequested,
                name: None,
            },
            commit: GitCommitStep {
                status: GitCommitStepStatus::SkippedNotRequested,
                commit_sha: None,
                subject: None,
            },
            push: GitPushStep {
                status: GitPushStepStatus::SkippedNotRequested,
                branch: None,
                upstream_branch: None,
                set_upstream: None,
            },
            pr: GitPrStep {
                status: GitPrStepStatus::SkippedNotRequested,
                url: None,
                number: None,
                base_branch: None,
                head_branch: None,
                title: None,
                summary: None,
            },
        }
    }
}

fn non_interactive_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.push(("LANGUAGE".to_owned(), "C".to_owned()));
    env.push(("LC_ALL".to_owned(), "C".to_owned()));
    env
}

fn non_repo_status() -> GitStatusResult {
    GitStatusResult {
        is_repo: false,
        source_control_provider: None,
        has_primary_remote: false,
        repository_parent: None,
        repository_parent_remote: None,
        publish_pending: None,
        is_default_ref: false,
        ref_name: None,
        upstream_ref: None,
        has_upstream: false,
        ahead_count: 0,
        behind_count: 0,
        ahead_of_default_count: 0,
        has_working_tree_changes: false,
        working_tree: GitWorkingTreeStatus::default(),
        pr_templates: None,
        branch_changes: None,
        pr: None,
    }
}

fn is_non_repository_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("not a git repository")
        || lower.contains("gitfile does not point to a valid repository")
        || lower.contains("must be run in a work tree")
}

fn is_unborn_head_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("ambiguous argument 'head'")
        || lower.contains("bad revision 'head'")
        || lower.contains("needed a single revision")
}

fn map_git_error(err: GitCommandError) -> GitActionError {
    if err.reason == crate::worktree::git::GitFailureReason::Cancelled {
        GitActionError::Cancelled(err.detail)
    } else {
        GitActionError::GitFailed(err.detail)
    }
}

fn validate_ref_name(name: &str, label: &str) -> Result<(), GitActionError> {
    if name.is_empty()
        || name.starts_with('-')
        || name.trim() != name
        || name.chars().any(char::is_control)
        || name.contains("..")
        || name.contains("@{")
        || name.contains('\0')
    {
        return Err(GitActionError::InvalidRequest(format!(
            "Invalid {label} name."
        )));
    }
    Ok(())
}

fn validate_file_path(path: &str) -> Result<(), GitActionError> {
    if path.is_empty() || path.starts_with('-') || path.starts_with(":(") || path.contains('\0') {
        return Err(GitActionError::InvalidRequest(
            "Invalid file path for commit staging.".to_owned(),
        ));
    }
    let p = Path::new(path);
    // `is_absolute` alone misses Windows `/x` and `\x` (rooted, no drive: the current drive's
    // root), so any root or prefix component is refused.
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(GitActionError::InvalidRequest(
            "Commit file paths must be relative to the repository.".to_owned(),
        ));
    }
    Ok(())
}

/// Resolve the canonical shared Git directory for per-repository write serialization
/// (v1 `GitWorkflowService.ts:200-212`, `apps/forge-helper/src/host/git.ts:74-84`).
pub async fn resolve_common_dir(git: &Git, cwd: &Path) -> Result<Option<PathBuf>, GitActionError> {
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Ok(None);
    }
    let out = git
        .run(
            "git_actions.common_dir",
            cwd,
            &["rev-parse", "--git-common-dir"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !out.success() {
        if is_non_repository_stderr(&out.stderr) {
            return Ok(None);
        }
        return Err(GitActionError::GitFailed(
            "Could not resolve Git repository directory.".to_owned(),
        ));
    }
    let raw = out.stdout.trim_end_matches(['\r', '\n']);
    if raw.is_empty() {
        return Ok(None);
    }
    let resolved = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        cwd.join(raw)
    };
    Ok(Some(std::fs::canonicalize(&resolved).unwrap_or(resolved)))
}

async fn resolve_repo_root(git: &Git, cwd: &Path) -> Result<PathBuf, GitActionError> {
    let out = git
        .run(
            "git_actions.toplevel",
            cwd,
            &["rev-parse", "--show-toplevel"],
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    let raw = out.stdout.trim_end_matches(['\r', '\n']);
    if raw.is_empty() {
        return Err(GitActionError::Precondition(
            "Could not resolve repository root.".to_owned(),
        ));
    }
    Ok(PathBuf::from(raw))
}

/// Reject partial commits while a merge, cherry-pick, or revert is in progress
/// (v1 @ 064e2b2814d `GitVcsDriverCore.ts:1840-1892`: state files, reftable operation refs and an
/// open `sequencer/`, see [`partial_commit::in_progress_operation`]).
async fn check_no_partial_commit_conflict_state(
    git: &Git,
    cwd: &Path,
) -> Result<(), GitActionError> {
    if let Some(label) = partial_commit::in_progress_operation(git, cwd).await? {
        return Err(GitActionError::Precondition(format!(
            "Cannot commit selected files during a {label}. Commit all files to finish the {label}."
        )));
    }
    Ok(())
}

fn parse_branch_ab(value: &str) -> (u32, u32) {
    let mut parts = value.split_whitespace();
    let ahead = parts
        .next()
        .and_then(|s| s.strip_prefix('+'))
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let behind = parts
        .next()
        .and_then(|s| s.strip_prefix('-'))
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    (ahead, behind)
}

fn parse_porcelain_path(record: &str) -> Option<&str> {
    if let Some(rest) = record.strip_prefix("? ") {
        return (!rest.is_empty()).then_some(rest);
    }
    if record.starts_with("1 ") {
        // 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
        let mut iter = record.splitn(9, ' ');
        let path = iter.nth(8)?;
        return (!path.is_empty()).then_some(path);
    }
    if record.starts_with("2 ") {
        // 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>
        let mut iter = record.splitn(10, ' ');
        let path = iter.nth(9)?;
        return (!path.is_empty()).then_some(path);
    }
    if record.starts_with("u ") {
        // u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>
        let mut iter = record.splitn(11, ' ');
        let path = iter.nth(10)?;
        return (!path.is_empty()).then_some(path);
    }
    None
}

/// Parse `git diff-* --numstat -z` output (v1 `parseReviewNumstat`, `GitVcsDriverCore.ts:2115`).
fn parse_numstat_z(stdout: &str) -> BTreeMap<String, (u32, u32)> {
    let mut counts: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let records: Vec<&str> = stdout.split('\0').collect();
    let mut i = 0;
    while i < records.len() {
        let rec = records[i];
        i += 1;
        if rec.is_empty() {
            continue;
        }
        let mut parts = rec.splitn(3, '\t');
        let (Some(add_s), Some(del_s), Some(path_part)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let add = add_s.parse::<u32>().unwrap_or(0);
        let del = del_s.parse::<u32>().unwrap_or(0);
        let path = if path_part.is_empty() {
            let _old = records.get(i).copied();
            let new = records.get(i + 1).copied();
            i += 2;
            match new {
                Some(p) if !p.is_empty() => p.to_owned(),
                _ => continue,
            }
        } else {
            path_part.to_owned()
        };
        let entry = counts.entry(path).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(add);
        entry.1 = entry.1.saturating_add(del);
    }
    counts
}

async fn resolve_default_branch(git: &Git, cwd: &Path) -> Option<String> {
    let remotes = list_remotes(git, cwd).await.ok()?;
    crate::worktree::default_branch::resolve_primary_default_branch(git, cwd, &remotes)
        .await
        .ok()
        .flatten()
}

pub(crate) async fn list_remotes(git: &Git, cwd: &Path) -> Result<Vec<String>, GitActionError> {
    let out = git
        .run(
            "git_actions.remotes",
            cwd,
            &["remote"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !out.success() || out.stdout_truncated || out.stdout_unfinished {
        return Err(GitActionError::GitFailed(
            "Could not list Git remotes.".into(),
        ));
    }
    Ok(out
        .stdout
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

async fn resolve_primary_remote(git: &Git, cwd: &Path) -> Result<Option<String>, GitActionError> {
    let remotes = list_remotes(git, cwd).await?;
    Ok(crate::worktree::default_branch::resolve_primary_remote(&remotes).map(str::to_owned))
}

/// Read bounded GitHub templates from the same base tree used by PR creation.
pub async fn read_pr_template_choices(
    git: &Git,
    cwd: &Path,
    requested_base: Option<&str>,
) -> Result<Vec<[String; 2]>, GitActionError> {
    read_pr_template_choices_with_remote(git, cwd, requested_base, None).await
}

/// Read templates from a specific, already verified base remote when targeting a fork parent.
pub async fn read_pr_template_choices_with_remote(
    git: &Git,
    cwd: &Path,
    requested_base: Option<&str>,
    selected_remote: Option<&str>,
) -> Result<Vec<[String; 2]>, GitActionError> {
    let root = ensure_repo_root(git, cwd).await?;
    let remote = match selected_remote {
        Some(remote) => {
            validate_ref_name(remote, "remote")?;
            Some(remote.to_owned())
        }
        None => resolve_primary_remote(git, &root).await?,
    };
    let base = match (requested_base, selected_remote) {
        (Some(base), _) => base.to_owned(),
        (None, Some(remote)) => resolve_remote_default_branch(git, &root, remote).await?,
        (None, None) => resolve_default_branch(git, &root)
            .await
            .unwrap_or_else(|| "main".to_owned()),
    };
    validate_ref_name(&base, "base branch")?;
    let remote_ref = remote.map(|remote| format!("refs/remotes/{remote}/{base}"));
    let base_ref = if let Some(reference) = remote_ref {
        let output = git
            .run(
                "git_actions.template_base_ref",
                &root,
                &["show-ref", "--verify", "--quiet", &reference],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)?;
        if output.success() {
            reference
        } else if requested_base.is_none() && selected_remote.is_none() {
            base
        } else {
            return Err(GitActionError::Precondition(
                "The selected base branch does not exist on the remote.".into(),
            ));
        }
    } else if requested_base.is_none() {
        base
    } else {
        return Err(GitActionError::Precondition(
            "Cannot verify the base branch without a git remote.".into(),
        ));
    };
    Ok(text_context::list_pr_templates(git, &root, &base_ref)
        .await?
        .into_iter()
        .map(|(path, body)| [path, body])
        .collect())
}

async fn resolve_remote_default_branch(
    git: &Git,
    cwd: &Path,
    remote: &str,
) -> Result<String, GitActionError> {
    let head = format!("refs/remotes/{remote}/HEAD");
    let resolved = git
        .stdout(
            "fork parent default branch",
            cwd,
            &["symbolic-ref", "--quiet", "--short", &head],
        )
        .await
        .map_err(|_| {
            GitActionError::Precondition(
                "Fetch the parent remote and select its default branch.".into(),
            )
        })?;
    resolved
        .strip_prefix(&format!("{remote}/"))
        .filter(|branch| !branch.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            GitActionError::Precondition("Could not resolve the parent default branch.".into())
        })
}

/// Maximum number of tracked paths and total argument bytes passed as literal pathspecs to
/// `git diff-index`. Above either threshold we fall back to an unscoped `diff-index HEAD --` to
/// stay well within OS `ARG_MAX` and Windows `CreateProcess` (32,767-char) command-line limits.
const MAX_SCOPED_DIFF_INDEX_PATHS: usize = 256;
const MAX_SCOPED_DIFF_INDEX_BYTES: usize = 16 * 1024;

pub fn should_scope_diff_index(paths: &BTreeSet<String>) -> bool {
    if paths.is_empty() || paths.len() > MAX_SCOPED_DIFF_INDEX_PATHS {
        return false;
    }
    let mut total_bytes: usize = 0;
    for path in paths {
        total_bytes = total_bytes.saturating_add(path.len()).saturating_add(3);
        if total_bytes > MAX_SCOPED_DIFF_INDEX_BYTES {
            return false;
        }
    }
    true
}

/// Split a custom commit message into `(subject, body)` (v1 `parseCustomCommitMessage`,
/// `GitManager.ts:2057-2075`).
fn parse_commit_message(message: &str) -> Result<(String, String), GitActionError> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(GitActionError::InvalidRequest(
            "Commit message cannot be empty.".to_owned(),
        ));
    }
    let mut lines = trimmed.lines();
    let subject = lines.next().unwrap_or("").trim().to_owned();
    if subject.is_empty() {
        return Err(GitActionError::InvalidRequest(
            "Commit message subject cannot be empty.".to_owned(),
        ));
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
    Ok((subject, body))
}

async fn read_config_value(git: &Git, cwd: &Path, key: &str) -> Option<String> {
    let out = git
        .run(
            "git_actions.config_get",
            cwd,
            &["config", "--get", "--", key],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if out.success() {
        let trimmed = out.stdout.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    } else {
        None
    }
}

async fn record_pushed_upstream(
    git: &Git,
    cwd: &Path,
    branch: &str,
    remote: &str,
    publish_branch: &str,
) -> Result<bool, GitActionError> {
    let remote_key = format!("branch.{branch}.remote");
    let merge_key = format!("branch.{branch}.merge");
    let desired_merge = format!("refs/heads/{publish_branch}");
    let prev_remote = read_config_value(git, cwd, &remote_key).await;
    let prev_merge = read_config_value(git, cwd, &merge_key).await;
    if prev_remote.as_deref() == Some(remote)
        && prev_merge.as_deref() == Some(desired_merge.as_str())
    {
        return Ok(false);
    }
    for (key, value) in [(&remote_key, remote), (&merge_key, desired_merge.as_str())] {
        git_config::write(
            git,
            "git_actions.record_upstream",
            cwd,
            &["config", "--", key, value],
            || GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
            // The branch was pushed there, whatever the key held.
            || async { true },
        )
        .await
        .map_err(map_git_error)?;
    }
    Ok(true)
}

async fn fork_remote_identity_and_url(
    git: &Git,
    cwd: &Path,
    remote: &str,
    push: bool,
) -> Result<(String, String), GitActionError> {
    let args = if push {
        vec!["remote", "get-url", "--push", "--all", "--", remote]
    } else {
        vec!["remote", "get-url", "--", remote]
    };
    let output = git
        .stdout("fork remote identity", cwd, &args)
        .await
        .map_err(|_| {
            GitActionError::Precondition("Could not resolve the fork or parent remote.".into())
        })?;
    let mut lines = output.lines();
    let first = lines.next().unwrap_or("");
    if lines.next().is_some() {
        return Err(GitActionError::Precondition(
            "The fork push remote must have exactly one push URL.".into(),
        ));
    }
    let (host, repository) = super::host::parse_origin(first).ok_or_else(|| {
        GitActionError::Precondition(
            "The fork or parent remote is not a supported repository URL.".into(),
        )
    })?;
    Ok((format!("{host}/{repository}"), first.to_owned()))
}

async fn fork_remote_identity(
    git: &Git,
    cwd: &Path,
    remote: &str,
    push: bool,
) -> Result<String, GitActionError> {
    fork_remote_identity_and_url(git, cwd, remote, push)
        .await
        .map(|(identity, _)| identity)
}

async fn validate_fork_remotes(
    git: &Git,
    cwd: &Path,
    target: &ValidatedForkTarget,
) -> Result<(), GitActionError> {
    let primary = resolve_primary_remote(git, cwd)
        .await?
        .ok_or_else(|| GitActionError::Precondition("Could not resolve the fork remote.".into()))?;
    if primary != target.primary_remote
        || !fork_remote_identity(git, cwd, &primary, false)
            .await?
            .eq_ignore_ascii_case(&target.fork)
    {
        return Err(GitActionError::Precondition(
            "The fork remote changed. Refresh and try again.".into(),
        ));
    }
    let base = fork_remote_identity(git, cwd, &target.remote, false).await?;
    if !base.eq_ignore_ascii_case(&target.parent) {
        return Err(GitActionError::Precondition(
            "The parent remote changed. Refresh and try again.".into(),
        ));
    }
    Ok(())
}

async fn validate_fork_create(
    git: &Git,
    cwd: &Path,
    target: &ValidatedForkTarget,
    head_remote: &str,
) -> Result<(), GitActionError> {
    validate_fork_remotes(git, cwd, target).await?;
    if !fork_remote_identity(git, cwd, head_remote, true)
        .await?
        .eq_ignore_ascii_case(&target.fork)
    {
        return Err(GitActionError::Precondition(
            "The fork push remote changed. Refresh and try again.".into(),
        ));
    }
    Ok(())
}

async fn validate_fork_destination(
    git: &Git,
    cwd: &Path,
    target: &ValidatedForkTarget,
    branch: &str,
    has_upstream: bool,
) -> Result<push::PinnedDestination, GitActionError> {
    validate_fork_remotes(git, cwd, target).await?;
    let destination = push::destination(git, cwd, branch, has_upstream)
        .await
        .ok_or_else(|| {
            GitActionError::Precondition("Could not resolve the fork push destination.".into())
        })?;
    let (head, push_url) =
        fork_remote_identity_and_url(git, cwd, &destination.remote, true).await?;
    if !head.eq_ignore_ascii_case(&target.fork) {
        return Err(GitActionError::Precondition("The push destination is not the selected fork. Configure the fork push remote and try again.".into()));
    }
    Ok(push::PinnedDestination {
        destination,
        push_url,
    })
}

mod partial_commit;
pub use partial_commit::{LockedFileError, LockedFileErrorKind, classify_locked_file_error};
#[cfg(test)]
mod partial_commit_tests;
#[cfg(all(test, unix))]
pub(crate) mod vault_index_tests;
