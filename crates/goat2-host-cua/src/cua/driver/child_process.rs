//! Liveness checks and signals for the driver child process and its process group.

#[cfg(unix)]
pub(super) fn is_child_pid_running(pid: u32) -> bool {
    let pid_id = libc::id_t::from(pid);
    if pid_id <= 1 {
        return false;
    }
    // SAFETY: siginfo_t is plain data; zeroed is a valid initial state.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: non-reaping query of this process's own child.
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid_id,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if r != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    let exited = unsafe { info.si_pid() } != 0;
    #[cfg(target_os = "macos")]
    let exited = info.si_pid != 0;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let exited = false;
    !exited
}

#[cfg(unix)]
pub(super) fn is_child_leader_unreaped(pid: u32) -> bool {
    let pid = libc::id_t::from(pid);
    if pid <= 1 {
        return false;
    }
    // SAFETY: siginfo_t is plain data, zeroed is a valid value; waitid only writes it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: a read of this process's own child state; nothing is reaped (WNOWAIT).
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    r == 0
}

#[cfg(unix)]
pub(super) fn process_group_alive(pid: u32) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if raw_pid <= 1 {
        return false;
    }
    // SAFETY: signal 0 checks only whether any process remains in the group.
    let r = unsafe { libc::killpg(raw_pid, 0) };
    if r == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
pub(super) fn signal_child(pid: u32, is_process_group: bool, sig: libc::c_int) {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if is_process_group {
        // SAFETY: signals only the process group whose leader is our unreaped child.
        unsafe {
            libc::killpg(raw_pid, sig);
        }
    } else {
        // SAFETY: signals only our own unreaped direct child process.
        unsafe {
            libc::kill(raw_pid, sig);
        }
    }
}
