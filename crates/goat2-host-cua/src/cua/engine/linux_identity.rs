//! The app a Linux bind names for a window whose driver row names no program (#5789).
//!
//! The pinned Linux driver lists processes without a bundle id or executable (`goat-cu` AppInfo has no
//! executable field), and its capability manifest admits a Linux app only as an `executable` path (the rule
//! `desktop_apps/xdg.rs` follows for the @ picker). A bound window's app is therefore the program its process runs,
//! `/proc/<pid>/exe`; a `pid N` or name placeholder in the manifest is refused on every read. The identity fails
//! closed: this host and the processes above it (the GOAT desktop that started it) are excluded, a protected program
//! is excluded by any name the driver reports for it, a process the window list did not pin to one start is
//! refused, and a program GOAT cannot read is refused.

use std::path::Path;

use super::*;

/// The executable to approve and admit for the bound window of `pid`: `process_instance` is the start label the
/// window list gave for it, `names` the names the driver reported for the process and its window.
#[allow(
    clippy::result_large_err,
    reason = "the engine's AppError, as every bind step returns it"
)]
pub(super) fn bound_executable(
    pid: u64,
    process_instance: Option<&str>,
    names: &[&str],
) -> Result<String, AppError> {
    let excluded = || {
        not_sent(
            "app_excluded",
            "GOAT never controls this app.",
            "Do this step another way, or ask the person to do it.",
        )
    };
    let unknown = || {
        not_sent(
            "unsupported",
            "GOAT can't tell which program owns this window, so it can't control it.",
            "Pick another window from screen.discover().",
        )
    };
    let changed = || {
        not_sent(
            "stale_reference",
            "The window's process changed after it was listed.",
            "Call screen.discover() and bind the window again.",
        )
    };
    let proc_root = Path::new("/proc");
    if pid == 0 || goat_processes(proc_root).contains(&pid) {
        return Err(excluded());
    }
    let instance = process_instance
        .filter(|s| !s.is_empty())
        .ok_or_else(unknown)?;
    let same_start = || start_time(proc_root, pid).as_deref() == Some(instance);
    if !same_start() {
        return Err(changed());
    }
    let exe =
        std::fs::read_link(proc_root.join(pid.to_string()).join("exe")).map_err(|_| unknown())?;
    if !same_start() {
        return Err(changed());
    }
    let exe = exe
        .to_str()
        .filter(|p| p.starts_with('/') && !p.ends_with(" (deleted)"))
        .ok_or_else(unknown)?
        .to_owned();
    if std::iter::once(exe.as_str())
        .chain(names.iter().copied())
        .any(crate::cua::approvals::is_excluded)
    {
        return Err(excluded());
    }
    Ok(exe)
}

/// This host process and the process that started it: the GOAT desktop spawns the host itself, and its main process
/// owns GOAT's windows. Processes further up (the terminal or launcher that started GOAT) stay bindable, as in GOAT 1.
fn goat_processes(proc_root: &Path) -> Vec<u64> {
    let own = u64::from(std::process::id());
    let parent = parent_of(proc_root, own).filter(|p| *p > 1);
    std::iter::once(own).chain(parent).collect()
}

/// `PPid` from `/proc/<pid>/status`.
fn parent_of(proc_root: &Path, pid: u64) -> Option<u64> {
    let status = std::fs::read_to_string(proc_root.join(pid.to_string()).join("status")).ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:"))
        .and_then(|v| v.trim().parse().ok())
}

/// The process's start time (`/proc/<pid>/stat` field 22, clock ticks after boot), the label the driver reports as
/// `process_instance` for it.
fn start_time(proc_root: &Path, pid: u64) -> Option<String> {
    let stat = std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_whitespace().nth(19).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_and_the_process_that_started_it_are_never_bound() {
        let proc_root = Path::new("/proc");
        let own = u64::from(std::process::id());
        let parent = parent_of(proc_root, own).unwrap();
        assert_eq!(goat_processes(proc_root), [own, parent]);
        for pid in [own, parent] {
            let start = start_time(proc_root, pid);
            let error = bound_executable(pid, start.as_deref(), &[]).unwrap_err();
            assert_eq!(error.code(), "app_excluded");
        }
        // The terminal or launcher above the desktop is not GOAT.
        if let Some(grandparent) = parent_of(proc_root, parent).filter(|p| *p > 1) {
            assert!(!goat_processes(proc_root).contains(&grandparent));
        }
    }

    #[test]
    fn a_child_is_named_by_its_executable_and_a_protected_name_is_excluded() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = u64::from(child.id());
        let start = start_time(Path::new("/proc"), pid);
        let exe = bound_executable(pid, start.as_deref(), &["sleep"]);
        let protected = bound_executable(pid, start.as_deref(), &["sleep", "KeePassXC"]);
        let other_start = bound_executable(pid, Some("1"), &[]);
        let no_start = bound_executable(pid, None, &[]);
        let _ = child.kill();
        let _ = child.wait();
        let gone = bound_executable(pid, start.as_deref(), &[]);
        assert_eq!(
            exe.unwrap(),
            std::fs::canonicalize("/bin/sleep")
                .unwrap()
                .to_str()
                .unwrap()
        );
        assert_eq!(protected.unwrap_err().code(), "app_excluded");
        assert_eq!(other_start.unwrap_err().code(), "stale_reference");
        assert_eq!(no_start.unwrap_err().code(), "unsupported");
        assert_eq!(gone.unwrap_err().code(), "stale_reference");
    }
}
