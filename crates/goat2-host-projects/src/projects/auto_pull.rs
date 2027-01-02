//! Safe fast-forward-only automatic pull (`auto_pull`) for project repositories.
//!
//! When a project enables `auto_pull == Some(true)`, this module delegates to
//! [`crate::worktree::safe_sync`] to audit repository git config, enforce `GIT_REFLOG_ACTION`
//! provenance, run a `git merge-tree --write-tree` dry-run, and fast-forward with
//! `--ff-only --no-autostash --no-overwrite-ignore`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::Project;

use crate::worktree::git::{Git, GitOptions};
use crate::worktree::safe_sync::{ReflogProvenance, SafeSyncOutcome, safe_ff_sync_upstream};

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
    /// On an external volume macOS has not allowed yet.
    SkippedVolumeNotAllowed,
    SkippedNotGitRepo,
    SkippedDetachedHead,
    SkippedNoUpstream,
    SkippedDirty,
    /// Repository-local or worktree-local git config contains unsafe overrides.
    RejectedUnsafeConfig {
        keys: Vec<String>,
    },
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

/// [run_auto_pull_for_project] for the timed sweep, which must not make macOS ask about an external volume.
pub async fn sweep_auto_pull_for_project(git: &Git, project: &Project) -> AutoPullOutcome {
    let root = Path::new(project.workspace_root.as_str());
    if project.auto_pull == Some(true)
        && !goat2_engine_api::external_volume::background_may_read(root)
    {
        return AutoPullOutcome::SkippedVolumeNotAllowed;
    }
    run_auto_pull_for_project(git, project).await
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
    let _repo_lock = auto_pull_lock_for(root).lock_owned().await;

    let null_hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    let repo_check = match git
        .run(
            OP,
            root,
            &[
                "-c",
                "core.fsmonitor=false",
                "-c",
                null_hooks,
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

    let provenance = match ReflogProvenance::for_automated_pull("auto-pull") {
        Ok(p) => p,
        Err(err) => {
            return AutoPullOutcome::Failed {
                detail: err.to_string(),
            };
        }
    };

    match safe_ff_sync_upstream(git, &repo_root, &git_dir, &provenance, true).await {
        SafeSyncOutcome::UpToDate { head_oid } => AutoPullOutcome::UpToDate { head_oid },
        SafeSyncOutcome::AheadOfTarget {
            local_oid,
            target_oid,
        } => AutoPullOutcome::AheadOfUpstream {
            local_oid,
            remote_oid: target_oid,
        },
        SafeSyncOutcome::FastForwarded {
            old_oid, new_oid, ..
        } => AutoPullOutcome::FastForwarded { old_oid, new_oid },
        SafeSyncOutcome::RejectedUnsafeConfig { violations } => {
            let keys: Vec<String> = violations.into_iter().map(|v| v.key).collect();
            tracing::warn!(
                project_id = %project.id.as_str(),
                keys = ?keys,
                "auto_pull skipped repository with unsafe local git config overrides"
            );
            AutoPullOutcome::RejectedUnsafeConfig { keys }
        }
        SafeSyncOutcome::RejectedDirty => AutoPullOutcome::SkippedDirty,
        SafeSyncOutcome::RejectedDetachedHead => AutoPullOutcome::SkippedDetachedHead,
        SafeSyncOutcome::RejectedNoUpstream => AutoPullOutcome::SkippedNoUpstream,
        SafeSyncOutcome::RejectedNonFastForward {
            local_oid,
            target_oid,
        } => AutoPullOutcome::SkippedDiverged {
            local_oid,
            remote_oid: target_oid,
        },
        SafeSyncOutcome::RejectedMergeTreeMismatch {
            expected_tree_oid,
            actual_tree_oid,
        } => AutoPullOutcome::Failed {
            detail: format!(
                "merge-tree dry-run mismatch: expected {expected_tree_oid}, got {actual_tree_oid}"
            ),
        },
        SafeSyncOutcome::Failed { detail } => AutoPullOutcome::Failed { detail },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::{PROJECTS_FILE_NAME, ProjectCreate, Projects, ProjectsOptions};
    use goat2_contracts::{ProjectId, ProjectText};

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[tokio::test]
    async fn auto_pull_rejects_unsafe_config_and_records_reflog_provenance() {
        let tmp = tempfile::tempdir().unwrap();
        let (r, p, c) = (
            tmp.path().join("r.git"),
            tmp.path().join("p"),
            tmp.path().join("c"),
        );
        std::fs::create_dir_all(&r).unwrap();
        run_git(&r, &["init", "--bare", "-q", "-b", "main"]);
        run_git(tmp.path(), &["clone", "-q", r.to_str().unwrap(), "p"]);
        std::fs::write(p.join("README.md"), "base\n").unwrap();
        for a in [
            &["add", "."][..],
            &["commit", "-q", "-m", "base"],
            &["push", "-q", "-u", "origin", "main"],
        ] {
            run_git(&p, a);
        }
        run_git(tmp.path(), &["clone", "-q", r.to_str().unwrap(), "c"]);
        std::fs::write(p.join("NEXT.txt"), "remote\n").unwrap();
        for a in [
            &["add", "."][..],
            &["commit", "-q", "-m", "next"],
            &["push", "-q", "origin", "main"],
        ] {
            run_git(&p, a);
        }
        let projects = Projects::open(ProjectsOptions {
            path: tmp.path().join("data").join(PROJECTS_FILE_NAME),
            home: Some(tmp.path().to_path_buf()),
            fsync: false,
        })
        .unwrap();
        let mut proj = projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj_safe_sync"),
                title: ProjectText::parse("safe-sync").unwrap(),
                workspace_root: c.to_string_lossy().into_owned(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        proj.auto_pull = Some(true);
        let (git, head0) = (Git::default(), run_git(&c, &["rev-parse", "HEAD"]));
        run_git(&c, &["config", "--local", "core.fsmonitor", "./evil.sh"]);
        assert_eq!(
            run_auto_pull_for_project(&git, &proj).await,
            AutoPullOutcome::RejectedUnsafeConfig {
                keys: vec!["core.fsmonitor".to_owned()]
            }
        );
        assert_eq!(run_git(&c, &["rev-parse", "HEAD"]), head0);
        assert!(!c.join("NEXT.txt").exists());
        run_git(&c, &["config", "--local", "--unset-all", "core.fsmonitor"]);
        assert!(matches!(
            run_auto_pull_for_project(&git, &proj).await,
            AutoPullOutcome::FastForwarded { .. }
        ));
        assert!(
            run_git(&c, &["log", "-g", "-1", "--format=%gs", "HEAD"])
                .starts_with("goat2-safe-sync:auto-pull")
        );
    }
}
