//! Submodule checkout in a created worktree and releasing a created worktree.

use super::*;

/// For a Retry that continues a recorded checkout: finishes its submodule update when an earlier
/// attempt left a submodule not checked out (stopped during the update, or the update failed).
/// `requested` is the launch's choice (`None`: the project's file, else recursive). Returns
/// what the update did, or `None` when nothing was left to do. Same rules as at creation: no time
/// limit, a stop kills it.
pub async fn finish_submodules(
    git: &Git,
    worktree: &Path,
    requested: Option<SubmoduleMode>,
    log: LineSink<'_>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Option<SubmoduleOutcome> {
    if !worktree.join(".gitmodules").exists() {
        return None;
    }
    let mode = requested.unwrap_or_else(|| project_file_submodules(worktree));
    if mode == SubmoduleMode::None {
        return None;
    }
    let mut args = vec!["submodule", "status"];
    if mode == SubmoduleMode::Recursive {
        args.push("--recursive");
    }
    // '-' not initialized, '+' not at the recorded commit, 'U' conflicted. When status cannot
    // tell, update anyway: the update is idempotent.
    let pending = match git.run(OP, worktree, &args, GitOptions::default()).await {
        Ok(status) => status
            .stdout
            .lines()
            .any(|line| matches!(line.as_bytes().first(), Some(b'-' | b'+' | b'U'))),
        Err(_) => true,
    };
    if !pending {
        return None;
    }
    log("Finishing the submodule update an earlier attempt left undone.");
    Some(update_submodules(git, worktree, mode, log, cancel).await)
}

/// `GitVcsDriverCore.ts:4198-4315`: `worktree add` leaves submodules empty, which can omit a
/// project's skills, tools or source. Bounded by [`WORKTREE_ADD_STALL`] (no total cap while
/// progress continues) and [`NON_INTERACTIVE_ENV`] so private/hung `.gitmodules` never pop OS
/// credential prompts or wedge worktree preparation. A failure is reported, not fatal. A stop
/// (`cancel` set) ends it at once: the run is dropped, which kills git's process group.
pub(super) async fn update_submodules(
    git: &Git,
    worktree: &Path,
    mode: SubmoduleMode,
    log: LineSink<'_>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> SubmoduleOutcome {
    if mode == SubmoduleMode::None {
        return SubmoduleOutcome {
            mode,
            ok: true,
            detail: None,
        };
    }
    let run = async {
        git.run(OP, worktree, &["submodule", "init"], GitOptions::default())
            .await?;
        let mut args = vec!["submodule", "update", "--init", "--progress"];
        if mode == SubmoduleMode::Recursive {
            args.push("--recursive");
        }
        git.run(OP, worktree, &args, submodule_update_options(log))
            .await
    };
    let stopped = async move {
        match cancel {
            // A dropped sender cannot stop it any more.
            Some(mut c) => {
                if c.wait_for(|stop| *stop).await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            None => std::future::pending().await,
        }
    };
    let result = tokio::select! {
        biased;
        () = stopped => {
            log("Submodule update stopped.");
            return SubmoduleOutcome {
                mode,
                ok: false,
                detail: Some("Submodule update stopped.".into()),
            };
        }
        result = run => result,
    };
    match result {
        Ok(_) => SubmoduleOutcome {
            mode,
            ok: true,
            detail: None,
        },
        Err(e) => {
            tracing::warn!(target: "goat2_host_worktree::worktree::create", path = %worktree.display(), "worktree submodule checkout failed; submodules may be incomplete");
            SubmoduleOutcome {
                mode,
                ok: false,
                detail: Some(e.detail),
            }
        }
    }
}

pub fn submodule_update_options(log: LineSink<'_>) -> GitOptions<'_> {
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    env.push(("LANGUAGE".into(), "C".into()));
    GitOptions {
        env,
        stall: Some(WORKTREE_ADD_STALL),
        on_line: Some(log),
        fallback_detail: Some("git submodule update failed"),
        ..Default::default()
    }
}

pub(super) async fn registered_with(git: &Git, cwd: &Path, path: &Path, reason: &str) -> bool {
    let physical = real(path);
    let Ok(records) = list_worktrees(git, OP, cwd).await else {
        return false;
    };
    records.iter().any(|r| {
        r.locked.as_deref() == Some(reason)
            && (is_same_worktree_path(&r.path.to_string_lossy(), &path.to_string_lossy())
                || is_same_worktree_path(&r.path.to_string_lossy(), &physical.to_string_lossy()))
    })
}

pub(super) async fn unlock_if_ours(git: &Git, cwd: &Path, path: &Path, reason: &str) {
    #[cfg(test)]
    test_hooks::pause_before_unlock(path).await;
    if !registered_with(git, cwd, path, reason).await {
        return;
    }
    let path = path.to_string_lossy().into_owned();
    if let Err(e) = git
        .run(
            OP,
            cwd,
            &["worktree", "unlock", "--", &path],
            GitOptions::default(),
        )
        .await
    {
        tracing::warn!(target: "goat2_host_worktree::worktree::create", worktree = %path, error = %e, "could not unlock the created worktree");
    }
}

/// Unlocks the worktree GOAT created, when its lock is still GOAT's (v1 `release`,
/// `GitVcsDriverCore.ts:3969-3980`). Best effort: a failure is logged.
pub async fn release_worktree(git: &Git, cwd: &Path, created: &CreatedWorktree) {
    let Some(reason) = &created.lock_reason else {
        return;
    };
    // Armed until the unlock finished, so a cancelled release still unlocks.
    let guard = LockGuard {
        git: git.clone(),
        cwd: cwd.to_path_buf(),
        path: created.path.clone(),
        reason: reason.clone(),
        armed: AtomicBool::new(true),
    };
    unlock_if_ours(git, cwd, &created.path, reason).await;
    ACTIVE_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(reason);
    guard.disarm();
}
