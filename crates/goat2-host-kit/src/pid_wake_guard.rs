//! PID reservation wake guards fenced across system sleep/wake epochs and PID recycling.
//!
//! Security & resilience invariants:
//! - Before delivering a wake or signal to a tracked child PID/PGID, the reservation verifies:
//!   1. The reservation has not been released/reaped.
//!   2. On Linux, an optional kernel `pidfd` (`SYS_pidfd_open`) has not already signaled exit.
//!   3. Across any system sleep/wake transition (`current_wake_epoch != verified_wake_epoch`),
//!      the live process identity is re-probed and MUST match `expected_identity`; otherwise the
//!      guard fails closed with [`PidWakeGuardError::PidReusedAfterWake`] or
//!      [`PidWakeGuardError::ProcessGoneOrUnverifiable`] so a recycled PID is never signaled.

use std::collections::HashMap;

use thiserror::Error;

/// Default maximum tracked PID reservations in [`PidWakeRegistry`].
pub const DEFAULT_MAX_PID_RESERVATIONS: usize = 2048;

/// Fail-closed error returned by [`PidWakeReservation`] or [`PidWakeRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PidWakeGuardError {
    #[error("invalid pid {pid}: pid must be > 0")]
    InvalidPid { pid: u32 },
    #[error("process start identity must not be empty")]
    EmptyIdentity,
    #[error("PID reservation for pid {pid} has already been released")]
    ReservationReleased { pid: u32 },
    #[error(
        "PID {pid} identity changed after wake (expected {expected:?}, got {actual:?}); refusing to signal reused PID"
    )]
    PidReusedAfterWake {
        pid: u32,
        expected: String,
        actual: String,
    },
    #[error("PID {pid} is gone or its live identity could not be verified")]
    ProcessGoneOrUnverifiable { pid: u32 },
    #[error("PID wake registry capacity exceeded (limit {limit})")]
    RegistryFull { limit: usize },
}

/// Active PID reservation bound to an expected start-time identity and wake epoch.
#[derive(Debug)]
pub struct PidWakeReservation {
    pid: u32,
    expected_identity: String,
    reserved_at_wake_epoch: u64,
    verified_wake_epoch: u64,
    active: bool,
    #[cfg(target_os = "linux")]
    pidfd: Option<std::os::fd::OwnedFd>,
}

impl PidWakeReservation {
    /// Reserve `pid` with its verified start-time identity at `wake_epoch`.
    pub fn reserve(
        pid: u32,
        expected_identity: impl Into<String>,
        wake_epoch: u64,
    ) -> Result<Self, PidWakeGuardError> {
        if pid == 0 {
            return Err(PidWakeGuardError::InvalidPid { pid });
        }
        let identity = expected_identity.into().trim().to_owned();
        if identity.is_empty() {
            return Err(PidWakeGuardError::EmptyIdentity);
        }
        Ok(Self {
            pid,
            expected_identity: identity,
            reserved_at_wake_epoch: wake_epoch,
            verified_wake_epoch: wake_epoch,
            active: true,
            #[cfg(target_os = "linux")]
            pidfd: None,
        })
    }

    /// Reserve a live `pid` and, on Linux, attach a non-blocking kernel `pidfd` handle
    /// (`SYS_pidfd_open`) when supported by the kernel. Fails closed immediately if the kernel
    /// reports `ESRCH` (process already gone).
    pub fn reserve_live(
        pid: u32,
        expected_identity: impl Into<String>,
        wake_epoch: u64,
    ) -> Result<Self, PidWakeGuardError> {
        let mut res = Self::reserve(pid, expected_identity, wake_epoch)?;
        #[cfg(target_os = "linux")]
        {
            res.pidfd = open_linux_pidfd(pid)?;
        }
        Ok(res)
    }

    /// Reserve a live `pid`, attach its Linux `pidfd`, and immediately re-verify its live start
    /// identity after `pidfd_open` to close any spawn-to-reserve PID-reuse race.
    pub fn reserve_live_verified(
        pid: u32,
        expected_identity: impl Into<String>,
        wake_epoch: u64,
        probe_identity: impl FnOnce(u32) -> Option<String>,
    ) -> Result<Self, PidWakeGuardError> {
        let mut res = Self::reserve_live(pid, expected_identity, wake_epoch)?;
        res.verify_before_wake(wake_epoch, probe_identity)?;
        Ok(res)
    }

    pub const fn pid(&self) -> u32 {
        self.pid
    }

    pub fn expected_identity(&self) -> &str {
        &self.expected_identity
    }

    pub const fn reserved_at_wake_epoch(&self) -> u64 {
        self.reserved_at_wake_epoch
    }

