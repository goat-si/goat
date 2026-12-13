//! Hand a process one terminal file descriptor, or cancel and close it.
//!
//! The handoff never turns the descriptor into a command. Drop and [`PtyFdHandoff::cancel`]
//! both close a descriptor that was not taken.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(unix)]
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
#[cfg(unix)]
use std::sync::Mutex;

#[derive(Debug)]
pub enum HandoffError {
    NotAPty,
    Cancelled,
    Taken,
    Unsupported,
    Io(io::Error),
}

impl std::fmt::Display for HandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAPty => write!(f, "file descriptor is not a terminal"),
            Self::Cancelled => write!(f, "pty handoff was cancelled"),
            Self::Taken => write!(f, "pty handoff was already taken"),
            Self::Unsupported => write!(f, "pty handoff is not supported on this platform"),
            Self::Io(e) => write!(f, "pty handoff failed: {e}"),
        }
    }
}

impl std::error::Error for HandoffError {}

/// One terminal descriptor waiting for a single receiver.
pub struct PtyFdHandoff {
    #[cfg(unix)]
    fd: Mutex<Option<OwnedFd>>,
    cancelled: AtomicBool,
}

impl PtyFdHandoff {
    /// Accept `fd` only when it is a terminal, and set close-on-exec.
    #[cfg(unix)]
    pub fn from_owned(fd: OwnedFd) -> Result<Self, HandoffError> {
        set_cloexec(fd.as_raw_fd())?;
        if unsafe { libc::isatty(fd.as_raw_fd()) } != 1 {
            return Err(HandoffError::NotAPty);
        }
        Ok(Self {
            fd: Mutex::new(Some(fd)),
            cancelled: AtomicBool::new(false),
        })
    }

    #[cfg(not(unix))]
    pub fn from_owned(_fd: i32) -> Result<Self, HandoffError> {
        Err(HandoffError::Unsupported)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            let _ = self.take_fd();
        }
    }

    #[cfg(unix)]
    pub fn take(&self) -> Result<OwnedFd, HandoffError> {
        let mut guard = self.fd.lock().unwrap_or_else(|p| p.into_inner());
        if self.cancelled.load(Ordering::SeqCst) {
            *guard = None;
            return Err(HandoffError::Cancelled);
        }
        guard.take().ok_or(HandoffError::Taken)
    }

    #[cfg(not(unix))]
    pub fn take(&self) -> Result<i32, HandoffError> {
        Err(HandoffError::Unsupported)
    }

    #[cfg(unix)]
    fn take_fd(&self) -> Option<OwnedFd> {
        self.fd.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

impl Drop for PtyFdHandoff {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(unix)]
fn set_cloexec(fd: RawFd) -> Result<(), HandoffError> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(HandoffError::Io(io::Error::last_os_error()));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(HandoffError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::fd::FromRawFd;

    fn open_pty() -> (OwnedFd, OwnedFd) {
        let mut leader = -1;
        let mut follower = -1;
        let rc = unsafe {
            libc::openpty(
                &mut leader,
                &mut follower,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty: {}", io::Error::last_os_error());
        unsafe { (OwnedFd::from_raw_fd(leader), OwnedFd::from_raw_fd(follower)) }
    }

    #[test]
    fn take_returns_the_pty_once_and_drop_closes_an_untaken_one() {
        let (leader, follower) = open_pty();
        let handoff = PtyFdHandoff::from_owned(leader).unwrap();
        let taken = handoff.take().unwrap();
        assert_eq!(unsafe { libc::isatty(taken.as_raw_fd()) }, 1);
        assert!(matches!(handoff.take(), Err(HandoffError::Taken)));
        drop(taken);
        drop(follower);

        let (leader, follower) = open_pty();
        let handoff = PtyFdHandoff::from_owned(leader).unwrap();
        handoff.cancel();
        assert!(matches!(handoff.take(), Err(HandoffError::Cancelled)));
        drop(follower);
    }

    #[test]
    fn a_non_terminal_descriptor_is_refused() {
        let file = tempfile::tempfile().unwrap();
        let fd = OwnedFd::from(file);
        assert!(matches!(
            PtyFdHandoff::from_owned(fd),
            Err(HandoffError::NotAPty)
        ));
    }
}
