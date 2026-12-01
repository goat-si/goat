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

/// Parses `lsof -n -u <uid> -F pn` (v1 `findOpenHandles` :55-77): complete only with no stderr and
/// exit 0, or exit 1 with nothing listed.
pub fn parse_lsof(stdout: &str, stderr: &str, exit_code: Option<i32>) -> OpenHandles {
    let complete =
        stderr.is_empty() && (exit_code == Some(0) || (exit_code == Some(1) && stdout.is_empty()));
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

/// Runs lsof once for this user, 10 s at most (v1 `runLsof`). Windows: incomplete, no holders.
pub async fn find_open_handles() -> OpenHandles {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let run = tokio::process::Command::new("lsof")
            .args(["-n", "-u", &uid.to_string(), "-F", "pn"])
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(Duration::from_secs(10), run).await {
            Ok(Ok(out)) => parse_lsof(
                &String::from_utf8_lossy(&out.stdout),
                &String::from_utf8_lossy(&out.stderr),
                out.status.code(),
            ),
            _ => OpenHandles::default(),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = Duration::ZERO;
        OpenHandles::default()
    }
}