    pub const fn verified_wake_epoch(&self) -> u64 {
        self.verified_wake_epoch
    }

    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Verify that the reserved PID still refers to the exact same process before delivering a
    /// wake or signal, enforcing strict identity re-verification after any system wake transition.
    pub fn verify_before_wake(
        &mut self,
        current_wake_epoch: u64,
        probe_identity: impl FnOnce(u32) -> Option<String>,
    ) -> Result<(), PidWakeGuardError> {
        if !self.active {
            return Err(PidWakeGuardError::ReservationReleased { pid: self.pid });
        }

        #[cfg(target_os = "linux")]
        if let Some(ref fd) = self.pidfd
            && linux_pidfd_exited(fd)
        {
            return Err(PidWakeGuardError::ProcessGoneOrUnverifiable { pid: self.pid });
        }

        let Some(actual) = probe_identity(self.pid) else {
            return Err(PidWakeGuardError::ProcessGoneOrUnverifiable { pid: self.pid });
        };

        if actual.trim() != self.expected_identity {
            return Err(PidWakeGuardError::PidReusedAfterWake {
                pid: self.pid,
                expected: self.expected_identity.clone(),
                actual,
            });
        }

        self.verified_wake_epoch = current_wake_epoch;
        Ok(())
    }

    /// Release the PID reservation (e.g. after the child has been cleanly reaped).
    pub fn release(&mut self) {
        self.active = false;
        #[cfg(target_os = "linux")]
        {
            self.pidfd = None;
        }
    }
}

/// Bounded registry of active PID wake reservations keyed by logical process key.
#[derive(Debug, Default)]
pub struct PidWakeRegistry {
    entries: HashMap<String, PidWakeReservation>,
    max_entries: usize,
}

impl PidWakeRegistry {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_PID_RESERVATIONS)
    }

    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
        }
    }

    /// Insert or replace a PID reservation under `key`.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        reservation: PidWakeReservation,
    ) -> Result<(), PidWakeGuardError> {
        let key = key.into();
        if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
            return Err(PidWakeGuardError::RegistryFull {
                limit: self.max_entries,
            });
        }
        self.entries.insert(key, reservation);
        Ok(())
    }

    /// Verify the reservation for `key` before waking or signaling its PID.
    pub fn verify_before_wake(
        &mut self,
        key: &str,
        current_wake_epoch: u64,
        probe_identity: impl FnOnce(u32) -> Option<String>,
    ) -> Result<u32, PidWakeGuardError> {
        let Some(entry) = self.entries.get_mut(key) else {
            return Err(PidWakeGuardError::ProcessGoneOrUnverifiable { pid: 0 });
        };
        entry.verify_before_wake(current_wake_epoch, probe_identity)?;
        Ok(entry.pid())
    }

    /// Release and remove the reservation for `key`.
    pub fn release(&mut self, key: &str) -> Option<PidWakeReservation> {
        let mut removed = self.entries.remove(key)?;
        removed.release();
        Some(removed)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(target_os = "linux")]
fn open_linux_pidfd(pid: u32) -> Result<Option<std::os::fd::OwnedFd>, PidWakeGuardError> {
    use std::os::fd::FromRawFd;
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return Err(PidWakeGuardError::InvalidPid { pid });
    };
    // SAFETY: `SYS_pidfd_open(pid, PIDFD_NONBLOCK)` returns a new CLOEXEC fd or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw_pid, libc::PIDFD_NONBLOCK) };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            return Err(PidWakeGuardError::ProcessGoneOrUnverifiable { pid });
        }
        // Older kernels or restricted seccomp profiles may return ENOSYS/EPERM/EACCES.
        return Ok(None);
    }
    let Ok(fd_i32) = i32::try_from(fd) else {
        return Ok(None);
    };
    // SAFETY: `fd_i32` is a freshly returned kernel pidfd owned exclusively by us.
    Ok(Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd_i32) }))
}

#[cfg(target_os = "linux")]
fn linux_pidfd_exited(fd: &std::os::fd::OwnedFd) -> bool {
    use std::os::fd::AsRawFd;
    let mut pfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: polls one valid borrowed pidfd with timeout 0 (non-blocking).
    let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
    rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0
}

/// Probe a live process's kernel start-time identity token for PID-reuse detection.
///
/// On Linux this parses field 22 (`starttime`) from `/proc/<pid>/stat` after the final `')'`
/// delimiter so process names containing spaces or parentheses cannot spoof the token.
/// On platforms without `/proc/<pid>/stat`, returns `None` so callers fail closed unless they
/// supply an OS-specific probe.
pub fn probe_live_process_identity(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let after_comm = stat.rsplit_once(')')?.1;
        // Field 3 (`state`) is index 0 after `)`; field 22 (`starttime`) is index 19.
        let starttime = after_comm.split_whitespace().nth(19)?;
        if starttime.is_empty() || !starttime.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(format!("linux-starttime:{starttime}"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}
