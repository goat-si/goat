//! Stopping a launcher that has not answered.

use crate::GroupGuard;

/// Ends a launcher and everything it started when it is dropped while armed.
///
/// A launcher that makes its own session is in this host's process group until then, and only its number reaches it.
/// Afterwards it leads a group that can hold more. Which of the two is the case is not known before it answered, so both
/// are signalled. The process comes first: it can then no longer make a session between the two signals and get away.
pub(super) struct LauncherGuard(Option<u32>);

impl LauncherGuard {
    /// `pid` belongs to a child whose status nobody reads while this is armed, so the number stays its own.
    pub(super) fn new(pid: u32) -> Self {
        Self(Some(pid))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }

    pub(super) fn kill_now(&mut self) {
        let Some(pid) = self.0.take() else {
            return;
        };
        if let Ok(process) = libc::pid_t::try_from(pid)
            && process > 0
        {
            // SAFETY: signals our own child, which still holds its number.
            unsafe { libc::kill(process, libc::SIGKILL) };
        }
        // Without a group of that number this reaches nobody. No other group can have it while the child holds it.
        GroupGuard::new(Some(pid)).kill_now();
    }
}

impl Drop for LauncherGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}
