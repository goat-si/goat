//! The child's process group: waiting for its leader, ending every member, and never signalling a
//! group id the system may have given to someone else.

use std::io;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_engine_api::spawn_guard::ProcessTree;

use super::ChildProcess;

/// How the child ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSummary {
    pub status: Option<ExitStatus>,
    /// True when the group had to be signalled.
    pub signalled: bool,
}

impl std::fmt::Display for ExitSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.status {
            Some(status) => write!(f, "{status}"),
            None => f.write_str("exit status unknown"),
        }
    }
}

/// The shortest time a group gets between TERM and KILL on an ordinary stop.
const TERM_MIN: Duration = Duration::from_millis(100);

/// What is known about the group, shared with its [GroupKiller]s. On unix the leader is reaped
/// only while this lock is held (a wait sees it exit without reaping it), so a holder of the lock
/// that finds it unreaped may signal the group: an exited, unreaped leader keeps its pid, the
/// group's id, reserved.
#[derive(Default)]
pub(super) struct GroupState {
    reaped: Option<ExitStatus>,
    /// The leader exited during normal shutdown, before GOAT sent TERM or KILL.
    exited_before_signal: bool,
    /// The group is empty with its leader reaped: never signal this pgid again (it could be reused).
    pub(super) gone: bool,
    /// Not unix: a [GroupKiller] asked for a kill; the owner's next or current wait does it.
    #[cfg(not(unix))]
    kill_requested: bool,
}

fn lock_group(group: &Mutex<GroupState>) -> MutexGuard<'_, GroupState> {
    group.lock().expect("group state")
}

/// Kills a child's process group without access to the [ChildProcess] (another task may hold it
/// while it waits on the agent's stderr or stops it gracefully).
#[derive(Clone)]
pub struct GroupKiller {
    #[cfg(unix)]
    pid: u32,
    #[cfg_attr(unix, allow(dead_code))]
    tree: ProcessTree,
    state: Arc<Mutex<GroupState>>,
    #[cfg_attr(unix, allow(dead_code))]
    wake: Arc<tokio::sync::Notify>,
}

impl GroupKiller {
    pub(crate) fn exited_before_signal(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.exited_before_signal)
    }

    /// KILL the whole group now. Nothing is sent once the leader was reaped (its id may belong to
    /// a new group). Not unix: the job is closed here, which ends every process of the tree even
    /// after the leader was reaped, and the owner's wait reaps the leader.
    pub fn kill(&self) {
        #[cfg(not(unix))]
        self.tree.close();
        let mut state = lock_group(&self.state);
        if state.gone || state.reaped.is_some() {
            return;
        }
        #[cfg(unix)]
        if !unix::signal_group(self.pid, Signal::Kill) {
            state.gone = true;
        }
        #[cfg(not(unix))]
        {
            state.kill_requested = true;
            drop(state);
            self.wake.notify_one();
        }
    }
}

