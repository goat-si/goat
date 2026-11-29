//! Checks a worktree launch before it is accepted.
//!
//! Ported from v1 `orchestration-v2/WorktreePreflight.ts:86-212` (`checkWorktreeBase`) with v1's
//! error wording (`:14-84`). Two deliberate differences, recorded in `docs/PROVENANCE.md`:
//!
//! - v1 fetches the base from origin here, before the send is accepted, and fetches it again
//!   during preparation. That puts a network round trip (minutes on a slow remote) in front of
//!   acceptance. GOAT 2 accepts first (PRD part5/worktree §3) and only checks here that the base has
//!   a remote to fetch from; the one fetch happens in preparation, where a failure gets Retry.
//! - v1 reuses an existing branch when that loses nothing (`reuseExistingBranch`); GOAT 2 does
//!   not port reuse yet, so any existing branch of that name is refused here.

use std::path::Path;

use super::create::resolve_worktree_base_remote;
use super::git::Git;
use super::list::{list_worktrees, worktree_branch_paths};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PreflightError {
    #[error("{}", not_repository_message(project_title, workspace_root, check_failed.as_deref()))]
    NotRepository {
        project_title: String,
        workspace_root: String,
        check_failed: Option<String>,
    },
    #[error(
        "Branch \"{branch}\" cannot be created in project \"{project_title}\": branch \"{conflicting_branch}\" exists."
    )]
    BranchConflict {
        project_title: String,
        branch: String,
        conflicting_branch: String,
    },
    #[error("{}", branch_message(branch, project_title, workspace_root, worktree_path.as_deref(), problem))]
    Branch {
        project_title: String,
        workspace_root: String,
        branch: String,
        worktree_path: Option<String>,
        problem: String,
    },
    #[error(
        "Base ref \"{base_ref}\" does not resolve to a commit in project \"{project_title}\" ({workspace_root})."
    )]
    BaseRef {
        project_title: String,
        workspace_root: String,
        base_ref: String,
    },
}

fn not_repository_message(title: &str, root: &str, failed: Option<&str>) -> String {
    match failed {
        None => format!("Project \"{title}\" ({root}) is not a Git repository."),
        Some(why) => format!(
            "GOAT could not check whether project \"{title}\" ({root}) is a Git repository ({why})."
        ),
    }
}

fn branch_message(
    branch: &str,
    title: &str,
    root: &str,
    at: Option<&str>,
    problem: &str,
) -> String {
    match at {
        None => format!(
            "Branch \"{branch}\" already exists in project \"{title}\" ({root}) and {problem}, so a new worktree cannot reuse it."
        ),
        Some(path) => format!(
            "Branch \"{branch}\" is already checked out at {path} in project \"{title}\" and {problem}, so a new worktree cannot reuse it."
        ),
    }
}

#[derive(Debug, Clone)]
pub struct WorktreeLaunch<'a> {
    pub project_title: &'a str,
    pub workspace_root: &'a Path,
    pub base_ref: &'a str,
    pub branch: Option<&'a str>,
    pub start_from_origin: bool,
}

async fn has_commit(git: &Git, cwd: &Path, reference: &str) -> bool {
    git.lenient(
        "worktree.preflight",
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{reference}^{{commit}}"),
        ],
    )
    .await
    .is_ok_and(|s| !s.is_empty())
}

/// v1 `hasRefNamed`: any branch, tag or remote-tracking ref of that name.
async fn has_ref_named(git: &Git, cwd: &Path, name: &str) -> bool {
    git.lenient(
        "worktree.preflight",
        cwd,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            &format!("refs/heads/{name}"),
            &format!("refs/tags/{name}"),
            &format!("refs/remotes/{name}"),
            &format!("refs/remotes/*/{name}"),
        ],
    )
    .await
    .is_ok_and(|s| !s.is_empty())
}

pub async fn check_worktree_base(
    git: &Git,
    launch: &WorktreeLaunch<'_>,
) -> Result<(), PreflightError> {
    let cwd = launch.workspace_root;
    let root_str = cwd.to_string_lossy().into_owned();
    let title = launch.project_title.to_string();
    match git
        .run(
            "worktree.preflight",
            cwd,
            &["rev-parse", "--show-toplevel"],
            super::git::GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) if out.success() && !out.stdout.trim().is_empty() => {}
        Ok(_) => {
            return Err(PreflightError::NotRepository {
                project_title: title,
                workspace_root: root_str,
                check_failed: None,
            });
        }
        Err(e) => {
            return Err(PreflightError::NotRepository {
                project_title: title,
                workspace_root: root_str,
                check_failed: Some(e.detail.lines().next().unwrap_or_default().to_string()),
            });
        }
    }
    if let Some(branch) = launch.branch {
        let names = git
            .lenient(
                "worktree.preflight",
                cwd,
                &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
            )
            .await
            .unwrap_or_default();
        let names: Vec<&str> = names.lines().collect();
        if let Some(conflict) = names
            .iter()
            .find(|e| e.starts_with(&format!("{branch}/")) || branch.starts_with(&format!("{e}/")))
        {
            return Err(PreflightError::BranchConflict {
                project_title: title,
                branch: branch.to_string(),
                conflicting_branch: (*conflict).to_string(),
            });
        }
        if names.contains(&branch) {
            let at = list_worktrees(git, "worktree.preflight", cwd)
                .await
                .ok()
                .and_then(|r| worktree_branch_paths(&r).get(branch).cloned());
            // Git prints real paths (macOS `/private/var/…` for `/var/…`).
            let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let main = at.as_deref().is_some_and(|p| {
                super::names::is_same_worktree_path(
                    &real(p).to_string_lossy(),
                    &real(cwd).to_string_lossy(),
                )
            });
            return Err(PreflightError::Branch {
                project_title: title,
                workspace_root: root_str,
                branch: branch.to_string(),
                worktree_path: at.map(|p| p.to_string_lossy().into_owned()),
                problem: if main {
                    "is the project's main checkout".into()
                } else {
                    "GOAT does not reuse existing branches yet".into()
                },
            });
        }
    }
    let base = launch.base_ref;
    // Git reads `-` as the previous checkout and `:/text` as a commit search.
    let local_base = base.starts_with(':')
        || has_commit(git, cwd, if base == "-" { "@{-1}" } else { base }).await;
    if local_base {
        return Ok(());
    }
    if launch.start_from_origin
        && matches!(
            resolve_worktree_base_remote(git, cwd, base).await,
            Ok(Some(_))
        )
    {
        return Ok(());
    }
    // `git worktree add` accepts remote-tracking branches; let git decide when any such ref exists.
    if has_ref_named(git, cwd, base).await {
        return Ok(());
    }
    // An empty repository (no HEAD commit) is left to git.
    if has_commit(git, cwd, "HEAD").await {
        return Err(PreflightError::BaseRef {
            project_title: title,
            workspace_root: root_str,
            base_ref: base.to_string(),
        });
    }
    Ok(())
}
