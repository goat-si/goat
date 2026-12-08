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

use async_trait::async_trait;
use goat2_contracts::{
    GitActionProgressEvent, GitActionProgressPhase, GitActionResult, GitBranchStep,
    GitBranchStepStatus, GitCheckoutBranchResult, GitCommitStep, GitCommitStepStatus,
    GitCreateBranchResult, GitDeleteBranchResult, GitInitResult, GitPrStep, GitPrStepStatus,
    GitPushStep, GitPushStepStatus, GitStackedAction, GitStatusFile, GitStatusResult,
    GitWorkingTreeStatus, PullRequestSummary,
};

use crate::worktree::git::{Git, GitCommandError, GitOptions, NON_INTERACTIVE_ENV, QUICK_TIMEOUT};

mod branch_changes;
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
    /// Pinned target identity when a fork parent was explicitly selected.
    pub expected_base_repository: Option<String>,
    pub expected_head_repository: Option<String>,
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
    GitActionError::GitFailed(err.detail)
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
    let base = match requested_base {
        Some(base) => base.to_owned(),
        None if selected_remote.is_some() => {
            let remote = remote.as_deref().expect("selected remote exists");
            resolve_remote_default_branch(git, &root, remote).await?
        }
        None => resolve_default_branch(git, &root)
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
        git.run(
            "git_actions.record_upstream",
            cwd,
            &["config", "--", key, value],
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    }
    Ok(true)
}

/// Run a stacked local Git action (`commit`, `push`, `create_pr`, `commit_push`, `commit_push_pr`),
/// matching v1 `GitManager.runStackedAction` (`GitManager.ts:2955-3150`).
///
/// All pre-mutation preconditions (commit message, feature-branch validity & dirty tree,
/// selective-staging merge/cherry-pick/revert state, remote existence, `head != base`, and forge
/// readiness) are validated BEFORE any repository mutation occurs.
pub async fn run_stacked_action(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    input: StackedActionInput,
) -> Result<GitActionResult, GitActionFailure> {
    run_stacked_action_with_text(git, pr_driver, None, input).await
}

