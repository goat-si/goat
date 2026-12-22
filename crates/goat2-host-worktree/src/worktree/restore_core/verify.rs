//! Verifying a restored or interrupted worktree (v1 `restoreSnapshot.ts`, `restoreThreadWorkspace.ts`).

use super::*;

/// Port of v1 `verifyWorktreeRegistration` (`restoreSnapshot.ts:215-242`).
pub async fn verify_worktree_registration(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
) -> Result<(), String> {
    let common_of = async |cwd: &Path| -> Result<PathBuf, String> {
        let raw = git_text(
            git,
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            QUICK_TIMEOUT,
        )
        .await?;
        std::fs::canonicalize(cwd.join(&raw)).map_err(|_| "worktree registration".to_string())
    };
    let project_git = common_of(project_root).await?;
    let checkout_git = common_of(worktree_path).await?;
    let admin_raw = git_text(
        git,
        worktree_path,
        &["rev-parse", "--absolute-git-dir"],
        QUICK_TIMEOUT,
    )
    .await?;
    let admin =
        std::fs::canonicalize(&admin_raw).map_err(|_| "worktree registration".to_string())?;
    let registrations = project_git.join("worktrees");
    if checkout_git != project_git || admin.parent() != Some(registrations.as_path()) {
        return Err("repository or worktree registration".into());
    }
    let pointer = std::fs::read_to_string(admin.join("gitdir"))
        .map_err(|_| "worktree registration".to_string())?;
    let backlink = std::fs::canonicalize(admin.join(pointer.trim()))
        .map_err(|_| "worktree registration".to_string())?;
    let dotgit = std::fs::canonicalize(worktree_path.join(".git"))
        .map_err(|_| "worktree registration".to_string())?;
    if backlink != dotgit {
        return Err("worktree registration".into());
    }
    Ok(())
}

/// Port of v1 `verifyRestoredWorktree` (`restoreSnapshot.ts:244-290`).
pub async fn verify_restored_worktree(
    git: &Git,
    worktree_path: &Path,
    expected_path: &Path,
    branch: &str,
    expected_head: Option<&str>,
    snapshot_sha: Option<&str>,
) -> Result<(), String> {
    let cwd = std::fs::canonicalize(worktree_path).map_err(|_| "path".to_string())?;
    let expected = std::fs::canonicalize(expected_path).map_err(|_| "path".to_string())?;
    if cwd != expected {
        return Err("path".into());
    }
    let toplevel = git_text(git, &cwd, &["rev-parse", "--show-toplevel"], QUICK_TIMEOUT).await?;
    let toplevel_real = std::fs::canonicalize(&toplevel).map_err(|_| "toplevel".to_string())?;
    if toplevel_real != expected {
        return Err("toplevel".into());
    }
    let sym = git_text(git, &cwd, &["symbolic-ref", "HEAD"], QUICK_TIMEOUT).await?;
    if sym != format!("refs/heads/{branch}") {
        return Err("branch".into());
    }
    if let Some(expected_head) = expected_head {
        let head = git_text(git, &cwd, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
        if head != expected_head {
            return Err("head".into());
        }
    }
    if let Some(snap) = snapshot_sha {
        if !is_valid_oid(snap) {
            return Err("snapshot".into());
        }
        let sparse = git_text(
            git,
            &cwd,
            &[
                "config",
                "--type=bool",
                "--default=false",
                "core.sparseCheckout",
            ],
            QUICK_TIMEOUT,
        )
        .await?
        .starts_with("true");
        // Isolate both the unmutated staged-index `write-tree` and the working-tree `add -A` +
        // `write-tree` probes on a private `0600` index copy so verification never contends on
        // `.git/index.lock` or mutates the live index. Run the staged-index `write-tree` FIRST
        // before `add -A` modifies the isolated copy.
        let isolated =
            crate::worktree::isolated_index::IsolatedGitIndex::for_repo_async(cwd.clone())
                .await
                .map_err(|_| "verification".to_string())?;
        let env = vec![isolated.env_pair()];
        // `write-tree` and `add` write the copy, so they must not split it.
        let no_split = crate::worktree::isolated_index::NO_SPLIT_INDEX;
        let write_tree = [no_split.as_slice(), &["write-tree"]].concat();
        let actual_index_tree_bytes = git_raw(
            git,
            &cwd,
            &write_tree,
            env.clone(),
            None,
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
        let actual_index_tree = String::from_utf8_lossy(&actual_index_tree_bytes)
            .trim()
            .to_string();
        let expected_index_tree = git_text(
            git,
            &cwd,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{snap}^2^{{tree}}"),
            ],
            QUICK_TIMEOUT,
        )
        .await?;
        if actual_index_tree != expected_index_tree {
            return Err("index-tree".into());
        }
        let mut add_args = [no_split.as_slice(), &["add", "-A"]].concat();
        if sparse {
            add_args.push("--sparse");
        }
        add_args.push("--");
        git_raw(git, &cwd, &add_args, env.clone(), None, RESTORE_GIT_TIMEOUT).await?;
        let actual_tree_bytes =
            git_raw(git, &cwd, &write_tree, env, None, RESTORE_GIT_TIMEOUT).await?;
        let actual_tree = String::from_utf8_lossy(&actual_tree_bytes)
            .trim()
            .to_string();
        let expected_tree = git_text(
            git,
            &cwd,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{snap}^{{tree}}"),
            ],
            QUICK_TIMEOUT,
        )
        .await?;
        if actual_tree != expected_tree {
            return Err("worktree-tree".into());
        }
    }
    Ok(())
}

