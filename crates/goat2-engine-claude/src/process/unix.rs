#![cfg(unix)]
use super::Signal;
use std::io;
use std::process::Command;

/// The host's priority plus `nice`, capped at 19.
pub fn target_priority(nice: i32) -> i32 {
    // SAFETY: plain syscall. getpriority can legitimately return -1, so errno is cleared first.
    let current = unsafe {
        *errno_location() = 0;
        libc::getpriority(libc::PRIO_PROCESS, 0)
    };
    (current + nice).clamp(-20, 19)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

/// Returns false when the group no longer exists.
pub fn signal_group(pgid: u32, signal: Signal) -> bool {
    let sig = match signal {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: plain syscall on our own child's group id.
    let rc = unsafe { libc::kill(-(pgid as libc::pid_t), sig) };
    rc == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

pub fn group_alive(pgid: u32) -> bool {
    // SAFETY: signal 0 only checks existence.
    let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn group_rss_bytes(pgid: u32) -> io::Result<u64> {
    // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
    // the wait runs outside it.
    let mut ps = Command::new("/bin/ps");
    ps.args(["-A", "-o", "pgid=,rss="])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn())?.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("ps failed: {}", output.status)));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut total_kib: u64 = 0;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(group), Some(rss)) = (fields.next(), fields.next()) else {
            continue;
        };
        if group.parse::<u32>().ok() == Some(pgid) {
            total_kib += rss.parse::<u64>().unwrap_or(0);
        }
    }
    Ok(total_kib * 1024)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct MarkedProc {
    pub(super) pid: u32,
    pub(super) pgid: u32,
}

fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only probes process existence.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn signal_marked(proc: MarkedProc, host_pgid: u32, sig: libc::c_int) {
    if proc.pgid > 1 && proc.pgid != host_pgid {
        // SAFETY: signaling a detached descendant's own process group (never host's pgid).
        unsafe {
            libc::kill(-(proc.pgid as libc::pid_t), sig);
        }
    }
    // SAFETY: signaling the matched detached descendant directly.
    unsafe {
        libc::kill(proc.pid as libc::pid_t, sig);
    }
}

/// Parses `ps axeww -o pid=,uid=,pgid=,command=` output, keeping only processes owned by
/// `my_uid` (never PID 0/1, `self_pid`, or `parent_pid`) carrying exact `marker`.
#[cfg(any(not(target_os = "linux"), test))]
pub(super) fn parse_marked_ps_output(
    text: &str,
    marker: &str,
    my_uid: u32,
    self_pid: u32,
    parent_pid: u32,
) -> Vec<MarkedProc> {
    let mut found = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(pid_str), Some(uid_str), Some(pgid_str)) =
            (words.next(), words.next(), words.next())
        else {
            continue;
        };
        let (Ok(pid), Ok(uid), Ok(pgid)) = (
            pid_str.parse::<u32>(),
            uid_str.parse::<u32>(),
            pgid_str.parse::<u32>(),
        ) else {
            continue;
        };
        if pid <= 1 || pid == self_pid || pid == parent_pid || uid != my_uid {
            continue;
        }
        if words.any(|word| word == marker) {
            found.push(MarkedProc { pid, pgid });
        }
    }
    found
}

fn find_marked_processes(marker: &str) -> Vec<MarkedProc> {
    let self_pid = std::process::id();
    // SAFETY: geteuid and getppid have no side effects.
    let my_uid = unsafe { libc::geteuid() };
    let parent_pid = unsafe { libc::getppid() }.max(0) as u32;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let needle = marker.as_bytes();
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(pid) = name.parse::<u32>() else {
                continue;
            };
            if pid <= 1 || pid == self_pid || pid == parent_pid {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.uid() != my_uid {
                continue;
            }
            let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else {
                continue;
            };
            if environ.split(|b| *b == 0).any(|kv| kv == needle) {
                // SAFETY: plain syscall querying pgid of matched process.
                let pgid = unsafe { libc::getpgid(pid as libc::pid_t) };
                found.push(MarkedProc {
                    pid,
                    pgid: if pgid > 0 { pgid as u32 } else { 0 },
                });
            }
        }
        found
    }
    #[cfg(not(target_os = "linux"))]
    {
        // macOS BSD `ps axeww` appends each process's launch environment to `command`
        // (immune to COMMAND_MODE=unix2003; output is parsed in-memory and never logged).
        let mut ps = Command::new("/bin/ps");
        ps.args(["axeww", "-o", "pid=,uid=,pgid=,command="])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let Ok(child) = goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn()) else {
            return Vec::new();
        };
        let Ok(output) = child.wait_with_output() else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&output.stdout);
        parse_marked_ps_output(&text, marker, my_uid, self_pid, parent_pid)
    }
}

pub fn kill_detached_marked_now(marker: &str) {
    // SAFETY: getpgrp has no side effects.
    let host_pgid = unsafe { libc::getpgrp() }.max(0) as u32;
    for proc in find_marked_processes(marker) {
        signal_marked(proc, host_pgid, libc::SIGKILL);
    }
}

pub async fn sweep_detached_marked(marker: &str) -> bool {
    let marker_owned = marker.to_owned();
    let found = tokio::task::spawn_blocking(move || find_marked_processes(&marker_owned))
        .await
        .unwrap_or_default();
    if found.is_empty() {
        return false;
    }
    // SAFETY: getpgrp has no side effects.
    let host_pgid = unsafe { libc::getpgrp() }.max(0) as u32;
    for &proc in &found {
        signal_marked(proc, host_pgid, libc::SIGTERM);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(200);
    while tokio::time::Instant::now() < deadline && found.iter().any(|proc| pid_alive(proc.pid)) {
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    for &proc in &found {
        if pid_alive(proc.pid) {
            signal_marked(proc, host_pgid, libc::SIGKILL);
        }
    }
    true
}
