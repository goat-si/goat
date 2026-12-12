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
