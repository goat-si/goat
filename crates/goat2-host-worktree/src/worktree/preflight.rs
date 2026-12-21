//! Checks a worktree launch before it is accepted.
//!
//! Ported from v1 `orchestration-v2/WorktreePreflight.ts:86-212` (`checkWorktreeBase`) with v1's
//! error wording (`:14-84`). Deliberate differences, recorded in `docs/PROVENANCE.md`:
//!
//! - v1 fetches the base from origin here, before the send is accepted, and fetches it again
//!   during preparation. That puts a network round trip (minutes on a slow remote) in front of
//!   acceptance. GOAT 2 accepts first (PRD part5/worktree §3) and only checks here that the base has
//!   a remote to fetch from; the one fetch happens in preparation, where a failure gets Retry.
//! - v1 calls any failed `rev-parse --show-toplevel` "not a Git repository". GOAT 2 reads the
//!   folder first (bounded, [`super::folder_access`]) and reads git's error, so a missing or
//!   unmounted volume, a permission (macOS privacy) refusal, an I/O error or a stalled volume is
//!   named as such and can be retried (#4106: an external SSD's `Interrupted system call`).
//!
//! A branch an earlier attempt left is accepted when reusing it loses nothing, as v1
//! (`WorktreePreflight.ts:157-186`); preparation then continues it with `reuse_existing_branch`.

use std::path::Path;

use super::create::{
    classify_fetch_target, inspect_existing_branch, resolve_worktree_base_remote,
    unique_commits_problem,
};
use super::folder_access::{
    FolderAccessError, classify_git_failure, git_system_error, probe_folder,
};
use super::git::Git;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PreflightError {
    #[error("{}", not_repository_message(project_title, workspace_root, check_failed.as_deref()))]
    NotRepository {
        project_title: String,
        workspace_root: String,
        check_failed: Option<String>,
    },
    /// The project folder cannot be read (missing or unmounted, refused, failing or stalled):
    /// nothing says it is not a repository, and a retry can succeed once it is back (#4106).
    #[error("{}", problem.describe(&format!("Project \"{project_title}\" ({workspace_root})")))]
    FolderUnavailable {
        project_title: String,
        workspace_root: String,
        problem: FolderAccessError,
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

/// Check repository membership (including bare repositories) without requiring a commit or
/// validating the base ref. Returns the effective [`Git`] handle (with `GIT_DIR` set for bare repos).
pub async fn check_repository(
    git: &Git,
    workspace_root: &Path,
    project_title: &str,
) -> Result<Git, PreflightError> {
    let cwd = workspace_root;
    let root_str = cwd.to_string_lossy().into_owned();
    let title = project_title.to_string();
    let unavailable = |problem| PreflightError::FolderUnavailable {
        project_title: title.clone(),
        workspace_root: root_str.clone(),
        problem,
    };
    // A folder GOAT cannot read is never called "not a Git repository" (#4106): read it first,
    // bounded, so a missing, refused, failing or stalled volume is named as such.
    if let Err(problem) = probe_folder(cwd).await {
        return Err(unavailable(problem));
    }
    let mut effective_git = git.clone();
    match git
        .run(
            "worktree.preflight",
            cwd,
            &["rev-parse", "--show-toplevel"],
            super::git::GitOptions {
                allow_non_zero_exit: true,
                // git's and the system's messages in English, for classify_git_failure.
                env: vec![("LC_ALL".to_owned(), "C".to_owned())],
                ..Default::default()
            },
        )
        .await
    {
        Ok(out)
            if out.success()
                && super::git::complete("worktree.preflight", cwd, &out).is_ok()
                && !out.stdout.trim().is_empty() => {}
        Ok(out) => {
            // git could not read the folder (`Unable to read current working directory:
            // Interrupted system call` on a stalling external SSD).
            if !out.success()
                && let Some(problem) = classify_git_failure(&out.stderr)
            {
                return Err(unavailable(problem));
            }
            // Bare repositories fail `--show-toplevel` (and under `safe.bareRepository=explicit`
            // require explicit `GIT_DIR`); probe `--is-bare-repository --git-common-dir` explicitly.
            if let Ok(Some(common)) = super::managed_repo::probe_bare_repo(git, cwd).await {
                effective_git = git.for_bare_repo(&common);
            } else {
                return Err(PreflightError::NotRepository {
                    project_title: title,
                    workspace_root: root_str,
                    // A system error about another file (git's config) means git could not check.
                    check_failed: if out.success() {
                        None
                    } else {
                        git_system_error(&out.stderr)
                    },
                });
            }
        }
        Err(e) => {
            // Git did not start, stalled or timed out: blame the folder only when a second read
            // of it fails too (it may have gone between the first read and git).
            if let Err(problem) = probe_folder(cwd).await {
                return Err(unavailable(problem));
            }
            return Err(PreflightError::NotRepository {
                project_title: title,
                workspace_root: root_str,
                check_failed: Some(e.detail.lines().next().unwrap_or_default().to_string()),
            });
        }
    }
    Ok(effective_git)
}

pub async fn check_worktree_base(
    git: &Git,
    launch: &WorktreeLaunch<'_>,
) -> Result<(), PreflightError> {
    let effective_git = check_repository(git, launch.workspace_root, launch.project_title).await?;
    let cwd = launch.workspace_root;
    let root_str = cwd.to_string_lossy().into_owned();
    let title = launch.project_title.to_string();
    let git = &effective_git;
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
        // A branch left by an earlier attempt is reused when that loses nothing; an unresolvable
        // base leaves the decision to preparation, which fetches it first.
        if let Ok(Some(state)) = inspect_existing_branch(git, cwd, branch, launch.base_ref).await {
            // Git prints real paths (macOS `/private/var/…` for `/var/…`).
            let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let main = state
                .worktree_path
                .as_deref()
                .is_some_and(|p| real(p) == real(cwd));
            let problem = if state.unique_commits > 0 {
                Some(unique_commits_problem(
                    state.unique_commits,
                    launch.base_ref,
                ))
            } else if state.dirty {
                Some("has uncommitted changes there".to_string())
            } else if main {
                Some("is the project's main checkout".to_string())
            } else {
                None
            };
            if let Some(problem) = problem {
                return Err(PreflightError::Branch {
                    project_title: title,
                    workspace_root: root_str,
                    branch: branch.to_string(),
                    worktree_path: state
                        .worktree_path
                        .map(|p| p.to_string_lossy().into_owned()),
                    problem,
                });
            }
        }
    }
    let base = launch.base_ref;
    // Git reads `-` as the previous checkout and `:/text` as a commit search.
    let local_base = base.starts_with(':')
        || has_commit(git, cwd, if base == "-" { "@{-1}" } else { base }).await;
    if local_base {
        return Ok(());
    }
    if matches!(
        resolve_worktree_base_remote(git, cwd, base).await,
        Ok(Some(_))
    ) {
        return Ok(());
    }
    // Validated commit OIDs and safe remote branch refs are fetched during preparation;
    // refspec syntax (`:`, `+`, `*`) is rejected right here.
    let remotes: Vec<String> = git
        .lenient("worktree.preflight", cwd, &["remote"])
        .await
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .filter(|r| !r.is_empty())
        .collect();
    if classify_fetch_target(base, &remotes).is_some() {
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
