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

use async_trait::async_trait;
use goat2_contracts::{
    GitActionResult, GitBranchStep, GitBranchStepStatus, GitCommitStep, GitCommitStepStatus,
    GitPrStep, GitPrStepStatus, GitPushStep, GitPushStepStatus, GitStackedAction, GitStatusFile,
    GitStatusResult, GitWorkingTreeStatus, PullRequestSummary,
};

use crate::worktree::git::{Git, GitCommandError, GitOptions, NON_INTERACTIVE_ENV, QUICK_TIMEOUT};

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

/// Abstract PR readiness, lookup, and creation seam for [`run_stacked_action`].
///
/// Production uses the host's forge adapter; tests inject a deterministic in-memory fake with
/// zero network calls.
#[async_trait]
pub trait ForgePrDriver: Send + Sync + 'static {
    /// Preflight check run BEFORE mutating the repository when an action will create/open a PR.
    async fn check_ready(&self, cwd: &Path) -> Result<(), GitActionError>;

    async fn find_open_pr(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError>;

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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitActionError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    Precondition(String),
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
        has_primary_remote: false,
        is_default_ref: false,
        ref_name: None,
        upstream_ref: None,
        has_upstream: false,
        ahead_count: 0,
        behind_count: 0,
        ahead_of_default_count: 0,
        has_working_tree_changes: false,
        working_tree: GitWorkingTreeStatus::default(),
        pr: None,
    }
}