pub async fn run_stacked_action_with_text(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    text: Option<&dyn text_generation::GitTextGenerator>,
    input: StackedActionInput,
) -> Result<GitActionResult, GitActionFailure> {
    run_stacked_action_with_text_options(git, pr_driver, text, input, &GitTextOptions::default())
        .await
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

pub async fn run_stacked_action_with_text_options(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    text: Option<&dyn text_generation::GitTextGenerator>,
    mut input: StackedActionInput,
    options: &GitTextOptions,
) -> Result<GitActionResult, GitActionFailure> {
    let cwd = &input.cwd;
    if !cwd.is_absolute() {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::InvalidRequest("cwd must be an absolute path.".to_owned()),
        ));
    }

    let initial = read_git_status(git, cwd)
        .await
        .map_err(GitActionFailure::pre_mutation)?;
    if !initial.is_repo {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::Precondition("The selected folder is not a Git repository.".to_owned()),
        ));
    }
    let repo_root = resolve_repo_root(git, cwd)
        .await
        .map_err(GitActionFailure::pre_mutation)?;

    let wants_commit = matches!(
        input.action,
        GitStackedAction::Commit | GitStackedAction::CommitPush | GitStackedAction::CommitPushPr
    );
    // GitManager.ts:2793-2813 @ 064e2b2814d: always check the destination for
    // CreatePr, because a locally current upstream may have changed remotely.
    let wants_push = matches!(
        input.action,
        GitStackedAction::Push
            | GitStackedAction::CommitPush
            | GitStackedAction::CommitPushPr
            | GitStackedAction::CreatePr
    );
    let wants_pr = matches!(
        input.action,
        GitStackedAction::CreatePr | GitStackedAction::CommitPushPr
    );

    // -------------------- Pre-mutation validation (zero repo side effects) --------------------
    // v1 GitManager.ts:2974-2980
    if input.feature_branch && !wants_commit {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::InvalidRequest(
                "Feature-branch checkout is only supported for commit actions.".to_owned(),
            ),
        ));
    }
    // v1 GitManager.ts:2993-3006
    if !input.feature_branch && wants_push && initial.ref_name.is_none() {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::Precondition("Cannot push from detached HEAD.".to_owned()),
        ));
    }
    if !input.feature_branch && wants_pr && initial.ref_name.is_none() {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::Precondition(
                "Cannot create a pull request from detached HEAD.".to_owned(),
            ),
        ));
    }

    if let Some(paths) = &input.file_paths {
        if paths.is_empty() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::InvalidRequest(
                    "filePaths must be non-empty when provided.".to_owned(),
                ),
            ));
        }
        for path in paths {
            validate_file_path(path).map_err(GitActionFailure::pre_mutation)?;
        }
    }
    if let Some(base) = &input.pr_base_branch {
        validate_ref_name(base, "base branch").map_err(GitActionFailure::pre_mutation)?;
    }

    let mut action_started = false;
    let action_kind = input.action;
    let action_feature_branch = input.feature_branch;
    let mut ensure_action_started = || {
        if !action_started {
            action_started = true;
            progress::emit(GitActionProgressEvent::ActionStarted {
                phases: progress::phases_for_action(action_kind, action_feature_branch),
            });
        }
    };

    // v1 GitManager.ts:1770-1823,2746-2781 @ 064e2b2814d: resolve one suggestion
    // before checkout, and derive a branch from a custom subject without a provider.
    let needs_branch = input.feature_branch
        && input
            .branch_name
            .as_deref()
            .is_none_or(|s| s.trim().is_empty());
    let needs_message = input
        .commit_message
        .as_deref()
        .is_none_or(|s| s.trim().is_empty());
    let mut branch_phase_announced = false;
    let mut skip_selected_commit = false;
    if wants_commit
        && initial.has_working_tree_changes
        && (needs_branch || (needs_message && text.is_some()))
    {
        if input.file_paths.is_some() {
            check_no_partial_commit_conflict_state(git, &repo_root)
                .await
                .map_err(GitActionFailure::pre_mutation)?;
        }
        let mut preferred = None;
        if needs_message {
            if let Some(generator) = text {
                ensure_action_started();
                if input.feature_branch {
                    branch_phase_announced = true;
                    progress::emit(GitActionProgressEvent::PhaseStarted {
                        phase: GitActionProgressPhase::Branch,
                        label: "Preparing feature branch...".to_owned(),
                    });
                } else {
                    progress::emit(GitActionProgressEvent::PhaseStarted {
                        phase: GitActionProgressPhase::Commit,
                        label: "Generating commit message...".to_owned(),
                    });
                }
                let context = text_context::prepare_commit_context(
                    git,
                    &repo_root,
                    input.file_paths.as_deref(),
                )
                .await
                .map_err(GitActionFailure::pre_mutation)?;
                if let Some(context) = context {
                    let examples = if options.style
                        == goat2_contracts::SourceControlWritingStyle::RepoConventions
                    {
                        text_context::read_style_examples_for_writer(
                            git,
                            &repo_root,
                            options.claude_writer,
                        )
                        .await
                    } else {
                        String::new()
                    };
                    let suggestion = text_generation::generate_commit(
                        generator,
                        &repo_root,
                        initial.ref_name.as_deref(),
                        &context.summary,
                        &context.patch,
                        needs_branch,
                        &text_generation::writing_policy(options, false, &examples),
                    )
                    .await
                    .map_err(GitActionFailure::pre_mutation)?;
                    preferred = suggestion.branch;
                    input.commit_message = Some(text_generation::format_commit_message(
                        &suggestion.subject,
                        &suggestion.body,
                    ));
                } else if input.feature_branch {
                    return Err(GitActionFailure::pre_mutation(
                        GitActionError::Precondition("No selected changes to commit.".into()),
                    ));
                } else {
                    // v1 GitManager.ts:1854-1863: no selected changes skips the commit.
                    skip_selected_commit = true;
                }
            }
        } else if needs_branch {
            text_context::prepare_commit_context(git, &repo_root, input.file_paths.as_deref())
                .await
                .map_err(GitActionFailure::pre_mutation)?
                .ok_or_else(|| {
                    GitActionFailure::pre_mutation(GitActionError::Precondition(
                        "No selected changes to commit.".into(),
                    ))
                })?;
            let (subject, _) =
                parse_commit_message(input.commit_message.as_deref().unwrap_or_default())
                    .map_err(GitActionFailure::pre_mutation)?;
            preferred = Some(text_generation::sanitize_feature_branch_name(&subject));
        }
        if needs_branch && let Some(preferred) = preferred {
            let output = git
                .run(
                    "git_actions.local_branches",
                    &repo_root,
                    &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"],
                    GitOptions {
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
                .map_err(GitActionFailure::pre_mutation)?;
            crate::worktree::git::complete("git_actions.local_branches", &repo_root, &output)
                .map_err(map_git_error)
                .map_err(GitActionFailure::pre_mutation)?;
            let existing = output.stdout.lines().map(str::to_owned).collect::<Vec<_>>();
            input.branch_name = Some(text_generation::resolve_auto_feature_branch_name(
                &existing, &preferred,
            ));
        }
    }

    // Validate feature-branch preconditions before mutating.
    let validated_feature_branch = if input.feature_branch {
        if !initial.has_working_tree_changes {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::Precondition(
                    "No working tree changes to commit on a new feature branch.".to_owned(),
                ),
            ));
        }
        let name = input
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::InvalidRequest(
                    "branchName is required when featureBranch is true.".to_owned(),
                ))
            })?;
        validate_ref_name(name, "branch").map_err(GitActionFailure::pre_mutation)?;
        let check = git
            .run(
                "git_actions.check_ref_format",
                &repo_root,
                &["check-ref-format", "--branch", name],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)
            .map_err(GitActionFailure::pre_mutation)?;
        if !check.success() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::InvalidRequest("Invalid Git branch name.".to_owned()),
            ));
        }
        let exists = git
            .run(
                "git_actions.check_branch_exists",
                &repo_root,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{name}"),
                ],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)
            .map_err(GitActionFailure::pre_mutation)?;
        if exists.success() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::Precondition(format!("Branch '{name}' already exists.")),
            ));
        }
        Some(name.to_owned())
    } else {
        None
    };

    // Validate commit message & selective-staging merge/cherry-pick/revert state BEFORE mutating.
    let parsed_commit_message =
        if wants_commit && initial.has_working_tree_changes && !skip_selected_commit {
            let raw_msg = input.commit_message.as_deref().ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::InvalidRequest(
                    "commitMessage is required when committing working tree changes.".to_owned(),
                ))
            })?;
            let parsed = parse_commit_message(raw_msg).map_err(GitActionFailure::pre_mutation)?;
            if input.file_paths.is_some() {
                check_no_partial_commit_conflict_state(git, &repo_root)
                    .await
                    .map_err(GitActionFailure::pre_mutation)?;
            }
            Some(parsed)
        } else {
            None
        };

    // Validate remote availability before mutating when a push will be required.
    if wants_push && (!initial.has_upstream || input.feature_branch) {
        let remote = resolve_primary_remote(git, &repo_root)
            .await
            .map_err(GitActionFailure::pre_mutation)?;
        if remote.is_none() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::Precondition(
                    "Cannot push because no git remote is configured for this repository."
                        .to_owned(),
                ),
            ));
        }
    }

    // Validate PR target branch (`ensurePrHeadIsNotBase`) & forge readiness BEFORE mutating.
    let resolved_pr_base = if wants_pr {
        let target_head = validated_feature_branch
            .as_deref()
            .or(initial.ref_name.as_deref())
            .ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::Precondition(
                    "Cannot create a pull request from detached HEAD.".to_owned(),
                ))
            })?;
        let target = if input.pr_target_parent {
            Some(input.validated_fork_target.as_ref().ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::Precondition(
                    "The fork parent was not verified.".into(),
                ))
            })?)
        } else {
            None
        };
        let remote = if let Some(target) = target {
            validate_fork_destination(
                git,
                &repo_root,
                target,
                target_head,
                !input.feature_branch && initial.has_upstream,
            )
            .await
            .map_err(GitActionFailure::pre_mutation)?;
            target.remote.clone()
        } else {
            resolve_primary_remote(git, &repo_root)
                .await
                .map_err(GitActionFailure::pre_mutation)?
                .ok_or_else(|| {
                    GitActionFailure::pre_mutation(GitActionError::Precondition(
                        "Cannot create a pull request without a git remote.".into(),
                    ))
                })?
        };
        let base_branch = match &input.pr_base_branch {
            Some(base) => base.clone(),
            None if target.is_some() => resolve_remote_default_branch(git, &repo_root, &remote)
                .await
                .map_err(GitActionFailure::pre_mutation)?,
            None => resolve_default_branch(git, &repo_root)
                .await
                .unwrap_or_else(|| "main".to_owned()),
        };
        validate_ref_name(&base_branch, "base branch").map_err(GitActionFailure::pre_mutation)?;
        if target_head == base_branch && target.is_none() {
            return Err(GitActionFailure::pre_mutation(GitActionError::Precondition("Cannot create a pull request when the head branch is the same as the base branch.".into())));
        }
        if input.pr_base_branch.is_some() || target.is_some() {
            let remote_ref = format!("refs/remotes/{remote}/{base_branch}");
            let result = git
                .run(
                    "git_actions.validate_pr_base_ref",
                    &repo_root,
                    &["show-ref", "--verify", "--quiet", &remote_ref],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
                .map_err(GitActionFailure::pre_mutation)?;
            if !result.success() {
                return Err(GitActionFailure::pre_mutation(GitActionError::Precondition("The selected base branch does not exist on the remote. Fetch the remote and try again.".into())));
            }
        }
        pr_driver
            .check_ready_for_base(&repo_root, &remote)
            .await
            .map_err(GitActionFailure::pre_mutation)?;
        Some((base_branch, remote))
    } else {
        None
    };

    let selected_pr_template = if let Some(path) = input.pr_template_path.as_deref() {
        if !wants_pr {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::InvalidRequest(
                    "A pull request template can only be selected for a create action.".into(),
                ),
            ));
        }
        let choices = if input.pr_target_parent {
            let (base, remote) = resolved_pr_base
                .as_ref()
                .expect("PR base resolved before template selection");
            read_pr_template_choices_with_remote(git, &repo_root, Some(base), Some(remote)).await
        } else {
            read_pr_template_choices(git, &repo_root, input.pr_base_branch.as_deref()).await
        }
        .map_err(GitActionFailure::pre_mutation)?;
        Some(
            choices
                .into_iter()
                .find(|[name, _]| name == path)
                .map(|[_, body]| body)
                .ok_or_else(|| {
                    GitActionFailure::pre_mutation(GitActionError::InvalidRequest(
                        "The selected pull request template is not available in the base branch."
                            .into(),
                    ))
                })?,
        )
    } else {
        None
    };

    // Template discovery and text preparation are reads, but can take long enough for another
    // process to change a remote after the first admission check. Fence the first mutation too.
    if wants_pr && input.pr_target_parent {
        let target = input
            .validated_fork_target
            .as_ref()
            .expect("fork target verified during PR admission");
        let head = validated_feature_branch
            .as_deref()
            .or(initial.ref_name.as_deref())
            .expect("PR head validated during admission");
        validate_fork_destination(
            git,
            &repo_root,
            target,
            head,
            !input.feature_branch && initial.has_upstream,
        )
        .await
        .map_err(GitActionFailure::pre_mutation)?;
    }

    // -------------------- Mutating steps with partial-failure tracking --------------------
    ensure_action_started();
    let mut mutated = false;
    let mut branch_step = GitBranchStep {
        status: GitBranchStepStatus::SkippedNotRequested,
        name: None,
    };
    let mut commit_step = GitCommitStep {
        status: GitCommitStepStatus::SkippedNotRequested,
        commit_sha: None,
        subject: None,
    };
    let mut push_step = GitPushStep {
        status: GitPushStepStatus::SkippedNotRequested,
        branch: None,
        upstream_branch: None,
        set_upstream: None,
    };
    let mut pushed_head: Option<(String, String)> = None;
    let mut pr_step = GitPrStep {
        status: GitPrStepStatus::SkippedNotRequested,
        url: None,
        number: None,
        base_branch: None,
        head_branch: None,
        title: None,
        summary: None,
    };

    let fail = |error: GitActionError,
                mutated: bool,
                branch: &GitBranchStep,
                commit: &GitCommitStep,
                push: &GitPushStep,
                pr: &GitPrStep| {
        GitActionFailure {
            error,
            mutated,
            branch: branch.clone(),
            commit: commit.clone(),
            push: push.clone(),
            pr: pr.clone(),
        }
    };

    // Step 1: Optional feature branch creation (v1 GitManager.ts:3041-3060).
    if let Some(name) = validated_feature_branch {
        if !branch_phase_announced {
            progress::emit(GitActionProgressEvent::PhaseStarted {
                phase: GitActionProgressPhase::Branch,
                label: "Preparing feature branch...".to_owned(),
            });
        }
        mutated = true;
        if let Err(err) = trace2::run_git_with_hook_progress(
            git,
            "git_actions.checkout_feature_branch",
            &repo_root,
            &["checkout", "-b", name.as_str()],
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
            true,
        )
        .await
        .map_err(map_git_error)
        {
            return Err(fail(
                err,
                mutated,
                &branch_step,
                &commit_step,
                &push_step,
                &pr_step,
            ));
        }
        branch_step = GitBranchStep {
            status: GitBranchStepStatus::Created,
            name: Some(name),
        };
    }

    // Step 2: Commit (v1 GitVcsDriverCore.ts:2361-2430,2518-2553, GitManager.ts:2102-2211).
    if wants_commit && skip_selected_commit {
        commit_step = GitCommitStep {
            status: GitCommitStepStatus::SkippedNoChanges,
            commit_sha: None,
            subject: None,
        };
    } else if wants_commit {
        let current = match read_git_status(git, &repo_root).await {
            Ok(s) => s,
            Err(err) => {
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        };
        if !current.has_working_tree_changes {
            commit_step = GitCommitStep {
                status: GitCommitStepStatus::SkippedNoChanges,
                commit_sha: None,
                subject: None,
            };
        } else {
            let (subject, body) = match parsed_commit_message {
                Some(parsed) => parsed,
                None => {
                    let raw = input.commit_message.as_deref().unwrap_or("");
                    match parse_commit_message(raw) {
                        Ok(p) => p,
                        Err(err) => {
                            return Err(fail(
                                err,
                                mutated,
                                &branch_step,
                                &commit_step,
                                &push_step,
                                &pr_step,
                            ));
                        }
                    }
                }
            };
            mutated = true;
            progress::emit(GitActionProgressEvent::PhaseStarted {
                phase: GitActionProgressPhase::Commit,
                label: "Committing...".to_owned(),
            });
            // v1 @ 064e2b2814d GitVcsDriverCore.ts:1893-1903: a conflicted path outside the selection
            // keeps the index as it is (reset would drop its conflict stages) and the commit takes
            // only the selected paths (`commit --only`, :2041-2056).
            let mut keep_unselected_conflicts = false;
            if let Some(paths) = &input.file_paths {
                // Isolate selected paths from pre-staged index entries (v1 GitVcsDriverCore.ts:2412-2420).
                keep_unselected_conflicts =
                    match partial_commit::has_unselected_conflicts(git, &repo_root, paths).await {
                        Ok(keep) => keep,
                        Err(err) => {
                            return Err(fail(
                                err,
                                mutated,
                                &branch_step,
                                &commit_step,
                                &push_step,
                                &pr_step,
                            ));
                        }
                    };
                let has_head = git
                    .run(
                        "git_actions.has_head",
                        &repo_root,
                        &["rev-parse", "--verify", "--quiet", "HEAD"],
                        GitOptions {
                            allow_non_zero_exit: true,
                            env: non_interactive_env(),
                            timeout: Some(QUICK_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(map_git_error)
                    .map(|o| o.success());
                let has_head = match has_head {
                    Ok(v) => v,
                    Err(err) => {
                        return Err(fail(
                            err,
                            mutated,
                            &branch_step,
                            &commit_step,
                            &push_step,
                            &pr_step,
                        ));
                    }
                };
                let reset_args: &[&str] = if has_head {
                    &["reset", "--quiet"]
                } else {
                    &["read-tree", "--empty"]
                };
                if !keep_unselected_conflicts
                    && let Err(err) = git
                        .run(
                            "git_actions.reset_index_for_selected",
                            &repo_root,
                            reset_args,
                            GitOptions {
                                env: non_interactive_env(),
                                timeout: Some(QUICK_TIMEOUT),
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(map_git_error)
                {
                    return Err(fail(
                        err,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
                // Literal repo-top pathspecs over NUL-delimited stdin: zero pathspec magic evaluation.
                let nul_paths = paths.join("\0");
                if let Err(err) = git
                    .run(
                        "git_actions.stage_paths",
                        &repo_root,
                        &[
                            "--literal-pathspecs",
                            "add",
                            "-A",
                            "--pathspec-from-file=-",
                            "--pathspec-file-nul",
                        ],
                        GitOptions {
                            env: non_interactive_env(),
                            stdin: Some(nul_paths),
                            timeout: Some(QUICK_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(map_git_error)
                {
                    return Err(fail(
                        err,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
            } else if let Err(err) = git
                .run(
                    "git_actions.stage_all",
                    &repo_root,
                    &["add", "-A"],
                    GitOptions {
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            {
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }

            let staged = match git
                .run(
                    "git_actions.check_staged",
                    &repo_root,
                    &["diff", "--cached", "--quiet"],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            {
                Ok(out) => out,
                Err(err) => {
                    return Err(fail(
                        err,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
            };
            if staged.exit_code == Some(0) {
                commit_step = GitCommitStep {
                    status: GitCommitStepStatus::SkippedNoChanges,
                    commit_sha: None,
                    subject: None,
                };
            } else {
                let mut commit_args = vec!["commit", "-m", subject.as_str()];
                if !body.is_empty() {
                    commit_args.push("-m");
                    commit_args.push(body.as_str());
                }
                // v1 GitVcsDriverCore.ts:2041-2056: `--only` with NUL-delimited literal pathspecs.
                let only_paths = input
                    .file_paths
                    .as_ref()
                    .filter(|_| keep_unselected_conflicts)
                    .map(|paths| paths.join("\0"));
                if only_paths.is_some() {
                    commit_args.insert(0, "--literal-pathspecs");
                    commit_args.extend(["--only", "--pathspec-from-file=-", "--pathspec-file-nul"]);
                }
                if let Err(err) = trace2::run_git_with_hook_progress(
                    git,
                    "git_actions.commit",
                    &repo_root,
                    &commit_args,
                    GitOptions {
                        env: non_interactive_env(),
                        stdin: only_paths,
                        timeout: Some(COMMIT_TIMEOUT),
                        ..Default::default()
                    },
                    true,
                )
                .await
                .map_err(map_git_error)
                {
                    return Err(fail(
                        err,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
                let sha = match git
                    .stdout(
                        "git_actions.rev_parse_head",
                        &repo_root,
                        &["rev-parse", "HEAD"],
                    )
                    .await
                    .map_err(map_git_error)
                {
                    Ok(sha) => sha,
                    Err(err) => {
                        return Err(fail(
                            err,
                            mutated,
                            &branch_step,
                            &commit_step,
                            &push_step,
                            &pr_step,
                        ));
                    }
                };
                commit_step = GitCommitStep {
                    status: GitCommitStepStatus::Created,
                    commit_sha: Some(sha),
                    subject: Some(subject),
                };
            }
        }
    }

    // Step 3: Push (v1 GitVcsDriverCore.ts:2568-2710).
    if wants_push {
        progress::emit(GitActionProgressEvent::PhaseStarted {
            phase: GitActionProgressPhase::Push,
            label: "Pushing...".to_owned(),
        });
        let details = match read_git_status(git, &repo_root).await {
            Ok(d) => d,
            Err(err) => {
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        };
        let branch = match details
            .ref_name
            .clone()
            .or_else(|| branch_step.name.clone())
        {
            Some(b) => b,
            None => {
                return Err(fail(
                    GitActionError::Precondition("Cannot push from detached HEAD.".to_owned()),
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        };
        if let Err(err) = validate_ref_name(&branch, "branch") {
            return Err(fail(
                err,
                mutated,
                &branch_step,
                &commit_step,
                &push_step,
                &pr_step,
            ));
        }

        // v1 GitVcsDriverCore.ts:2161-2346 @ 064e2b2814d.
        // Conservatively mark an attempted push as mutated: it may have reached the remote
        // or preserved base configuration before an error was returned.
        let pinned_destination = if let Some(target) = input.validated_fork_target.as_ref() {
            match validate_fork_destination(git, &repo_root, target, &branch, details.has_upstream)
                .await
            {
                Ok(destination) => Some(destination),
                Err(error) => {
                    return Err(fail(
                        error,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
            }
        } else {
            None
        };
        match push::execute(
            git,
            &repo_root,
            &branch,
            &details,
            pinned_destination,
            input.validated_fork_target.as_ref(),
        )
        .await
        {
            Ok((step, remote, head)) => {
                if step.status == GitPushStepStatus::Pushed {
                    mutated = true;
                }
                push_step = step;
                pushed_head = Some((remote, head));
            }
            Err(failure) => {
                push_step.status = if failure.pushed {
                    GitPushStepStatus::Pushed
                } else {
                    GitPushStepStatus::Unknown("failed".to_owned())
                };
                if failure.pushed {
                    push_step.branch = Some(branch.clone());
                }
                return Err(fail(
                    failure.error,
                    true,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        }
    }

    // Step 4: Create or open existing PR (v1 GitManager.ts:2213-2347).
    if wants_pr {
        progress::emit(GitActionProgressEvent::PhaseStarted {
            phase: GitActionProgressPhase::Pr,
            label: "Preparing PR...".to_owned(),
        });
        let details = match read_git_status(git, &repo_root).await {
            Ok(d) => d,
            Err(err) => {
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        };
        let branch = match details.ref_name.or_else(|| branch_step.name.clone()) {
            Some(b) => b,
            None => {
                return Err(fail(
                    GitActionError::Precondition(
                        "Cannot create a pull request from detached HEAD.".to_owned(),
                    ),
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        };
        if let Err(err) = validate_ref_name(&branch, "branch") {
            return Err(fail(
                err,
                mutated,
                &branch_step,
                &commit_step,
                &push_step,
                &pr_step,
            ));
        }
        if !(details.has_upstream
            || input.validated_fork_target.is_some()
                && push_step.status == GitPushStepStatus::Pushed)
        {
            return Err(fail(
                GitActionError::Precondition(
                    "Current branch has not been pushed. Push before creating a PR.".to_owned(),
                ),
                mutated,
                &branch_step,
                &commit_step,
                &push_step,
                &pr_step,
            ));
        }

        let (base_branch, base_remote) =
            resolved_pr_base.expect("PR base resolved before mutation");
        let (head_remote, head_branch) = pushed_head.expect("PR head pushed before creation");
        if let Some(target) = input.validated_fork_target.as_ref()
            && let Err(err) = validate_fork_create(git, &repo_root, target, &head_remote).await
        {
            return Err(fail(
                err,
                mutated,
                &branch_step,
                &commit_step,
                &push_step,
                &pr_step,
            ));
        }
        let existing = match pr_driver
            .find_open_pr_for_base(
                &repo_root,
                &head_branch,
                &base_branch,
                &base_remote,
                &head_remote,
            )
            .await
        {
            Ok(v) => v,
            Err(err) => {
                pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
        };
        if let Some(existing) = existing {
            if input.validated_fork_target.as_ref().is_some_and(|target| {
                !format!("{}/{}", existing.host, existing.repository)
                    .eq_ignore_ascii_case(&target.parent)
            }) {
                return Err(fail(
                    GitActionError::Precondition(
                        "The existing pull request is not in the verified parent repository."
                            .into(),
                    ),
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
            pr_step = GitPrStep {
                status: GitPrStepStatus::OpenedExisting,
                url: Some(existing.url.clone()),
                number: Some(existing.number),
                base_branch: Some(existing.base_branch.clone()),
                head_branch: Some(existing.head_branch.clone()),
                title: Some(existing.title.clone()),
                summary: Some(existing),
            };
        } else {
            // v1 GitManager.ts:2022-2048 @ 064e2b2814d: use range and template
            // context when writing a new change request; generation errors propagate.
            let generated_pr = if let Some(generator) =
                text.filter(|_| input.pr_title.is_none() && input.pr_body.is_none())
            {
                progress::emit(GitActionProgressEvent::PhaseStarted {
                    phase: GitActionProgressPhase::Pr,
                    label: "Generating PR content...".to_owned(),
                });
                // Use the same remote for validation, generated context, and the forge target.
                let remote_base = format!("refs/remotes/{base_remote}/{base_branch}");
                let candidate = remote_base.as_str();
                let exists = git
                    .run(
                        "git_actions.pr_base_ref",
                        &repo_root,
                        &["rev-parse", "--verify", "--quiet", candidate],
                        GitOptions {
                            allow_non_zero_exit: true,
                            env: non_interactive_env(),
                            timeout: Some(QUICK_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(map_git_error);
                let base_ref = match exists {
                    Ok(output) if output.success() => candidate,
                    Ok(_) => base_branch.as_str(),
                    Err(err) => {
                        pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                        return Err(fail(
                            err,
                            mutated,
                            &branch_step,
                            &commit_step,
                            &push_step,
                            &pr_step,
                        ));
                    }
                };
                let range = match text_context::read_range_context(git, &repo_root, base_ref).await
                {
                    Ok(context) => context,
                    Err(err) => {
                        pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                        return Err(fail(
                            err,
                            mutated,
                            &branch_step,
                            &commit_step,
                            &push_step,
                            &pr_step,
                        ));
                    }
                };
                let template = if selected_pr_template.is_some() {
                    selected_pr_template.clone()
                } else if options.follow_templates {
                    text_context::read_provider_template(
                        git,
                        &repo_root,
                        base_ref,
                        options.provider_kind,
                    )
                    .await
                } else {
                    None
                };
                let (mut prompt, schema) = text_generation::pr_prompt(
                    &base_branch,
                    &branch,
                    &text_generation::limit_context(&range.commits, 20_000),
                    &text_generation::limit_context(&range.stat, 20_000),
                    &text_generation::limit_context(&range.patch, 60_000),
                    template.as_deref(),
                    options.thread_context.as_deref(),
                );
                let examples = if options.style
                    == goat2_contracts::SourceControlWritingStyle::RepoConventions
                {
                    text_context::read_style_examples_for_writer(
                        git,
                        &repo_root,
                        options.claude_writer,
                    )
                    .await
                } else {
                    String::new()
                };
                let policy = text_generation::writing_policy(options, true, &examples);
                text_generation::insert_policy(
                    &mut prompt,
                    &[
                        "\n\nRepository change request template:",
                        "\n\nBEGIN THREAD REFERENCE",
                        "\n\nBase branch:",
                    ],
                    &policy,
                );
                match text_generation::generate_pr(generator, &repo_root, prompt, schema).await {
                    Ok(result) => Some(result),
                    Err(err) => {
                        pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                        return Err(fail(
                            err,
                            mutated,
                            &branch_step,
                            &commit_step,
                            &push_step,
                            &pr_step,
                        ));
                    }
                }
            } else {
                None
            };
            let title = if let Some((title, _)) = &generated_pr {
                title.clone()
            } else if let Some(t) = input.pr_title {
                t
            } else if let Some(subject) = &commit_step.subject {
                subject.clone()
            } else {
                git.lenient(
                    "git_actions.pr_title_from_head",
                    &repo_root,
                    &["log", "-1", "--pretty=%s", "HEAD"],
                )
                .await
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| branch.clone())
            };
            let body = generated_pr
                .map(|(_, body)| body)
                .unwrap_or_else(|| input.pr_body.or(selected_pr_template).unwrap_or_default());
            if let Some(target) = input.validated_fork_target.as_ref()
                && let Err(err) = validate_fork_create(git, &repo_root, target, &head_remote).await
            {
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
            mutated = true;
            progress::emit(GitActionProgressEvent::PhaseStarted {
                phase: GitActionProgressPhase::Pr,
                label: "Creating pull request...".to_owned(),
            });
            let created = match pr_driver
                .create_pr(
                    &repo_root,
                    CreatePrInput {
                        head_branch: head_branch.clone(),
                        head_remote: head_remote.clone(),
                        base_branch: base_branch.clone(),
                        base_remote: base_remote.clone(),
                        expected_base_repository: input
                            .validated_fork_target
                            .as_ref()
                            .map(|target| target.parent.clone()),
                        expected_head_repository: input
                            .validated_fork_target
                            .as_ref()
                            .map(|target| target.fork.clone()),
                        title: title.clone(),
                        body,
                        draft: input.pr_draft,
                    },
                )
                .await
            {
                Ok(c) => c,
                Err(err) => {
                    pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                    return Err(fail(
                        err,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
            };
            pr_step = GitPrStep {
                status: GitPrStepStatus::Created,
                url: Some(created.url.clone()),
                number: Some(created.number),
                base_branch: Some(created.base_branch.clone()),
                head_branch: Some(created.head_branch.clone()),
                title: Some(created.title.clone()),
                summary: Some(created),
            };
        }
    }

    Ok(GitActionResult {
        action: input.action,
        branch: branch_step,
        commit: commit_step,
        push: push_step,
        pr: pr_step,
    })
}

// =========================================================================
// Git Branch Operations (create / checkout / delete with worktree safety)
// =========================================================================

pub(crate) async fn ensure_repo_root(git: &Git, cwd: &Path) -> Result<PathBuf, GitActionError> {
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Err(GitActionError::Precondition(
            "The selected folder is not a Git repository.".to_owned(),
        ));
    }
    let out = git
        .run(
            "git_actions.branch.toplevel",
            cwd,
            &["rev-parse", "--show-toplevel"],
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
            return Err(GitActionError::Precondition(
                "The selected folder is not a Git repository.".to_owned(),
            ));
        }
        return Err(GitActionError::GitFailed(
            "Could not resolve Git repository root.".to_owned(),
        ));
    }
    let raw = out.stdout.trim_end_matches(['\r', '\n']);
    if raw.is_empty() {
        return Err(GitActionError::Precondition(
            "The selected folder is not a Git repository.".to_owned(),
        ));
    }
    Ok(PathBuf::from(raw))
}

async fn validate_branch_format(
    git: &Git,
    repo_root: &Path,
    name: &str,
    label: &str,
) -> Result<(), GitActionError> {
    validate_ref_name(name, label)?;
    if name == "HEAD"
        || name == "@"
        || name.starts_with("refs/")
        || name.chars().any(char::is_whitespace)
    {
        return Err(GitActionError::InvalidRequest(format!(
            "Invalid {label} name."
        )));
    }
    let check = git
        .run(
            "git_actions.branch.check_ref_format",
            repo_root,
            &["check-ref-format", "--branch", name],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !check.success() {
        return Err(GitActionError::InvalidRequest(format!(
            "Invalid {label} name."
        )));
    }
    Ok(())
}

async fn ref_exists(git: &Git, repo_root: &Path, full_ref: &str) -> Result<bool, GitActionError> {
    let out = git
        .run(
            "git_actions.branch.show_ref",
            repo_root,
            &["show-ref", "--verify", "--quiet", full_ref],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    Ok(out.success())
}

async fn resolve_commit_sha(
    git: &Git,
    repo_root: &Path,
    rev: &str,
) -> Result<Option<String>, GitActionError> {
    let target = format!("{rev}^{{commit}}");
    let out = git
        .run(
            "git_actions.branch.rev_parse_commit",
            repo_root,
            &["rev-parse", "--verify", "--quiet", &target],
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
        return Ok(None);
    }
    let sha = out.stdout.trim();
    Ok((!sha.is_empty()).then(|| sha.to_owned()))
}

async fn read_current_branch(
    git: &Git,
    repo_root: &Path,
) -> Result<Option<String>, GitActionError> {
    let out = git
        .run(
            "git_actions.branch.current",
            repo_root,
            &["symbolic-ref", "--quiet", "HEAD"],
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
        return Ok(None);
    }
    Ok(out
        .stdout
        // Only the line break: ref names may contain non-ASCII whitespace (v1 GitRefName).
        .trim_end_matches(['\n', '\r'])
        .strip_prefix("refs/heads/")
        .filter(|b| !b.is_empty())
        .map(str::to_owned))
}

fn parse_worktree_branch_list(output: &str, separator: char) -> Vec<(PathBuf, String)> {
    let mut entries = Vec::new();
    let (mut path, mut branch, mut prunable) = (None::<PathBuf>, None::<String>, false);
    let mut flush =
        |path: &mut Option<PathBuf>, branch: &mut Option<String>, prunable: &mut bool| {
            if let (Some(p), Some(b), false) = (path.take(), branch.take(), *prunable) {
                entries.push((p, b));
            }
            *prunable = false;
        };
    for field in output.split(separator) {
        let field = field.strip_suffix('\r').unwrap_or(field);
        if field.is_empty() {
            flush(&mut path, &mut branch, &mut prunable);
        } else if let Some(p) = field.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if let Some(b) = field.strip_prefix("branch refs/heads/") {
            branch = Some(b.to_owned());
        } else if field == "prunable" || field.starts_with("prunable ") {
            prunable = true;
        }
    }
    flush(&mut path, &mut branch, &mut prunable);
    entries
}

async fn list_worktree_branches(
    git: &Git,
    repo_root: &Path,
) -> Result<Vec<(PathBuf, String)>, GitActionError> {
    let out_z = git
        .run(
            "git_actions.branch.worktree_list",
            repo_root,
            &["worktree", "list", "--porcelain", "-z"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if out_z.success() {
        return Ok(parse_worktree_branch_list(&out_z.stdout, '\0'));
    }
    let out = git
        .run(
            "git_actions.branch.worktree_list_lines",
            repo_root,
            &["worktree", "list", "--porcelain"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if out.success() {
        return Ok(parse_worktree_branch_list(&out.stdout, '\n'));
    }
    Ok(Vec::new())
}

async fn find_other_worktree_using_branch(
    git: &Git,
    repo_root: &Path,
    branch: &str,
) -> Result<Option<PathBuf>, GitActionError> {
    let canonical_root =
        std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    for (wt_path, wt_branch) in list_worktree_branches(git, repo_root).await? {
        if wt_branch != branch {
            continue;
        }
        let wt_canon = std::fs::canonicalize(&wt_path).unwrap_or_else(|_| wt_path.clone());
        if wt_canon != canonical_root {
            return Ok(Some(wt_path));
        }
    }
    Ok(None)
}

async fn resolve_default_branch_for_delete(git: &Git, repo_root: &Path) -> Option<String> {
    if let Ok(Some(remote)) = resolve_primary_remote(git, repo_root).await {
        let remote_head = format!("refs/remotes/{remote}/HEAD");
        if let Ok(sym) = git
            .run(
                "git_actions.branch.primary_remote_head",
                repo_root,
                &["symbolic-ref", "--quiet", &remote_head],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            && sym.success()
            && let Some(branch) = sym
                .stdout
                .trim()
                .strip_prefix(&format!("refs/remotes/{remote}/"))
                .filter(|b| !b.is_empty() && *b != "HEAD")
        {
            return Some(branch.to_owned());
        }
    }
    resolve_default_branch(git, repo_root).await
}

async fn derive_local_branch_from_remote(
    git: &Git,
    repo_root: &Path,
    remote_ref: &str,
) -> Result<Option<String>, GitActionError> {
    let mut remotes = list_remotes(git, repo_root).await?;
    remotes.sort_by_key(|name| std::cmp::Reverse(name.len()));
    for remote in &remotes {
        if let Some(branch) = remote_ref
            .strip_prefix(remote.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            && !branch.is_empty()
            && branch != "HEAD"
        {
            return Ok(Some(branch.to_owned()));
        }
    }
    if let Some((_, branch)) = remote_ref.split_once('/')
        && !branch.is_empty()
        && branch != "HEAD"
    {
        return Ok(Some(branch.to_owned()));
    }
    Ok(None)
}

fn classify_checkout_stderr(raw_stderr: &str, branch: &str) -> GitActionError {
    let redacted = crate::worktree::redact::redact_log_text(raw_stderr).to_ascii_lowercase();
    if redacted.contains("already checked out at") || redacted.contains("already used by worktree")
    {
        return GitActionError::Precondition(format!(
            "Branch '{branch}' is already checked out in another worktree."
        ));
    }
    if redacted.contains("would be overwritten by checkout")
        || redacted.contains("would be overwritten by switch")
        || redacted.contains("local changes")
        || redacted.contains("please commit your changes or stash them")
        || redacted.contains("untracked working tree files")
    {
        return GitActionError::Precondition(
            "Cannot switch branches because local working tree changes would be overwritten. Commit or stash your changes first."
                .to_owned(),
        );
    }
    GitActionError::GitFailed(format!("Failed to check out branch '{branch}'."))
}

/// Create a local Git branch from an optional start point (default `HEAD`), optionally checking it
/// out (v1 `vcs.createRef`).
pub async fn create_branch(
    git: &Git,
    input: CreateBranchInput,
) -> Result<GitCreateBranchResult, GitActionError> {
    let repo_root = ensure_repo_root(git, &input.cwd).await?;
    validate_branch_format(git, &repo_root, &input.branch, "branch").await?;
    if ref_exists(git, &repo_root, &format!("refs/heads/{}", input.branch)).await? {
        return Err(GitActionError::Precondition(format!(
            "Branch '{}' already exists.",
            input.branch
        )));
    }

    if let Some(ref start_point) = input.start_point {
        validate_ref_name(start_point, "start point")?;
        if start_point.chars().any(char::is_whitespace) {
            return Err(GitActionError::InvalidRequest(
                "Invalid start point name.".to_owned(),
            ));
        }
        if resolve_commit_sha(git, &repo_root, start_point)
            .await?
            .is_none()
        {
            return Err(GitActionError::NotFound(format!(
                "Start point '{start_point}' not found."
            )));
        }
    } else if resolve_commit_sha(git, &repo_root, "HEAD").await?.is_none() {
        return Err(GitActionError::Precondition(
            "Cannot create a branch before the repository has an initial commit.".to_owned(),
        ));
    }

    if input.checkout {
        let mut args = vec!["checkout", "-b", input.branch.as_str()];
        if let Some(ref sp) = input.start_point {
            args.push(sp.as_str());
        }
        let out = git
            .run(
                "git_actions.branch.create_checkout",
                &repo_root,
                &args,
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
            return Err(classify_checkout_stderr(&out.stderr, &input.branch));
        }
    } else {
        let mut args = vec!["branch", "--", input.branch.as_str()];
        if let Some(ref sp) = input.start_point {
            args.push(sp.as_str());
        }
        let out = git
            .run(
                "git_actions.branch.create",
                &repo_root,
                &args,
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
            return Err(GitActionError::GitFailed(format!(
                "Failed to create branch '{}'.",
                input.branch
            )));
        }
    }

    let commit_sha = resolve_commit_sha(git, &repo_root, &format!("refs/heads/{}", input.branch))
        .await?
        .ok_or_else(|| {
            GitActionError::GitFailed(format!(
                "Branch '{}' was created, but its commit could not be resolved.",
                input.branch
            ))
        })?;
    Ok(GitCreateBranchResult {
        branch: input.branch,
        checked_out: input.checkout,
        commit_sha,
    })
}

/// Switch to an existing local branch or materialize and track a remote-tracking branch
/// (v1 `vcs.switchRef`), refusing worktree conflicts and dirty-tree overwrites cleanly.
pub async fn checkout_branch(
    git: &Git,
    input: CheckoutBranchInput,
) -> Result<GitCheckoutBranchResult, GitActionError> {
    let repo_root = ensure_repo_root(git, &input.cwd).await?;
    validate_branch_format(git, &repo_root, &input.branch, "branch").await?;

    let target_local =
        if ref_exists(git, &repo_root, &format!("refs/heads/{}", input.branch)).await? {
            if let Some(other) =
                find_other_worktree_using_branch(git, &repo_root, &input.branch).await?
            {
                return Err(GitActionError::Precondition(format!(
                    "Branch '{}' is already checked out in another worktree ({}).",
                    input.branch,
                    other.display()
                )));
            }
            let out = git
                .run(
                    "git_actions.branch.switch_local",
                    &repo_root,
                    &["switch", input.branch.as_str()],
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
                return Err(classify_checkout_stderr(&out.stderr, &input.branch));
            }
            input.branch
        } else if ref_exists(git, &repo_root, &format!("refs/remotes/{}", input.branch)).await? {
            let local_branch = derive_local_branch_from_remote(git, &repo_root, &input.branch)
                .await?
                .ok_or_else(|| {
                    GitActionError::InvalidRequest("Invalid remote branch name.".to_owned())
                })?;
            validate_branch_format(git, &repo_root, &local_branch, "branch").await?;
            if let Some(other) =
                find_other_worktree_using_branch(git, &repo_root, &local_branch).await?
            {
                return Err(GitActionError::Precondition(format!(
                    "Branch '{local_branch}' is already checked out in another worktree ({}).",
                    other.display()
                )));
            }
            let out = if ref_exists(git, &repo_root, &format!("refs/heads/{local_branch}")).await? {
                git.run(
                    "git_actions.branch.switch_existing_local",
                    &repo_root,
                    &["switch", local_branch.as_str()],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?
            } else {
                let remote_full = format!("refs/remotes/{}", input.branch);
                git.run(
                    "git_actions.branch.checkout_track",
                    &repo_root,
                    &[
                        "checkout",
                        "--track",
                        "-b",
                        local_branch.as_str(),
                        remote_full.as_str(),
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?
            };
            if !out.success() {
                return Err(classify_checkout_stderr(&out.stderr, &local_branch));
            }
            local_branch
        } else {
            return Err(GitActionError::NotFound(format!(
                "Branch '{}' does not exist.",
                input.branch
            )));
        };

    let upstream_out = git
        .run(
            "git_actions.branch.upstream",
            &repo_root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    let upstream_ref = upstream_out
        .success()
        .then(|| upstream_out.stdout.trim().to_owned())
        .filter(|s| !s.is_empty());
    let commit_sha = resolve_commit_sha(git, &repo_root, "HEAD")
        .await?
        .ok_or_else(|| {
            GitActionError::GitFailed(format!(
                "Switched to branch '{target_local}', but HEAD commit could not be resolved."
            ))
        })?;
    Ok(GitCheckoutBranchResult {
        branch: target_local,
        upstream_ref,
        commit_sha,
    })
}

/// Initialize Git in the requested folder, matching v1 `GitVcsDriver.init`.
/// Runs git init in cwd (GOAT 1 GitVcsDriver.ts:823-827: 10 s, 64 KiB). hold stays alive until
/// git has exited, also when the caller is cancelled, so the repository locks it carries never let a
/// second write overlap a dying git init.
pub async fn init_repository(
    git: &Git,
    cwd: &Path,
    hold: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
) -> Result<GitInitResult, GitActionError> {
    git.run(
        "git_actions.init",
        cwd,
        &["init"],
        GitOptions {
            env: non_interactive_env(),
            timeout: Some(Duration::from_secs(10)),
            max_stdout: Some(64 * 1024),
            max_stderr: Some(64 * 1024),
            hold_until_exit: hold,
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)?;
    Ok(GitInitResult {
        cwd: cwd.to_string_lossy().into_owned(),
    })
}

/// Delete a local Git branch (`-d` by default, `-D` when `force == true`), refusing current,
/// default, and worktree-checked-out branches.
pub async fn delete_branch(
    git: &Git,
    input: DeleteBranchInput,
) -> Result<GitDeleteBranchResult, GitActionError> {
    let repo_root = ensure_repo_root(git, &input.cwd).await?;
    validate_branch_format(git, &repo_root, &input.branch, "branch").await?;

    let deleted_sha = resolve_commit_sha(git, &repo_root, &format!("refs/heads/{}", input.branch))
        .await?
        .ok_or_else(|| {
            GitActionError::NotFound(format!("Branch '{}' does not exist.", input.branch))
        })?;

    if read_current_branch(git, &repo_root).await?.as_deref() == Some(input.branch.as_str()) {
        return Err(GitActionError::Precondition(format!(
            "Cannot delete the currently checked-out branch '{}'.",
            input.branch
        )));
    }
    if let Some(other) = find_other_worktree_using_branch(git, &repo_root, &input.branch).await? {
        return Err(GitActionError::Precondition(format!(
            "Cannot delete branch '{}' because it is checked out in another worktree ({}).",
            input.branch,
            other.display()
        )));
    }
    if resolve_default_branch_for_delete(git, &repo_root)
        .await
        .as_deref()
        == Some(input.branch.as_str())
    {
        return Err(GitActionError::Precondition(format!(
            "Cannot delete the repository's default branch '{}'.",
            input.branch
        )));
    }

    let flag = if input.force { "-D" } else { "-d" };
    let out = git
        .run(
            "git_actions.branch.delete",
            &repo_root,
            &["branch", flag, "--", input.branch.as_str()],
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
        let redacted = crate::worktree::redact::redact_log_text(&out.stderr).to_ascii_lowercase();
        if !input.force && redacted.contains("not fully merged") {
            return Err(GitActionError::Precondition(format!(
                "Branch '{}' is not fully merged. Pass force: true to delete it anyway.",
                input.branch
            )));
        }
        if redacted.contains("used by worktree") || redacted.contains("checked out at") {
            return Err(GitActionError::Precondition(format!(
                "Cannot delete branch '{}' because it is checked out in another worktree.",
                input.branch
            )));
        }
        if redacted.contains("not found") {
            return Err(GitActionError::NotFound(format!(
                "Branch '{}' does not exist.",
                input.branch
            )));
        }
        return Err(GitActionError::GitFailed(format!(
            "Failed to delete branch '{}'.",
            input.branch
        )));
    }

    Ok(GitDeleteBranchResult {
        branch: input.branch,
        forced: input.force,
        deleted_sha,
    })
}

mod partial_commit;
#[cfg(test)]
mod partial_commit_tests;
