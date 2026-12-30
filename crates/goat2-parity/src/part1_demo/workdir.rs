use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::host::token;

pub(super) fn head_commit() -> String {
    crate::locked::output(Command::new("git").args([
        "describe",
        "--always",
        "--dirty",
        "--abbrev=12",
    ]))
    .ok()
    .filter(|o| o.status.success())
    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    .unwrap_or_else(|| "unknown (not run from a git checkout)".into())
}

/// The mark a work directory this run created carries; cleanup removes only marked directories.
pub(super) const OWNER_MARK: &str = ".goat2-part1-demo-owned";

/// A new directory this run owns, under base (default: the lane scratch folder). It is created with
/// create_dir, so an existing path is refused and cleanup can never remove anything this run did
/// not make (review r1: --work used to take an existing directory and delete it afterwards).
pub(super) fn owned_work_root(base: Option<PathBuf>) -> Result<PathBuf, String> {
    let base = base.unwrap_or_else(default_work_base);
    std::fs::create_dir_all(&base).map_err(|e| format!("work base {}: {e}", base.display()))?;
    // Scratch is overwritten, not accumulated (AGENTS.md "Worktrees, disk and caches"): work dirs
    // an earlier run left (--keep-work, a crash) are removed first, only the ones this demo marked.
    for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // A dir whose run is still alive (another demo or a reviewer using the same base) is
        // left alone (review r4).
        if name.starts_with("goat2-part1-demo-") && !owner_alive(&e.path()) {
            remove_owned(&e.path());
        }
    }
    let root = base.join(format!(
        "goat2-part1-demo-{}-{}",
        std::process::id(),
        token()
    ));
    std::fs::create_dir(&root).map_err(|e| format!("work dir {}: {e}", root.display()))?;
    std::fs::write(root.join(OWNER_MARK), std::process::id().to_string())
        .map_err(|e| e.to_string())?;
    Ok(root)
}

/// The default work base: the lane's scratch folder (AGENTS.md: build and run output lives in fixed
/// folders, never in /tmp), else the system temp dir when HOME is unset.
fn default_work_base() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/goat2/scratch/goat2_parity/part1-demo"))
        .unwrap_or_else(std::env::temp_dir)
}

/// Whether the run that made a marked work dir is still alive: the mark holds its PID.
fn owner_alive(root: &Path) -> bool {
    let Some(pid) = std::fs::read_to_string(root.join(OWNER_MARK))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return false;
    };
    pid == std::process::id()
        || crate::locked::status(
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(Stdio::null()),
        )
        .is_ok_and(|s| s.success())
}

/// Remove a work directory, only if owned_work_root made it.
pub(super) fn remove_owned(root: &Path) -> bool {
    root.join(OWNER_MARK).is_file() && std::fs::remove_dir_all(root).is_ok()
}
