use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReapState {
    /// Direct child `pid` has not been reaped by `waitpid` yet; because `pid` remains our
    /// unreaped direct child, XNU guarantees neither PID `pid` nor PGID `pid` can be recycled
    /// by any unrelated process.
    Unreaped(libc::pid_t),
    /// A single blocking reaper exclusively owns waiting for leader `pid`, draining any
    /// descendants in PGID `pid` while `pid` remains unreaped as the kernel ownership anchor,
    /// and calling `waitpid(pid, 0)` only once PGID `pid` is empty.
    Reaping,
    /// Leader `pid` exited, all PGID `pid` descendants exited before `waitpid`, and `pid` has
    /// now been reaped (or `waitid` confirmed `ECHILD`); zero signals may ever be sent again.
    Reaped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LeaderState {
    Running,
    Zombie,
    NotOurChild,
    /// waitid failed with an error other than ECHILD/EINTR: neither alive nor gone is
    /// proven, so callers send no signal, reap nothing and keep the stop unconfirmed.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReapPoll {
    StillRunning,
    Reaping,
    Reaped,
}

/// `<sys/proc_info.h>`: list PIDs belonging to a single process group (`pgid`).
const PROC_PGRP_ONLY: u32 = 2;

/// Queries our direct child `pid` WITHOUT reaping (`WNOWAIT`), retrying `EINTR`.
fn query_leader_state(pid: libc::pid_t) -> LeaderState {
    let Ok(u_pid) = u32::try_from(pid) else {
        return LeaderState::NotOurChild;
    };
    if u_pid <= 1 {
        return LeaderState::NotOurChild;
    }
    loop {
        // SAFETY: `siginfo_t` is plain data; `waitid(WNOWAIT)` inspects our own child without
        // reaping it.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                u_pid,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if r == 0 {
            return if info.si_pid == 0 {
                LeaderState::Running
            } else {
                LeaderState::Zombie
            };
        }
        if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return leader_state_for_waitid_errno(std::io::Error::last_os_error().raw_os_error());
    }
}

/// Only ECHILD proves the leader is no longer our child; any other waitid error fails closed.
pub(super) fn leader_state_for_waitid_errno(errno: Option<libc::c_int>) -> LeaderState {
    if errno == Some(libc::ECHILD) {
        LeaderState::NotOurChild
    } else {
        LeaderState::Unknown
    }
}

/// Waits up to `deadline` for our unreaped direct child `pid` to exit WITHOUT reaping it
/// (`WNOWAIT`), preserving `pid` as the kernel ownership anchor for PGID `pid`.
fn wait_leader_exit_unreaped(pid: libc::pid_t, deadline: std::time::Instant) -> LeaderState {
    loop {
        match query_leader_state(pid) {
            LeaderState::Running => {
                if std::time::Instant::now() >= deadline {
                    return LeaderState::Running;
                }
                std::thread::sleep(super::super::SIGTERM_POLL);
            }
            other => return other,
        }
    }
}

/// Returns `true` if any process OTHER than the unreaped group leader `leader_pid` still
/// belongs to process group `leader_pid`, failing closed (`true`) on query errors or cap
/// exhaustion. Caller MUST hold `leader_pid` unreaped so PGID `leader_pid` cannot be reused.
fn has_live_pgrp_descendants(leader_pid: libc::pid_t) -> bool {
    let Ok(pgid) = u32::try_from(leader_pid) else {
        return false;
    };
    if pgid <= 1 {
        return false;
    }
    // SAFETY: null buffer queries the required byte count from XNU `libproc`.
    let estimated = unsafe { libc::proc_listpids(PROC_PGRP_ONLY, pgid, std::ptr::null_mut(), 0) };
    if estimated < 0 {
        return true;
    }
    if estimated == 0 {
        return false;
    }
    let pid_size = std::mem::size_of::<libc::pid_t>();
    let mut cap_pids = (estimated as usize / pid_size).saturating_add(16).max(16);
    const MAX_CAP_PIDS: usize = 65_536;
    loop {
        let mut buf: Vec<libc::pid_t> = vec![0; cap_pids];
        let Ok(buf_bytes) = libc::c_int::try_from(cap_pids.saturating_mul(pid_size)) else {
            return true;
        };
        // SAFETY: `buf` is uniquely owned and `buf_bytes` equals its byte length.
        let got = unsafe {
            libc::proc_listpids(
                PROC_PGRP_ONLY,
                pgid,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                buf_bytes,
            )
        };
        if got < 0 {
            return true;
        }
        let count = (got as usize) / pid_size;
        if buf[..count].iter().any(|&p| p > 0 && p != leader_pid) {
            return true;
        }
        if count < cap_pids {
            return false;
        }
        if cap_pids >= MAX_CAP_PIDS {
            return true;
        }
        cap_pids = cap_pids.saturating_mul(2).min(MAX_CAP_PIDS);
    }
}