impl ChildProcess {
    /// A handle that kills the group without this value (see [GroupKiller]).
    pub fn killer(&self) -> GroupKiller {
        GroupKiller {
            #[cfg(unix)]
            pid: self.pid,
            tree: self.tree.clone(),
            state: Arc::clone(&self.group),
            wake: Arc::clone(&self.kill_wake),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, GroupState> {
        lock_group(&self.group)
    }

    fn reaped(&self) -> Option<ExitStatus> {
        self.state().reaped
    }

    /// Reap the leader if it exited, under the state lock.
    fn try_reap(&mut self) {
        let mut state = lock_group(&self.group);
        if state.reaped.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            state.reaped = Some(status);
        }
    }

    /// Reap the leader if it has already exited and return its exit status without blocking.
    pub fn try_exit_status(&mut self) -> Option<ExitStatus> {
        self.try_reap();
        self.reaped()
    }

    /// Wait for the leader to exit (and reap it), at most until `until`. Cancellation-safe: on
    /// unix nothing is reaped outside the state lock, so a dropped wait leaves nothing pending.
    async fn wait_leader(
        &mut self,
        until: Option<tokio::time::Instant>,
    ) -> io::Result<Option<ExitStatus>> {
        let expired = async {
            match until {
                Some(until) => tokio::time::sleep_until(until).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(expired);
        loop {
            {
                #[cfg_attr(unix, allow(unused_mut))]
                let mut state = lock_group(&self.group);
                if let Some(status) = state.reaped {
                    return Ok(Some(status));
                }
                #[cfg(not(unix))]
                if std::mem::take(&mut state.kill_requested) {
                    self.tree.kill(&mut self.child);
                }
            }
            #[cfg(unix)]
            {
                tokio::select! {
                    biased;
                    exited = unix::exited(self.pid) => exited?,
                    () = &mut expired => return Ok(None),
                }
                #[cfg(test)]
                if let Some(observed) = &self.exit_observed {
                    observed();
                }
                // Reaped under the lock: a GroupKiller either signalled the group before (the
                // zombie leader still reserved its id) or sees it reaped and sends nothing.
                let mut state = lock_group(&self.group);
                if let Some(status) = self.child.try_wait()? {
                    state.reaped = Some(status);
                }
            }
            #[cfg(not(unix))]
            {
                // A handle keeps the process (and its id) until it is dropped, so a reap
                // outside the lock cannot free the id a later kill would use.
                let killed = self.kill_wake.notified();
                tokio::select! {
                    biased;
                    status = self.child.wait() => {
                        let status = status?;
                        lock_group(&self.group).reaped = Some(status);
                    }
                    () = killed => {}
                    () = &mut expired => {
                        if std::mem::take(&mut lock_group(&self.group).kill_requested) {
                            self.tree.kill(&mut self.child);
                        }
                        return Ok(None);
                    }
                }
            }
        }
    }

    /// Wait for the child (the group leader) to exit; its group may still hold members, which
    /// [Self::shutdown] or Drop end.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self.wait_leader(None).await?;
        Ok(status.expect("waits without a deadline"))
    }

    /// Ordinary stop: close stdin, then always signal the group (the leader exiting does not
    /// prove its descendants did), TERM then KILL. One `kill_grace` deadline covers the whole
    /// stop, as v1 forces a kill 5 s after asking the process to stop; TERM always gets at least
    /// `TERM_MIN` before KILL.
    pub async fn shutdown(&mut self) -> ExitSummary {
        let deadline = tokio::time::Instant::now() + self.kill_grace;
        self.stdin.take();
        if let Ok(Some(_)) = self.wait_leader(Some(deadline)).await {
            self.state().exited_before_signal = true;
        }
        let term_until = deadline.max(tokio::time::Instant::now() + TERM_MIN);
        self.end_group(term_until).await
    }

    /// Stop-timer path: TERM the group, wait `kill_grace`, KILL; no stdin grace, so it returns
    /// within about one `kill_grace`.
    pub async fn terminate_group(&mut self) -> ExitSummary {
        self.terminate_group_within(self.kill_grace).await
    }

    /// Immediate process-group teardown with a bounded TERM-to-KILL `grace` (used on wedged
    /// cancel/interrupt teardown so a stuck child never delays Stop past the cancel budget).
    pub async fn terminate_group_within(&mut self, grace: Duration) -> ExitSummary {
        self.stdin.take();
        let term_until = tokio::time::Instant::now() + grace.max(TERM_MIN);
        self.end_group(term_until).await
    }

    /// Kill the whole group now (host memory policy, Drop).
    pub fn kill_group(&mut self) {
        self.stdin.take();
        self.signal_group(Signal::Kill);
        self.tree.kill(&mut self.child);
    }

    /// Same as [Self::kill_group].
    pub fn kill_now(&mut self) {
        self.kill_group();
    }

    /// Whether any member of the group is still alive.
    pub fn group_alive(&self) -> bool {
        #[cfg(unix)]
        {
            !self.state().gone && unix::group_alive(self.pid)
        }
        #[cfg(not(unix))]
        {
            self.tree.alive().unwrap_or(self.reaped().is_none())
        }
    }

    async fn end_group(&mut self, deadline: tokio::time::Instant) -> ExitSummary {
        let mut signalled = false;
        if self.group_alive() {
            signalled = true;
            self.signal_group(Signal::Term);
            while self.group_alive() && tokio::time::Instant::now() < deadline {
                self.try_reap();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if self.group_alive() {
                self.signal_group(Signal::Kill);
            }
        }
        if self.reaped().is_none() {
            self.tree.kill(&mut self.child);
            let until = tokio::time::Instant::now() + Duration::from_secs(1);
            let _ = self.wait_leader(Some(until)).await;
        }
        // KILLed members can linger for a moment before the system reaps them; callers (and the
        // host's leftover-group check) rely on the group being gone once this returns.
        let gone_by = tokio::time::Instant::now() + Duration::from_secs(1);
        while signalled && self.group_alive() && tokio::time::Instant::now() < gone_by {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // With the leader reaped, an empty group stays empty and its pgid is free for the system
        // to hand to a new group (another session's agent): never signal it again, Drop included.
        // While the leader is unreaped (a zombie) its pid cannot be reused, so no mark is needed.
        if self.reaped().is_some() && !self.group_alive() {
            self.state().gone = true;
        }
        ExitSummary {
            status: self.reaped(),
            signalled,
        }
    }

    fn signal_group(&mut self, signal: Signal) {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut state = lock_group(&self.group);
        if state.gone {
            return;
        }
        #[cfg(unix)]
        {
            if !unix::signal_group(self.pid, signal) {
                // ESRCH: the group is empty; never signal this pgid again (it could be reused).
                state.gone = true;
            }
        }
        #[cfg(not(unix))]
        {
            drop(state);
            let _ = signal;
            self.tree.kill(&mut self.child);
        }
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.signal_group(Signal::Kill);
        // Reaped from now on by tokio's orphan reaper, outside the state lock: a GroupKiller
        // must not signal this id again.
        self.state().gone = true;
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Signal {
    Term,
    Kill,
}

#[cfg(unix)]
pub(super) mod unix {
    use super::Signal;
    use std::io;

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

    /// Returns once the child `pid` has exited, without reaping it: until it is reaped its pid,
    /// and so its group's id, cannot be given to another process.
    pub async fn exited(pid: u32) -> io::Result<()> {
        use tokio::signal::unix::{SignalKind, signal};
        // Listening before each check: an exit after the check still wakes the wait.
        let mut child_signals = signal(SignalKind::child())?;
        while !has_exited(pid)? {
            if child_signals.recv().await.is_none() {
                return Err(io::Error::other("the runtime stopped delivering SIGCHLD"));
            }
        }
        Ok(())
    }

    /// Whether the child `pid` has exited, leaving it unreaped (WNOWAIT).
    fn has_exited(pid: u32) -> io::Result<bool> {
        loop {
            // SAFETY: a zeroed siginfo is a valid output buffer for waitid.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let options = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
            let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) };
            if rc == 0 {
                // SAFETY: waitid filled `info`; si_pid stays 0 while the child runs (WNOHANG).
                return Ok(unsafe { info.si_pid() } != 0);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    pub fn group_alive(pgid: u32) -> bool {
        // SAFETY: signal 0 only checks existence.
        let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
        rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}
