//! One `git worktree` admin change at a time per repository.
//!
//! `git worktree add` reads every sibling's admin folder (`.git/worktrees/<name>/commondir`,
//! `gitdir`) to check the branch is not checked out elsewhere, while another `add` may still be
//! writing its own: three threads started at once in one project then fail with "failed to read
//! .git/worktrees/<name>/commondir". GOAT 2 runs `worktree add`, `remove` and `prune` one at a
//! time per repository (keyed by its canonical common git dir; other repositories stay parallel)
//! and retries once on git's known transient admin-folder and lock-file errors, for a git run
//! outside GOAT that races it. v1 runs them unserialized (GitVcsDriverCore.ts:3776-4345).
//!
//! The lock is held only around the one git call, never across another locked call, so nested
//! helpers (an inspection that prunes, inside a creation) cannot deadlock.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use tokio::sync::OwnedMutexGuard;

use super::git::{Git, GitCommandError, GitFailureReason, GitOptions, GitOutput};

static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Default::default);

/// The repository's key: its common git dir, resolved, case-folded where the file system
/// usually is (APFS default and Windows). Without a key neither command runs.
pub(super) async fn key(git: &Git, cwd: &Path) -> Result<PathBuf, GitCommandError> {
    // Plain `--git-common-dir` (git before 2.31 lacks `--path-format`) is relative to cwd.
    let common = git
        .stdout("worktree.admin", cwd, &["rev-parse", "--git-common-dir"])
        .await?;
    let common = cwd.join(common.trim());
    let real = common.canonicalize().map_err(|e| {
        GitCommandError::new(
            "worktree.admin",
            cwd,
            GitFailureReason::InvalidInput,
            format!(
                "Could not resolve the repository's git folder {}: {e}",
                common.display()
            ),
        )
    })?;
    Ok(if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(real.to_string_lossy().to_lowercase())
    } else {
        real
    })
}

/// Waits for the repository's admin lock.
pub async fn lock(git: &Git, cwd: &Path) -> Result<OwnedMutexGuard<()>, GitCommandError> {
    let key = key(git, cwd).await?;
    Ok(lock_key(key).await)
}

/// Waits for the repository's admin lock using an already-canonicalized common Git directory
/// (avoids re-probing bare repositories under `safe.bareRepository=explicit`).
pub async fn lock_resolved(common_dir: &Path) -> OwnedMutexGuard<()> {
    let key = if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(common_dir.to_string_lossy().to_lowercase())
    } else {
        common_dir.to_path_buf()
    };
    lock_key(key).await
}

async fn lock_key(key: PathBuf) -> OwnedMutexGuard<()> {
    let mutex = {
        let mut locks = LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = locks.get(&key).and_then(Weak::upgrade) {
            existing
        } else {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            locks.insert(key, Arc::downgrade(&lock));
            lock
        }
    };
    mutex.lock_owned().await
}

/// Git's messages for an admin folder another git process is writing, or a lock file it holds.
pub fn is_transient(text: &str) -> bool {
    let admin_read = text.contains("/worktrees/")
        && (text.contains("failed to read")
            || text.contains("commondir")
            || text.contains("gitdir"));
    let lock_file = text.contains(".lock") && text.contains("File exists");
    admin_read || lock_file
}

