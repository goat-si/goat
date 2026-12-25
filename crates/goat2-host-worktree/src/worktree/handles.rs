//! Processes with files open under a folder: v1 `apps/server/src/worktreeSnapshots/openHandles.ts`
//! @ `916b5ccc1b2` (`runLsof` :16-34, `findOpenHandles` :42-79). One `lsof -n -u <uid> -F pn` lists
//! this user's open files, read right before each worktree's final check (as v1), and matched by
//! real path.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// v1 `{complete, holders}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenHandles {
    /// `false` when lsof could not list everything (or is not available on this platform).
    pub complete: bool,
    pub holders: Vec<(u32, PathBuf)>,
}

impl OpenHandles {
    /// The first process holding a file at or under `root` (compared after realpath, as v1).
    pub fn first_under(&self, root: &Path) -> Option<u32> {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        self.holders
            .iter()
            .find(|(_, p)| p.starts_with(&root))
            .map(|(pid, _)| *pid)
    }
}

/// Parses `lsof -w -n -u <uid> -F pn` (v1 `findOpenHandles` :55-77). Complete when lsof exits 0, or
/// exits 1 with nothing listed. v1 also required an empty stderr; lsof writes warnings there that do
/// not concern this user's files (lidge 2026-12-01: "can't stat() fuse.portal file system
/// /run/user/<other uid>/doc ... may be incomplete", exit 0), and those made every check
/// incomplete, so worktrees with changes could never be removed. With `-w` lsof drops warnings;
/// an error still shows in its exit status. `stderr` is kept for the log only.
pub fn parse_lsof(stdout: &str, stderr: &str, exit_code: Option<i32>) -> OpenHandles {
    let complete = exit_code == Some(0) || (exit_code == Some(1) && stdout.is_empty());
    if !complete {
        tracing::info!(
            exit = ?exit_code,
            stderr = %stderr.lines().next().unwrap_or(""),
            "lsof could not list every open file; worktrees with changes are kept"
        );
    }
    let mut holders = Vec::new();
    let mut pid: Option<u32> = None;
    for line in stdout.lines() {
        if let Some(v) = line.strip_prefix('p') {
            pid = v.parse::<u32>().ok().filter(|p| *p > 0);
        } else if let (Some(name), Some(p)) = (line.strip_prefix('n'), pid) {
            let path = PathBuf::from(name);
            if path.is_absolute() {
                holders.push((p, path));
            }
        }
    }
    OpenHandles { complete, holders }
}

/// Replaces lsof for this process (v1 `OpenHandleRunnerRef`, openHandles.ts:37-40: "tests replace it
/// so results do not depend on the host's lsof"). Tests only; production never sets it.
#[doc(hidden)]
pub static TEST_RUNNER: std::sync::OnceLock<fn() -> OpenHandles> = std::sync::OnceLock::new();

/// Runs lsof once for this user, 30 s at most (v1 `runLsof` gave it 10 s; a loaded Linux gate
/// machine needs more headroom). Windows: incomplete, no holders.
pub async fn find_open_handles() -> OpenHandles {
    if let Some(runner) = TEST_RUNNER.get() {
        return runner();
    }
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let lsof = goat2_host_kit::fenced_start::system_command_off_runtime("lsof").await;
        let mut lsof = match lsof {
            Ok(lsof) => lsof,
            Err(e) => {
                goat2_host_kit::fenced_start::log_refusal("lsof", &e);
                tracing::info!(error = %e, "lsof could not run; worktrees with changes are kept");
                return OpenHandles::default();
            }
        };
        lsof.args(["-w", "-n", "-u", &uid.to_string(), "-F", "pn"])
            .kill_on_drop(true);
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let run = goat2_engine_api::spawn_guard::tokio_output(&mut lsof);
        match tokio::time::timeout(Duration::from_secs(30), run).await {
            Ok(Ok(out)) => parse_lsof(
                &String::from_utf8_lossy(&out.stdout),
                &String::from_utf8_lossy(&out.stderr),
                out.status.code(),
            ),
            Ok(Err(e)) => {
                tracing::info!(error = %e, "lsof could not run; worktrees with changes are kept");
                OpenHandles::default()
            }
            Err(_) => {
                tracing::info!("lsof did not answer within 30 s; worktrees with changes are kept");
                OpenHandles::default()
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = Duration::ZERO;
        OpenHandles::default()
    }
}

// lsof output names POSIX paths, which are not absolute on Windows (no lsof there).
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    // lidge 2026-12-01: exit 0 with fuse.portal warnings for other users' mounts is complete.
    #[test]
    fn warnings_with_exit_zero_are_complete_and_errors_are_not() {
        let warn = "lsof: WARNING: can't stat() fuse.portal file system /run/user/1001/doc\n      Output information may be incomplete.\n";
        let h = parse_lsof("p12\nn/a/b\n", warn, Some(0));
        assert!(h.complete);
        assert_eq!(h.holders, vec![(12, PathBuf::from("/a/b"))]);
        assert!(
            parse_lsof("", warn, Some(1)).complete,
            "nothing open, exit 1"
        );
        assert!(
            !parse_lsof("p12\nn/a/b\n", "", Some(1)).complete,
            "exit 1 with output"
        );
        assert!(!parse_lsof("", "lsof: error", Some(2)).complete);
        assert!(!parse_lsof("", "", None).complete, "killed");
    }
}
