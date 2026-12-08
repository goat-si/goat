//! Safe fast-forward-only automatic pull (`auto_pull`) for project repositories.
//!
//! When a project enables `auto_pull == Some(true)`, this module verifies the repository is on an
//! attached branch with a clean working tree, no in-progress merge or rebase, and a configured
//! upstream tracking ref, fetches non-interactively, and performs a strict `--ff-only` merge.
//! Dirty checkouts, detached HEADs, missing upstreams, and diverged histories are skipped without
//! modifying the working tree.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{Project, ProjectId};

use crate::core::Host;
use crate::worktree::git::{Git, GitOptions, NON_INTERACTIVE_ENV, WORKTREE_BASE_FETCH_STALL};

const OP: &str = "projects.auto_pull";

static AUTO_PULL_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn auto_pull_lock_for(workspace_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let key =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let mut map = AUTO_PULL_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Outcome of an automatic fast-forward pull attempt for a single project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoPullOutcome {
    Disabled,
    SkippedDeletedOrArchived,
    SkippedNotGitRepo,
    SkippedDetachedHead,
    SkippedNoUpstream,
    SkippedDirty,
    UpToDate {
        head_oid: String,
    },
    AheadOfUpstream {
        local_oid: String,
        remote_oid: String,
    },
    FastForwarded {
        old_oid: String,
        new_oid: String,
    },
    SkippedDiverged {
        local_oid: String,
        remote_oid: String,
    },
    Failed {
        detail: String,
    },
}

fn non_interactive_env() -> Vec<(String, String)> {
    NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn has_in_progress_git_operation(git_dir: &Path) -> bool {
    const SENTINELS: [&str; 6] = [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
    ];
    SENTINELS.iter().any(|name| git_dir.join(name).exists())
}

/// Executes a safe fast-forward-only pull for `project` when `project.auto_pull == Some(true)`.
pub async fn run_auto_pull_for_project(git: &Git, project: &Project) -> AutoPullOutcome {
    if project.auto_pull != Some(true) {
        return AutoPullOutcome::Disabled;
    }
    if project.deleted_at.is_some() || project.archived_at.is_some() {
        return AutoPullOutcome::SkippedDeletedOrArchived;
    }

    let root = Path::new(project.workspace_root.as_str());
    if !root.is_dir() {
        return AutoPullOutcome::SkippedNotGitRepo;
    }
    // Serialize concurrent auto-pull sweeps/triggers against the same repository so parallel
    // `git fetch --prune` calls never contend on tracking-ref locks.
    let _repo_lock = auto_pull_lock_for(root).lock_owned().await;

    let repo_check = match git
        .run(
            OP,
            root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-dir",
            ],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) if out.success() => out,
        Ok(_) => return AutoPullOutcome::SkippedNotGitRepo,
        Err(err) => {
            return AutoPullOutcome::Failed { detail: err.detail };
        }
    };

    let mut lines = repo_check.stdout.lines();
    let Some(toplevel) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
        return AutoPullOutcome::SkippedNotGitRepo;
    };
    let Some(git_dir_str) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
        return AutoPullOutcome::SkippedNotGitRepo;
    };
    let repo_root = PathBuf::from(toplevel);
    let git_dir = PathBuf::from(git_dir_str);

    // Ensure HEAD is attached to a local branch (skip detached HEAD safely).
    let branch_out = match git
        .run(
            OP,
            &repo_root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };
    if !branch_out.success() || branch_out.stdout.trim().is_empty() {
        return AutoPullOutcome::SkippedDetachedHead;
    }

    // Refuse to touch repositories with in-progress merges/rebases or uncommitted changes.
    if has_in_progress_git_operation(&git_dir) {
        return AutoPullOutcome::SkippedDirty;
    }
    let status = match git
        .stdout(
            OP,
            &repo_root,
            &[
                "-c",
                "status.showUntrackedFiles=normal",
                "status",
                "--porcelain",
            ],
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };
    if !status.trim().is_empty() {
        return AutoPullOutcome::SkippedDirty;
    }

    // Verify the current branch tracks an upstream ref.
    let upstream_out = match git
        .run(
            OP,
            &repo_root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };
    if !upstream_out.success() || upstream_out.stdout.trim().is_empty() {
        return AutoPullOutcome::SkippedNoUpstream;
    }

    // Fetch upstream non-interactively.
    if let Err(err) = git
        .run(
            OP,
            &repo_root,
            &["fetch", "--prune"],
            GitOptions {
                env: non_interactive_env(),
                stall: Some(WORKTREE_BASE_FETCH_STALL),
                fallback_detail: Some("git fetch --prune failed"),
                ..Default::default()
            },
        )
        .await
    {
        return AutoPullOutcome::Failed { detail: err.detail };
    }

    let local_oid = match git.stdout(OP, &repo_root, &["rev-parse", "HEAD"]).await {
        Ok(oid) => oid.trim().to_owned(),
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };
    let remote_oid = match git.stdout(OP, &repo_root, &["rev-parse", "@{u}"]).await {
        Ok(oid) => oid.trim().to_owned(),
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };

    if local_oid == remote_oid {
        return AutoPullOutcome::UpToDate {
            head_oid: local_oid,
        };
    }

    // Check whether local HEAD is a strict ancestor of upstream @{u}.
    let ancestor = match git
        .run(
            OP,
            &repo_root,
            &["merge-base", "--is-ancestor", "HEAD", "@{u}"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };
    if ancestor.exit_code == Some(1) {
        let ahead = match git
            .run(
                OP,
                &repo_root,
                &["merge-base", "--is-ancestor", "@{u}", "HEAD"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(out) => out,
            Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
        };
        if ahead.success() {
            return AutoPullOutcome::AheadOfUpstream {
                local_oid,
                remote_oid,
            };
        }
        if ahead.exit_code == Some(1) {
            return AutoPullOutcome::SkippedDiverged {
                local_oid,
                remote_oid,
            };
        }
        return AutoPullOutcome::Failed {
            detail: format!(
                "git merge-base --is-ancestor failed: {}",
                ahead.stderr.trim()
            ),
        };
    }
    if !ancestor.success() {
        return AutoPullOutcome::Failed {
            detail: format!(
                "git merge-base --is-ancestor failed: {}",
                ancestor.stderr.trim()
            ),
        };
    }

    // Fast-forward only; never overwrite ignored files or create merge commits.
    if let Err(err) = git
        .run(
            OP,
            &repo_root,
            &[
                "merge",
                "--ff-only",
                "--no-overwrite-ignore",
                "--quiet",
                "@{u}",
            ],
            GitOptions {
                env: non_interactive_env(),
                fallback_detail: Some("git merge --ff-only failed"),
                ..Default::default()
            },
        )
        .await
    {
        return AutoPullOutcome::Failed { detail: err.detail };
    }

    let new_oid = match git.stdout(OP, &repo_root, &["rev-parse", "HEAD"]).await {
        Ok(oid) => oid.trim().to_owned(),
        Err(err) => return AutoPullOutcome::Failed { detail: err.detail },
    };
    AutoPullOutcome::FastForwarded {
        old_oid: local_oid,
        new_oid,
    }
}

/// Runs automatic pull for a single project registered on `host`.
pub async fn run_auto_pull_for_project_id(
    host: &Host,
    project_id: &ProjectId,
) -> Option<AutoPullOutcome> {
    let project = {
        let Ok(projects) = host.inner.forge.projects() else {
            return None;
        };
        projects.get(project_id, true)?
    };
    Some(run_auto_pull_for_project(&Git::default(), &project).await)
}

/// Sweeps every live project registered on `host` and runs `auto_pull` for enabled projects.
pub async fn sweep_auto_pull(host: &Host) -> Vec<(ProjectId, AutoPullOutcome)> {
    let list = {
        let Ok(projects) = host.inner.forge.projects() else {
            return Vec::new();
        };
        projects.list(false)
    };
    let git = Git::default();
    let mut results = Vec::with_capacity(list.len());
    for project in list {
        let outcome = run_auto_pull_for_project(&git, &project).await;
        results.push((project.id, outcome));
    }
    results
}