/// Runs one `git worktree` admin command under the repository's lock, retrying with bounded
/// backoff after transient failures when `may_retry` says the try left nothing behind. The lock is
/// shared with the git run ([`GitOptions::hold_until_exit`]): a cancelled caller lets go of it
/// only once the git it started has exited.
pub async fn run<'a, S: AsRef<str>, F: std::future::Future<Output = bool>>(
    git: &Git,
    operation: &'static str,
    cwd: &Path,
    args: &[S],
    opts: impl Fn() -> GitOptions<'a>,
    may_retry: impl Fn() -> F,
) -> Result<GitOutput, GitCommandError> {
    let held: Arc<dyn std::any::Any + Send + Sync> = Arc::new(lock(git, cwd).await?);
    let with_hold = || GitOptions {
        hold_until_exit: Some(held.clone()),
        ..opts()
    };
    const RETRY_DELAYS_MS: [u64; 3] = [50, 150, 300];
    let mut attempt = git.run(operation, cwd, args, with_hold()).await;
    for delay_ms in RETRY_DELAYS_MS {
        let transient = match &attempt {
            Err(e) => is_transient(&e.detail),
            Ok(out) => !out.success() && is_transient(&out.stderr),
        };
        if !transient || !may_retry().await {
            break;
        }
        tracing::info!(
            operation,
            cwd = %cwd.display(),
            delay_ms,
            "git worktree admin raced another git; retrying after backoff"
        );
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        attempt = git.run(operation, cwd, args, with_hold()).await;
    }
    attempt
}

#[cfg(test)]
mod tests {
    use super::is_transient;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancelled_admin_command_keeps_the_lock_until_its_git_is_gone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let pid_file = dir.path().join("pid");
        let fake = dir.path().join("fake-git");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nif [ \"$1\" = rev-parse ]; then echo .git; exit 0; fi\necho $$ > '{}.tmp'; mv '{0}.tmp' '{0}'\nexec sleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = super::Git::new(&fake);
        let cwd = dir.path().to_path_buf();
        let run = super::run(
            &git,
            "t",
            &cwd,
            &["worktree", "add"],
            || super::GitOptions {
                unbounded: true,
                ..Default::default()
            },
            || async { false },
        );
        // Cancel the run once its git has proved it started (bounded wait).
        let started = async {
            for _ in 0..400 {
                if pid_file.exists() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            panic!("the fake git never started");
        };
        let key = super::key(&git, &cwd).await.unwrap();
        tokio::select! {
            _ = run => panic!("the fake git does not finish"),
            () = started => {}
        }
        // The run is cancelled now. Its lock must not be free while its git may still run.
        let mutex = super::LOCKS
            .lock()
            .unwrap()
            .get(&key)
            .unwrap()
            .upgrade()
            .expect("cancelled git run must still hold live admin lock");
        assert!(
            mutex.try_lock().is_err(),
            "the lock was free the moment the run was cancelled"
        );
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let _next =
            tokio::time::timeout(std::time::Duration::from_secs(20), super::lock(&git, &cwd))
                .await
                .expect("the lock comes back once git is gone")
                .unwrap();
        // SAFETY: signal 0 only checks whether the process still exists (a zombie counts).
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(
            !alive,
            "the next admin command got the lock while git {pid} was still there"
        );
    }

    #[test]
    fn git_admin_races_are_transient_and_other_failures_are_not() {
        // P3-C's gate failure on juns-macbook-pro.
        assert!(is_transient(
            "fatal: failed to read .git/worktrees/t-a-1f2e3d/commondir: Undefined error: 0"
        ));
        assert!(is_transient(
            "fatal: Unable to create '/r/.git/worktrees/x/index.lock': File exists."
        ));
        assert!(!is_transient("fatal: a branch named 't/c' already exists"));
        assert!(!is_transient("fatal: '/w/t-a' already exists"));
    }

    #[tokio::test]
    async fn admin_locks_map_evicts_released_repo_entries() {
        let ephemeral: Vec<std::path::PathBuf> = (0..24)
            .map(|i| std::path::PathBuf::from(format!("/tmp/goat2-ephemeral-admin-lock-{i}")))
            .collect();
        for path in &ephemeral {
            let guard = super::lock_resolved(path).await;
            drop(guard);
        }
        let live = std::path::PathBuf::from("/tmp/goat2-live-admin-lock");
        let _keep = super::lock_resolved(&live).await;
        let locks = super::LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for path in &ephemeral {
            assert!(
                !locks.contains_key(path),
                "released ephemeral admin lock {} must be pruned",
                path.display()
            );
        }
        assert!(
            locks.contains_key(&live),
            "held admin lock {} must remain in map",
            live.display()
        );
    }
}