/// Single-owner coordinator for every signal, liveness query, and reap of one `posix_spawn`
/// helper child. Shared by `PosixSpawnTransport`, `CuaDriver`, and `DriverKillHandle` so
/// signalling and reaping can never race (preventing signals to recycled PIDs/groups) and
/// cancelling `close()` can never launch a second concurrent `waitpid`.
pub(crate) struct ChildLifecycle {
    state: Mutex<ReapState>,
    done: Condvar,
    transport_eof: tokio::sync::watch::Sender<bool>,
}

impl ChildLifecycle {
    pub(crate) fn new(pid: libc::pid_t) -> Arc<Self> {
        let (transport_eof, _) = tokio::sync::watch::channel(false);
        Arc::new(Self {
            state: Mutex::new(ReapState::Unreaped(pid)),
            done: Condvar::new(),
            transport_eof,
        })
    }

    pub(crate) fn mark_transport_eof(&self) {
        // `send_replace` retains `true` even when no subscriber currently exists (e.g., EOF
        // occurring between tool calls), so subsequent `is_transport_eof()` and
        // `subscribe_transport_eof()` calls observe the closed state.
        let _ = self.transport_eof.send_replace(true);
    }

    pub(crate) fn is_transport_eof(&self) -> bool {
        *self.transport_eof.borrow()
    }

    pub(crate) fn subscribe_transport_eof(&self) -> tokio::sync::watch::Receiver<bool> {
        self.transport_eof.subscribe()
    }

