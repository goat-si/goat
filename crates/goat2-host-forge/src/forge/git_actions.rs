//! Local Git status, commit, push, and stacked PR workflow (Part 3, lane P3-G).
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
pub mod isolated_fetch;
pub mod progress;
#[cfg(test)]
mod progress_tests;
pub mod provider;
mod push;
#[cfg(test)]
mod push_tests;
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
    pub base_branch: String,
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

    async fn find_open_pr(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError>;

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

/// Options controlling extra computed fields in [`read_git_status_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitStatusOptions {
    pub include_branch_changes: bool,
}

/// Read local Git status (v1 `GitVcsDriverCore.statusDetails`, `:2040-2235`).
pub async fn read_git_status(git: &Git, cwd: &Path) -> Result<GitStatusResult, GitActionError> {
    read_git_status_with_options(git, cwd, GitStatusOptions::default()).await
}

/// Read local Git status with optional branch-vs-base diff totals and remote-derived provider.
pub async fn read_git_status_with_options(
    git: &Git,
    cwd: &Path,
    options: GitStatusOptions,
) -> Result<GitStatusResult, GitActionError> {
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Err(GitActionError::Unavailable(
            "Workspace folder is unavailable.".to_owned(),
        ));
    }

    // Index lock check + repository root in one spawn (v1 GitVcsDriverCore.ts:1490-1497,2049-2084).
    let rev_out = git
        .run(
            "git_actions.status.index_path",
            cwd,
            &["rev-parse", "--git-path", "index", "--show-toplevel"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !rev_out.success() {
        if is_non_repository_stderr(&rev_out.stderr) {
            return Ok(non_repo_status());
        }
        return Err(GitActionError::GitFailed("Git status failed.".to_owned()));
    }
    let mut rev_lines = rev_out.stdout.lines();
    let index_rel = rev_lines
        .next()
        .unwrap_or("")
        .trim_end_matches(['\r', '\n']);
    let root_path = rev_lines
        .next()
        .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
        .filter(|s| !s.is_empty());
    if !index_rel.is_empty() {
        let index_path = if Path::new(index_rel).is_absolute() {
            PathBuf::from(index_rel)
        } else {
            cwd.join(index_rel)
        };
        let mut lock_os = index_path.into_os_string();
        lock_os.push(".lock");
        if PathBuf::from(lock_os).exists() {
            return Err(GitActionError::Precondition(
                "Git index is locked. Status will resume when the index lock is removed."
                    .to_owned(),
            ));
        }
    }

    // Run independent local reads concurrently (v1 GitVcsDriverCore.ts:1535-1580).
    // Pass `--untracked-files=normal` explicitly so user gitconfig (`status.showUntrackedFiles=all`)
    // never forces recursive crawls through large untracked directories.
    let (status_res, remotes_res, default_branch) = tokio::join!(
        git.run(
            "git_actions.status.porcelain",
            cwd,
            &[
                "status",
                "--porcelain=2",
                "--branch",
                "-z",
                "--untracked-files=normal",
            ],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        ),
        list_remotes(git, cwd),
        resolve_default_branch(git, cwd),
    );
    let status_out = status_res.map_err(map_git_error)?;
    if !status_out.success() {
        if is_non_repository_stderr(&status_out.stderr) {
            return Ok(non_repo_status());
        }
        if status_out
            .stderr
            .to_ascii_lowercase()
            .contains("index.lock")
        {
            return Err(GitActionError::Precondition(
                "Git index is locked. Status will resume when the index lock is removed."
                    .to_owned(),
            ));
        }
        return Err(GitActionError::GitFailed("Git status failed.".to_owned()));
    }

    let mut ref_name: Option<String> = None;
    let mut upstream_ref: Option<String> = None;
    let mut ahead_count: u32 = 0;
    let mut behind_count: u32 = 0;
    let mut upstream_live = false;
    let mut has_working_tree_changes = false;
    let mut status_paths: BTreeSet<String> = BTreeSet::new();
    let mut tracked_paths: BTreeSet<String> = BTreeSet::new();

    let records: Vec<&str> = status_out.stdout.split('\0').collect();
    let mut idx = 0;
    while idx < records.len() {
        let line = records[idx];
        idx += 1;
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            let trimmed = rest.trim();
            ref_name =
                (!trimmed.is_empty() && !trimmed.starts_with('(')).then(|| trimmed.to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            let trimmed = rest.trim();
            upstream_ref = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.ab ") {
            upstream_live = true;
            let (a, b) = parse_branch_ab(rest.trim());
            ahead_count = a;
            behind_count = b;
            continue;
        }
        if line == "# branch.oid (initial)" {
            upstream_live = true;
        }
        if !line.is_empty() && !line.starts_with('#') {
            has_working_tree_changes = true;
            let is_tracked = !line.starts_with("? ");
            if let Some(path) = parse_porcelain_path(line) {
                status_paths.insert(path.to_owned());
                if is_tracked {
                    tracked_paths.insert(path.to_owned());
                }
            }
            if line.starts_with("2 ")
                && let Some(orig) = records.get(idx).copied()
            {
                idx += 1;
                if !orig.is_empty() {
                    status_paths.insert(orig.to_owned());
                    tracked_paths.insert(orig.to_owned());
                }
            }
        }
    }

    // Numstat against HEAD, with unborn-HEAD fallback (v1 GitVcsDriverCore.ts:2108-2137).
    // Skip `diff-index` entirely when porcelain reported zero tracked changes, and scope it to
    // the changed tracked paths (from repo root with `--literal-pathspecs`) when small so large
    // repositories with stale stat caches never re-hash unchanged files twice.
    let mut numstat = BTreeMap::new();
    if !tracked_paths.is_empty() {
        let diff_out = if should_scope_diff_index(&tracked_paths)
            && let Some(root) = root_path.as_deref()
        {
            let mut args: Vec<&str> = Vec::with_capacity(7 + tracked_paths.len());
            args.extend([
                "--literal-pathspecs",
                "diff-index",
                "-M",
                "--numstat",
                "-z",
                "HEAD",
                "--",
            ]);
            args.extend(tracked_paths.iter().map(String::as_str));
            git.run(
                "git_actions.status.numstat",
                Path::new(root),
                &args,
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
            git.run(
                "git_actions.status.numstat",
                cwd,
                &["diff-index", "-M", "--numstat", "-z", "HEAD", "--"],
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
        if diff_out.success() {
            numstat = parse_numstat_z(&diff_out.stdout);
        } else if is_unborn_head_stderr(&diff_out.stderr) {
            for args in [
                &["diff", "--cached", "--numstat", "-z"][..],
                &["diff-files", "--numstat", "-z"][..],
            ] {
                if let Ok(out) = git
                    .run(
                        "git_actions.status.numstat_unborn",
                        cwd,
                        args,
                        GitOptions {
                            allow_non_zero_exit: true,
                            env: non_interactive_env(),
                            timeout: Some(QUICK_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                    && out.success()
                {
                    for (path, (add, del)) in parse_numstat_z(&out.stdout) {
                        let entry = numstat.entry(path).or_insert((0, 0));
                        entry.0 = entry.0.saturating_add(add);
                        entry.1 = entry.1.saturating_add(del);
                    }
                }
            }
        }
    }

    let has_untracked = branch_changes::has_untracked_entries(&status_paths, &tracked_paths);
    for path in status_paths {
        numstat.entry(path).or_insert((0, 0));
    }
    let mut total_ins: u32 = 0;
    let mut total_del: u32 = 0;
    let files: Vec<GitStatusFile> = numstat
        .into_iter()
        .map(|(path, (insertions, deletions))| {
            total_ins = total_ins.saturating_add(insertions);
            total_del = total_del.saturating_add(deletions);
            GitStatusFile {
                path,
                insertions,
                deletions,
            }
        })
        .collect();

    let remotes = remotes_res?;
    let has_primary_remote = !remotes.is_empty();
    let primary_remote = crate::worktree::default_branch::resolve_primary_remote(&remotes);
    // v1 gitPushDestinationChecks.ts:50-56 and GitVcsDriverCore.ts:1678-1710 @ 064e2b2814d.
    if !upstream_live {
        upstream_ref = None;
    }
    let is_default_ref = ref_name.as_deref().is_some_and(|b| {
        default_branch.as_deref() == Some(b)
            || (default_branch.is_none() && matches!(b, "main" | "master"))
    });
    let (base_ahead, source_control_provider, branch_changes) = tokio::join!(
        async {
            if let Some(branch) = ref_name
                .as_deref()
                .filter(|_| !is_default_ref || upstream_ref.is_none())
            {
                upstream::ahead_against_base(
                    git,
                    cwd,
                    branch,
                    primary_remote,
                    default_branch.as_deref(),
                )
                .await
            } else {
                0
            }
        },
        provider::resolve_source_control_provider(git, cwd, &remotes),
        async {
            if options.include_branch_changes {
                branch_changes::read_branch_change_totals(
                    git,
                    branch_changes::BranchChangesInput {
                        cwd,
                        root_path: root_path.as_deref(),
                        branch: ref_name.as_deref(),
                        is_default_ref,
                        primary_remote,
                        default_branch: default_branch.as_deref(),
                        has_untracked,
                    },
                )
                .await
            } else {
                None
            }
        },
    );
    if upstream_ref.is_none() && ref_name.is_some() {
        ahead_count = base_ahead;
        behind_count = 0;
    }
    let ahead_of_default_count = if is_default_ref { 0 } else { base_ahead };

    Ok(GitStatusResult {
        is_repo: true,
        source_control_provider,
        has_primary_remote,
        publish_pending: None,
        is_default_ref,
        ref_name,
        has_upstream: upstream_ref.is_some(),
        upstream_ref,
        ahead_count,
        behind_count,
        ahead_of_default_count,
        has_working_tree_changes,
        working_tree: GitWorkingTreeStatus {
            root_path,
            files,
            insertions: total_ins,
            deletions: total_del,
        },
        branch_changes,
        pr: None,
    })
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
        let base_branch = match &input.pr_base_branch {
            Some(base) => base.clone(),
            None => resolve_default_branch(git, &repo_root)
                .await
                .unwrap_or_else(|| "main".to_owned()),
        };
        validate_ref_name(&base_branch, "base branch").map_err(GitActionFailure::pre_mutation)?;
        if target_head == base_branch {
            return Err(GitActionFailure::pre_mutation(GitActionError::Precondition(
                "Cannot create a pull request when the head branch is the same as the base branch."
                    .to_owned(),
            )));
        }
        pr_driver
            .check_ready(&repo_root)
            .await
            .map_err(GitActionFailure::pre_mutation)?;
        Some(base_branch)
    } else {
        None
    };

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
        match push::execute(git, &repo_root, &branch, &details).await {
            Ok(step) => {
                if step.status == GitPushStepStatus::Pushed {
                    mutated = true;
                }
                push_step = step;
            }
            Err(err) => {
                push_step.status = GitPushStepStatus::Unknown("failed".to_owned());
                return Err(fail(
                    err,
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
        if !details.has_upstream {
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

        let existing = match pr_driver.find_open_pr(&repo_root, &branch).await {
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
            let base_branch = resolved_pr_base.unwrap_or_else(|| "main".to_owned());
            // v1 GitManager.ts:2022-2048 @ 064e2b2814d: use range and template
            // context when writing a new change request; generation errors propagate.
            let generated_pr = if let Some(generator) =
                text.filter(|_| input.pr_title.is_none() && input.pr_body.is_none())
            {
                progress::emit(GitActionProgressEvent::PhaseStarted {
                    phase: GitActionProgressPhase::Pr,
                    label: "Generating PR content...".to_owned(),
                });
                // v1 GitManager.ts:1758-1769 @ 064e2b2814d: use the remote-tracking
                // base for the branch's remote, falling back to the primary remote.
                let branch_remote =
                    read_config_value(git, &repo_root, &format!("branch.{branch}.remote"))
                        .await
                        .filter(|remote| remote != ".");
                let remote = match branch_remote {
                    Some(remote) => Some(remote),
                    None => match resolve_primary_remote(git, &repo_root).await {
                        Ok(remote) => remote,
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
                    },
                };
                let remote_base =
                    remote.map(|remote| format!("refs/remotes/{remote}/{base_branch}"));
                let candidate = remote_base.as_deref().unwrap_or(&base_branch);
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
                let template = if options.follow_templates {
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
                .unwrap_or_else(|| input.pr_body.unwrap_or_default());
            mutated = true;
            progress::emit(GitActionProgressEvent::PhaseStarted {
                phase: GitActionProgressPhase::Pr,
                label: "Creating pull request...".to_owned(),
            });
            let created = match pr_driver
                .create_pr(
                    &repo_root,
                    CreatePrInput {
                        head_branch: branch.clone(),
                        base_branch: base_branch.clone(),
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