fn is_non_repository_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("not a git repository")
        || lower.contains("gitfile does not point to a valid repository")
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
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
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
/// (v1 `GitVcsDriverCore.ts:2385-2411`).
async fn check_no_partial_commit_conflict_state(
    git: &Git,
    cwd: &Path,
) -> Result<(), GitActionError> {
    for (sentinel, label) in [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        let out = git
            .run(
                "git_actions.check_operation_state",
                cwd,
                &["rev-parse", "--git-path", sentinel],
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
            let raw = out.stdout.trim_end_matches(['\r', '\n']);
            if !raw.is_empty() {
                let path = if Path::new(raw).is_absolute() {
                    PathBuf::from(raw)
                } else {
                    cwd.join(raw)
                };
                if path.exists() {
                    return Err(GitActionError::Precondition(format!(
                        "Cannot commit selected files during a {label}. Commit all files to finish the {label}."
                    )));
                }
            }
        }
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
    let sym = git
        .run(
            "git_actions.default_branch.origin_head",
            cwd,
            &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if sym.success()
        && let Some(branch) = sym
            .stdout
            .trim()
            .strip_prefix("refs/remotes/origin/")
            .filter(|b| !b.is_empty() && *b != "HEAD")
    {
        return Some(branch.to_owned());
    }
    for candidate in ["main", "master"] {
        for full_ref in [
            format!("refs/remotes/origin/{candidate}"),
            format!("refs/heads/{candidate}"),
        ] {
            if let Ok(check) = git
                .run(
                    "git_actions.default_branch.check",
                    cwd,
                    &["show-ref", "--verify", "--quiet", &full_ref],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                && check.success()
            {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

async fn list_remotes(git: &Git, cwd: &Path) -> Result<Vec<String>, GitActionError> {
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
    if !out.success() {
        return Ok(Vec::new());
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
    if remotes.iter().any(|r| r == "origin") {
        return Ok(Some("origin".to_owned()));
    }
    Ok(remotes.into_iter().next())
}

/// Read local Git status (v1 `GitVcsDriverCore.statusDetails`, `:2040-2235`).
pub async fn read_git_status(git: &Git, cwd: &Path) -> Result<GitStatusResult, GitActionError> {
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Ok(non_repo_status());
    }

    // Index lock check (v1 GitVcsDriverCore.ts:2049-2084).
    let index_out = git
        .run(
            "git_actions.status.index_path",
            cwd,
            &["rev-parse", "--git-path", "index"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !index_out.success() {
        if is_non_repository_stderr(&index_out.stderr) {
            return Ok(non_repo_status());
        }
        return Err(GitActionError::GitFailed("Git status failed.".to_owned()));
    }
    let index_rel = index_out.stdout.trim_end_matches(['\r', '\n']);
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

    let status_out = git
        .run(
            "git_actions.status.porcelain",
            cwd,
            &["status", "--porcelain=2", "--branch", "-z"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !status_out.success() {
        if is_non_repository_stderr(&status_out.stderr) {
            return Ok(non_repo_status());
        }
        return Err(GitActionError::GitFailed("Git status failed.".to_owned()));
    }

    let root_path = git
        .run(
            "git_actions.status.toplevel",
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
        .ok()
        .filter(|o| o.success())
        .map(|o| o.stdout.trim_end_matches(['\r', '\n']).to_owned())
        .filter(|s| !s.is_empty());

    let mut ref_name: Option<String> = None;
    let mut upstream_ref: Option<String> = None;
    let mut ahead_count: u32 = 0;
    let mut behind_count: u32 = 0;
    let mut has_working_tree_changes = false;
    let mut status_paths: BTreeSet<String> = BTreeSet::new();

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
            let (a, b) = parse_branch_ab(rest.trim());
            ahead_count = a;
            behind_count = b;
            continue;
        }
        if !line.is_empty() && !line.starts_with('#') {
            has_working_tree_changes = true;
            if let Some(path) = parse_porcelain_path(line) {
                status_paths.insert(path.to_owned());
            }
            if line.starts_with("2 ")
                && let Some(orig) = records.get(idx).copied()
            {
                idx += 1;
                if !orig.is_empty() {
                    status_paths.insert(orig.to_owned());
                }
            }
        }
    }

    // Numstat against HEAD, with unborn-HEAD fallback (v1 GitVcsDriverCore.ts:2108-2137).
    let mut numstat = BTreeMap::new();
    let diff_out = git
        .run(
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
        .map_err(map_git_error)?;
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

    let remotes = list_remotes(git, cwd).await?;
    let has_primary_remote = !remotes.is_empty();
    let default_branch = resolve_default_branch(git, cwd).await;
    let is_default_ref = ref_name.is_some() && default_branch == ref_name;

    let ahead_of_default_count = if let (Some(branch), Some(default_name)) =
        (ref_name.as_deref(), default_branch.as_deref())
    {
        if branch == default_name {
            ahead_count
        } else {
            let mut count = None;
            for base in [
                format!("refs/remotes/origin/{default_name}"),
                format!("refs/heads/{default_name}"),
            ] {
                if let Ok(out) = git
                    .run(
                        "git_actions.status.ahead_of_default",
                        cwd,
                        &["rev-list", "--count", &format!("{base}..HEAD")],
                        GitOptions {
                            allow_non_zero_exit: true,
                            env: non_interactive_env(),
                            timeout: Some(QUICK_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                    && out.success()
                    && let Ok(n) = out.stdout.trim().parse::<u32>()
                {
                    count = Some(n);
                    break;
                }
            }
            count.unwrap_or(ahead_count)
        }
    } else {
        ahead_count
    };

    Ok(GitStatusResult {
        is_repo: true,
        has_primary_remote,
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
    let wants_push = matches!(
        input.action,
        GitStackedAction::Push | GitStackedAction::CommitPush | GitStackedAction::CommitPushPr
    ) || (input.action == GitStackedAction::CreatePr
        && (!initial.has_upstream || initial.ahead_count > 0));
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
    let parsed_commit_message = if wants_commit && initial.has_working_tree_changes {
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
        mutated = true;
        if let Err(err) = git
            .run(
                "git_actions.checkout_feature_branch",
                &repo_root,
                &["checkout", "-b", name.as_str()],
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
        branch_step = GitBranchStep {
            status: GitBranchStepStatus::Created,
            name: Some(name),
        };
    }

    // Step 2: Commit (v1 GitVcsDriverCore.ts:2361-2430,2518-2553, GitManager.ts:2102-2211).
    if wants_commit {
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
            if let Some(paths) = &input.file_paths {
                // Isolate selected paths from pre-staged index entries (v1 GitVcsDriverCore.ts:2412-2420).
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
                if let Err(err) = git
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
                if let Err(err) = git
                    .run(
                        "git_actions.commit",
                        &repo_root,
                        &commit_args,
                        GitOptions {
                            env: non_interactive_env(),
                            timeout: Some(COMMIT_TIMEOUT),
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

        if details.has_upstream && details.ahead_count == 0 && details.behind_count == 0 {
            push_step = GitPushStep {
                status: GitPushStepStatus::SkippedUpToDate,
                branch: Some(branch),
                upstream_branch: details.upstream_ref,
                set_upstream: None,
            };
        } else if !details.has_upstream {
            let remote = match resolve_primary_remote(git, &repo_root).await {
                Ok(Some(r)) => r,
                Ok(None) => {
                    return Err(fail(
                        GitActionError::Precondition(
                            "Cannot push because no git remote is configured for this repository."
                                .to_owned(),
                        ),
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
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
            if let Err(err) = validate_ref_name(&remote, "remote") {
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
            let refspec = format!("HEAD:refs/heads/{branch}");
            if let Err(err) = git
                .run(
                    "git_actions.push_set_upstream",
                    &repo_root,
                    &["push", "--", remote.as_str(), refspec.as_str()],
                    GitOptions {
                        env: non_interactive_env(),
                        timeout: Some(PUSH_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            {
                push_step.status = GitPushStepStatus::Unknown("failed".to_owned());
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
            let set_upstream =
                match record_pushed_upstream(git, &repo_root, &branch, &remote, &branch).await {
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
            push_step = GitPushStep {
                status: GitPushStepStatus::Pushed,
                branch: Some(branch.clone()),
                upstream_branch: Some(format!("{remote}/{branch}")),
                set_upstream: Some(set_upstream),
            };
        } else {
            mutated = true;
            let remote =
                read_config_value(git, &repo_root, &format!("branch.{branch}.remote")).await;
            let merge = read_config_value(git, &repo_root, &format!("branch.{branch}.merge")).await;
            let push_res = if let (Some(remote), Some(merge)) = (remote, merge) {
                if let Err(err) = validate_ref_name(&remote, "remote") {
                    return Err(fail(
                        err,
                        mutated,
                        &branch_step,
                        &commit_step,
                        &push_step,
                        &pr_step,
                    ));
                }
                let target_ref = if merge.starts_with("refs/") {
                    merge
                } else {
                    format!("refs/heads/{merge}")
                };
                let refspec = format!("HEAD:{target_ref}");
                git.run(
                    "git_actions.push_upstream",
                    &repo_root,
                    &["push", "--", remote.as_str(), refspec.as_str()],
                    GitOptions {
                        env: non_interactive_env(),
                        timeout: Some(PUSH_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            } else {
                git.run(
                    "git_actions.push_default",
                    &repo_root,
                    &["push"],
                    GitOptions {
                        env: non_interactive_env(),
                        timeout: Some(PUSH_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            };
            if let Err(err) = push_res {
                push_step.status = GitPushStepStatus::Unknown("failed".to_owned());
                return Err(fail(
                    err,
                    mutated,
                    &branch_step,
                    &commit_step,
                    &push_step,
                    &pr_step,
                ));
            }
            push_step = GitPushStep {
                status: GitPushStepStatus::Pushed,
                branch: Some(branch),
                upstream_branch: details.upstream_ref,
                set_upstream: Some(false),
            };
        }
    }

    // Step 4: Create or open existing PR (v1 GitManager.ts:2213-2347).
    if wants_pr {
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
            let title = if let Some(t) = input.pr_title {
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
            let body = input.pr_body.unwrap_or_default();
            mutated = true;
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
