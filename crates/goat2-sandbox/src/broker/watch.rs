//! Tells the helper when the program is gone.

use std::io;

/// Made by the launcher before it forks.
pub(crate) struct ExitWatch {
    #[cfg(target_os = "linux")]
    program: std::os::fd::OwnedFd,
    #[cfg(target_os = "macos")]
    program: libc::pid_t,
}

/// Armed in the helper: from here on the program's exit cannot be missed.
pub(crate) struct ArmedWatch(std::os::fd::OwnedFd);

#[cfg(target_os = "linux")]
impl ExitWatch {
    /// A descriptor for this very process, so its number can be used again without confusion.
    pub(crate) fn prepare() -> io::Result<Self> {
        use std::os::fd::FromRawFd;
        // SAFETY: a plain syscall that returns a new descriptor.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the descriptor was just made and belongs to nobody else.
        let program = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) };
        Ok(Self { program })
    }

    pub(crate) fn descriptor(&self) -> Option<std::os::fd::RawFd> {
        use std::os::fd::AsRawFd;
        Some(self.program.as_raw_fd())
    }

    pub(crate) fn arm(self) -> io::Result<ArmedWatch> {
        Ok(ArmedWatch(self.program))
    }
}

#[cfg(target_os = "linux")]
impl ArmedWatch {
    /// Return when the program has exited.
    pub(crate) fn wait(&self) {
        while !self.gone_within(-1) {}
    }

    /// Whether the program exits within "timeout" milliseconds (-1: wait for it).
    pub(crate) fn gone_within(&self, timeout: i32) -> bool {
        use std::os::fd::AsRawFd;
        let mut poll = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: polls one live descriptor.
        unsafe { libc::poll(&mut poll, 1, timeout) == 1 }
    }

    /// End the program.
    pub(crate) fn kill(&self) {
        use std::os::fd::AsRawFd;
        // SAFETY: a plain syscall on a live descriptor; the info pointer may be null.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
    }
}

#[cfg(target_os = "macos")]
impl ExitWatch {
    pub(crate) fn prepare() -> io::Result<Self> {
        // SAFETY: infallible query.
        let program = unsafe { libc::getpid() };
        Ok(Self { program })
    }

    /// A kqueue does not survive a fork, so the helper makes it. A program that is gone by then is an error.
    pub(crate) fn arm(self) -> io::Result<ArmedWatch> {
        use std::os::fd::{AsRawFd, FromRawFd};
        // SAFETY: returns a new descriptor.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the descriptor was just made and belongs to nobody else.
        let queue = unsafe { std::os::fd::OwnedFd::from_raw_fd(queue) };
        let exit = libc::kevent {
            ident: self.program as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: registers one event and reads none.
        let rc = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &exit,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ArmedWatch(queue))
    }
}

#[cfg(target_os = "macos")]
impl ArmedWatch {
    /// Return when the program has exited.
    pub(crate) fn wait(&self) {
        use std::os::fd::AsRawFd;
        // SAFETY: an all-zero kevent is valid and only written to.
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: waits for one event on a live queue.
            let rc = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &mut event,
                    1,
                    std::ptr::null(),
                )
            };
            if rc > 0 || (rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted)
            {
                return;
            }
        }
    }
}
