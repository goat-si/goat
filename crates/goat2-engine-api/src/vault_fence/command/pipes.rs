//! Reading a child's pipes with a time limit, without a Tokio runtime and without a thread.

use std::io::{self, ErrorKind, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

use super::super::FenceFailure;
use super::answer::{CLEANUP_TIMEOUT, MAX_DETAIL_BYTES};
use super::stop::LauncherGuard;

/// Between two looks at a child that has not ended.
const POLL_PAUSE: Duration = Duration::from_millis(5);

pub(super) enum Read1 {
    Byte(u8),
    Nothing,
    End,
}

pub(super) fn read_byte(stdout: &mut impl Read) -> Result<Read1, FenceFailure> {
    let mut byte = [0u8; 1];
    loop {
        return match stdout.read(&mut byte) {
            Ok(0) => Ok(Read1::End),
            Ok(_) => Ok(Read1::Byte(byte[0])),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(Read1::Nothing),
            Err(_) => Err(FenceFailure::Closed),
        };
    }
}

/// Wait until `readable` has something to read or `writable` has room. Either can also have been closed.
pub(super) fn wait_for(
    readable: RawFd,
    writable: Option<RawFd>,
    deadline: Instant,
) -> Result<(), FenceFailure> {
    let entry = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // poll skips an entry with a negative descriptor.
    let mut entries = [
        entry(readable, libc::POLLIN),
        entry(writable.unwrap_or(-1), libc::POLLOUT),
    ];
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(FenceFailure::TimedOut);
    }
    // Rounded up, so that the last part of a millisecond is not spent in a busy loop.
    let left = left.as_millis().saturating_add(1);
    let left = libc::c_int::try_from(left).unwrap_or(libc::c_int::MAX);
    // SAFETY: `entries` holds two entries, and the descriptors belong to pipes the caller keeps open.
    let ready = unsafe { libc::poll(entries.as_mut_ptr(), 2, left) };
    if ready < 0 && io::Error::last_os_error().kind() != ErrorKind::Interrupted {
        return Err(FenceFailure::Closed);
    }
    Ok(())
}

/// Whether reads and writes on our end of a pipe wait. The other end has a setting of its own.
pub(super) fn set_waiting(fd: RawFd, waits: bool) -> io::Result<()> {
    // SAFETY: reads and changes the flags of a descriptor the caller keeps open.
    let result = unsafe {
        match libc::fcntl(fd, libc::F_GETFL) {
            -1 => -1,
            flags if waits => libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK),
            flags => libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK),
        }
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The launcher wrote one line. Anything after it makes the answer worthless.
pub(super) fn expect_end(
    stdout: &mut (impl Read + AsRawFd),
    deadline: Instant,
) -> Result<(), FenceFailure> {
    loop {
        match read_byte(stdout)? {
            Read1::End => return Ok(()),
            Read1::Byte(_) => return Err(FenceFailure::UnexpectedAnswer),
            Read1::Nothing => wait_for(stdout.as_raw_fd(), None, deadline)?,
        }
    }
}

/// Wait until the child ended, and leave its status unread. It then still holds its number, so [end] can reach what it
/// left behind.
pub(super) fn wait_for_exit(child: &Child, deadline: Instant) -> Result<(), FenceFailure> {
    loop {
        // SAFETY: an all-zero siginfo_t is valid, and the call writes to nothing else. The number belongs to our child,
        // because nobody has read its status.
        let (result, info) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            let id = child.id() as libc::id_t;
            (libc::waitid(libc::P_PID, id, &mut info, options), info)
        };
        // SAFETY: the call filled info. The number in it stays zero while the child runs.
        if result == 0 && unsafe { info.si_pid() } != 0 {
            return Ok(());
        }
        if result != 0 && io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return Err(FenceFailure::Closed);
        }
        if Instant::now() >= deadline {
            return Err(FenceFailure::TimedOut);
        }
        std::thread::sleep(POLL_PAUSE);
    }
}

/// A child that was ended.
pub(super) struct Ended {
    /// None when it did not disappear in time.
    pub status: Option<ExitStatus>,
    /// What it wrote to its error output.
    pub said: Vec<u8>,
}

/// End a launcher with everything it started and read its status.
pub(super) fn end(mut child: Child) -> Ended {
    // The child still holds its number, because nobody has read its status.
    LauncherGuard::new(child.id()).kill_now();
    let deadline = Instant::now() + CLEANUP_TIMEOUT;
    let mut said = Vec::new();
    if let Some(mut stderr) = child.stderr.take()
        && set_waiting(stderr.as_raw_fd(), false).is_ok()
    {
        while said.len() < MAX_DETAIL_BYTES {
            match read_byte(&mut stderr) {
                Ok(Read1::Byte(byte)) => said.push(byte),
                Ok(Read1::Nothing) if wait_for(stderr.as_raw_fd(), None, deadline).is_ok() => {}
                _ => break,
            }
        }
    }
    let mut status = child.try_wait();
    while matches!(status, Ok(None)) && Instant::now() < deadline {
        std::thread::sleep(POLL_PAUSE);
        status = child.try_wait();
    }
    Ended {
        status: status.ok().flatten(),
        said,
    }
}