    pub(crate) fn pid(&self) -> Option<u32> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            ReapState::Unreaped(pid) => u32::try_from(pid).ok(),
            ReapState::Reaping | ReapState::Reaped => None,
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            ReapState::Unreaped(pid) => matches!(query_leader_state(pid), LeaderState::Running),
            ReapState::Reaping | ReapState::Reaped => false,
        }
    }

    pub(crate) fn is_alive(&self, is_group: bool) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            ReapState::Unreaped(pid) => match query_leader_state(pid) {
                LeaderState::NotOurChild => {
                    *guard = ReapState::Reaped;
                    self.done.notify_all();
                    false
                }
                LeaderState::Running => true,
                LeaderState::Unknown => true,
                LeaderState::Zombie => {
                    if has_live_pgrp_descendants(pid) {
                        // Keep leader `pid` unreaped as the kernel ownership anchor until all
                        // descendants in PGID `pid` exit.
                        is_group
                    } else {
                        let mut status: libc::c_int = 0;
                        // SAFETY: `pid` is our unreaped zombie and PGID `pid` has zero
                        // remaining descendants, so reaping cannot race with PGID signals.
                        let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                        if waited == pid
                            || (waited < 0
                                && std::io::Error::last_os_error().raw_os_error()
                                    == Some(libc::ECHILD))
                        {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            false
                        } else {
                            true
                        }
                    }
                }
            },
            // `force_kill_and_start_reap` transitions to `Reaping` BEFORE the single reaper
            // finishes waiting for the leader, draining descendants, and reaping the leader.
            ReapState::Reaping => true,
            ReapState::Reaped => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_reaped(&self) -> bool {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *guard == ReapState::Reaped
    }

    #[cfg(test)]
    pub(crate) fn set_reaping_for_test(&self) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = ReapState::Reaping;
    }

    #[cfg(test)]
    pub(crate) fn set_reaped_for_test(&self) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = ReapState::Reaped;
    }

    #[cfg(test)]
    pub(crate) async fn wait_until_reap_cycle_ends_for_test(self: &Arc<Self>) {
        self.wait_until_reap_cycle_ends().await;
    }

    /// Sends `sig` to the unreaped child (or its process group) while holding the lifecycle
    /// mutex, guaranteeing `waitpid` cannot reap the child and allow PID/PGID reuse between
    /// the unreaped check and `killpg`/`kill`.
    pub(crate) fn signal(&self, is_group: bool, sig: libc::c_int) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            ReapState::Unreaped(pid) => {
                let Ok(u_pid) = u32::try_from(pid) else {
                    return false;
                };
                match query_leader_state(pid) {
                    LeaderState::NotOurChild => {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        false
                    }
                    LeaderState::Running => {
                        signal_child(u_pid, is_group, sig);
                        true
                    }
                    LeaderState::Unknown => false,
                    LeaderState::Zombie => {
                        if is_group && has_live_pgrp_descendants(pid) {
                            // SAFETY: leader `pid` is still our unreaped zombie under
                            // `self.state`, so PGID `pid` cannot be recycled.
                            unsafe {
                                let _ = libc::killpg(pid, sig);
                            }
                            true
                        } else {
                            false
                        }
                    }
                }
            }
            ReapState::Reaping | ReapState::Reaped => false,
        }
    }

    fn try_reap_nonblocking(&self) -> ReapPoll {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            ReapState::Reaped => ReapPoll::Reaped,
            ReapState::Reaping => ReapPoll::Reaping,
            ReapState::Unreaped(pid) => match query_leader_state(pid) {
                LeaderState::NotOurChild => {
                    *guard = ReapState::Reaped;
                    self.done.notify_all();
                    ReapPoll::Reaped
                }
                LeaderState::Running | LeaderState::Unknown => ReapPoll::StillRunning,
                LeaderState::Zombie => {
                    if has_live_pgrp_descendants(pid) {
                        // SAFETY: leader `pid` is still our unreaped zombie, so PGID `pid`
                        // stays reserved; sweep descendants WITHOUT reaping `pid` yet.
                        unsafe {
                            let _ = libc::killpg(pid, libc::SIGKILL);
                        }
                        return ReapPoll::StillRunning;
                    }
                    let mut status: libc::c_int = 0;
                    // SAFETY: `pid` is our unreaped zombie and PGID `pid` has zero descendants.
                    let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                    if waited == pid
                        || (waited < 0
                            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
                    {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        ReapPoll::Reaped
                    } else {
                        ReapPoll::StillRunning
                    }
                }
            },
        }
    }

    /// Idempotently transitions `Unreaped(pid) -> Reaping` under the mutex, sends `SIGKILL`
    /// to the child's process group under the same mutex, and starts at most ONE blocking
    /// reaper task that keeps leader `pid` unreaped until every PGID descendant has exited,
    /// only then calling `waitpid(pid, 0)` to transition `Reaping -> Reaped`. If the leader or
    /// any descendant outlives `SIGTERM_GRACE`, returns to `Unreaped(pid)` without reaping so
    /// PGID ownership remains kernel-anchored and the engine stays fenced.
    pub(crate) fn force_kill_and_start_reap(self: &Arc<Self>) {
        let pid_to_reap = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Reaped | ReapState::Reaping => return,
                ReapState::Unreaped(pid) => match query_leader_state(pid) {
                    LeaderState::NotOurChild => {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        return;
                    }
                    // Unproven ownership: send no signal and stay unreaped (fenced).
                    LeaderState::Unknown => return,
                    LeaderState::Zombie => {
                        if !has_live_pgrp_descendants(pid) {
                            let mut status: libc::c_int = 0;
                            // SAFETY: `pid` is our unreaped zombie and PGID `pid` is empty.
                            let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                            if waited == pid
                                || (waited < 0
                                    && std::io::Error::last_os_error().raw_os_error()
                                        == Some(libc::ECHILD))
                            {
                                *guard = ReapState::Reaped;
                                self.done.notify_all();
                                return;
                            }
                        }
                        // SAFETY: leader `pid` is still our unreaped zombie, so PGID `pid` is
                        // kernel-anchored and cannot be recycled.
                        unsafe {
                            let _ = libc::killpg(pid, libc::SIGKILL);
                        }
                        *guard = ReapState::Reaping;
                        pid
                    }
                    LeaderState::Running => {
                        // SAFETY: signals only the process group led by our unreaped child.
                        if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
                            // SAFETY: fallback to the unreaped direct child itself.
                            unsafe {
                                libc::kill(pid, libc::SIGKILL);
                            }
                        }
                        *guard = ReapState::Reaping;
                        pid
                    }
                },
            }
        };

        let lifecycle = Arc::clone(self);
        let reap = move || {
            let deadline = std::time::Instant::now() + super::super::SIGTERM_GRACE;
            let final_state = match wait_leader_exit_unreaped(pid_to_reap, deadline) {
                LeaderState::NotOurChild => ReapState::Reaped,
                LeaderState::Running | LeaderState::Unknown => ReapState::Unreaped(pid_to_reap),
                LeaderState::Zombie => {
                    while has_live_pgrp_descendants(pid_to_reap) {
                        // SAFETY: `pid_to_reap` is still our unreaped zombie, so PGID
                        // `pid_to_reap` cannot be recycled by any unrelated process.
                        unsafe {
                            let _ = libc::killpg(pid_to_reap, libc::SIGKILL);
                        }
                        if std::time::Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(super::super::SIGTERM_POLL);
                    }
                    if has_live_pgrp_descendants(pid_to_reap) {
                        ReapState::Unreaped(pid_to_reap)
                    } else {
                        reap_blocking(pid_to_reap);
                        ReapState::Reaped
                    }
                }
            };
            let mut guard = lifecycle.state.lock().unwrap_or_else(|e| e.into_inner());
            *guard = final_state;
            lifecycle.done.notify_all();
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(reap);
        } else {
            reap();
        }
    }

    async fn wait_until_reap_cycle_ends(self: &Arc<Self>) {
        let lifecycle = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || {
            let guard = lifecycle.state.lock().unwrap_or_else(|e| e.into_inner());
            let _guard = lifecycle
                .done
                .wait_while(guard, |state| *state == ReapState::Reaping)
                .unwrap_or_else(|e| e.into_inner());
        })
        .await;
    }

    pub(crate) async fn wait_or_kill_and_reap(self: &Arc<Self>, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.try_reap_nonblocking() {
                ReapPoll::Reaped => return,
                ReapPoll::Reaping => {
                    self.wait_until_reap_cycle_ends().await;
                    return;
                }
                ReapPoll::StillRunning => {}
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.force_kill_and_start_reap();
        self.wait_until_reap_cycle_ends().await;
    }
}

pub(super) fn kill_unreaped_child_group(pid: libc::pid_t) {
    if let Ok(u_pid) = u32::try_from(pid)
        && is_child_leader_unreaped(u_pid)
    {
        // SAFETY: signals only the process group led by our unreaped direct child.
        if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
            // SAFETY: fallback to the unreaped direct child itself.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

pub(super) fn reap_blocking(pid: libc::pid_t) {
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: `pid` is our own unreaped direct child.
        let r = unsafe { libc::waitpid(pid, &mut status, 0) };
        if r == pid
            || (r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR))
        {
            break;
        }
    }
}