/// Port of v1 `verifyInterruptedRestore` (`restoreThreadWorkspace.ts:45-78`).
pub async fn verify_interrupted_restore(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    state: &RestorePendingState,
) -> Result<(), String> {
    if state.applied == Some(false) || (state.snapshot_sha.is_some() && state.applied != Some(true))
    {
        return Err("snapshot".into());
    }
    if !is_valid_oid(&state.head_sha) {
        return Err("head".into());
    }
    verify_worktree_registration(git, project_root, worktree_path).await?;
    let head = git_text(git, worktree_path, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
    if !is_valid_oid(&head) {
        return Err("head".into());
    }
    git_text(
        git,
        worktree_path,
        &[
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            &state.head_sha,
            &head,
        ],
        QUICK_TIMEOUT,
    )
    .await
    .map_err(|_| "head".to_string())?;
    verify_restored_worktree(git, worktree_path, worktree_path, branch, Some(&head), None).await
}

pub async fn is_present(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: &Path,
) -> bool {
    if !worktree_path.join(".git").exists() {
        return false;
    }
    !pending_marked(git, data_dir, worktree_path, Some(project_root)).await
}

// ---------------------------------------------------------------------------
// Stale admin entry cleanup (scoped only to THIS worktree, never other drives)
// ---------------------------------------------------------------------------

pub async fn forget_stale_entry_for_path(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
) -> Result<(), String> {
    if worktree_path.join(".git").exists() {
        return Ok(());
    }
    let Some(common) = common_git_dir(git, worktree_path, Some(project_root)).await else {
        return Ok(());
    };
    let worktrees_admin = common.join("worktrees");
    if !worktrees_admin.is_dir() {
        return Ok(());
    }
    let _admin = crate::worktree::admin::lock(git, project_root)
        .await
        .map_err(|e| {
            format!(
                "could not lock the repository's worktree list: {}",
                e.detail
            )
        })?;
    let Ok(entries) = std::fs::read_dir(&worktrees_admin) else {
        return Ok(());
    };
    let target_dotgit = worktree_path.join(".git");
    for entry in entries.flatten() {
        let admin_dir = entry.path();
        if !admin_dir.is_dir() {
            continue;
        }
        let Ok(pointer) = std::fs::read_to_string(admin_dir.join("gitdir")) else {
            continue;
        };
        let pointed = normalize(&admin_dir.join(pointer.trim()));
        if same_real_path(&pointed, &target_dotgit) {
            if admin_dir.join("locked").exists() {
                continue;
            }
            let _ = std::fs::remove_dir_all(&admin_dir);
        }
    }
    Ok(())
}
