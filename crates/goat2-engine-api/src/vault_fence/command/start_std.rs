//! Waiting for the launcher without a Tokio runtime and without starting a thread. The host starts programs this way
//! before it may have threads.

use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::process::Child;
use std::time::{Duration, Instant};

use super::super::{FenceFailure, FenceRequest, FenceStartError};
use super::FencedCommand;
use super::answer::{self, AnswerLine, CLEANUP_TIMEOUT, MAX_DETAIL_BYTES};
use crate::GroupGuard;

/// A launcher that was started and has not answered. Dropping it ends its whole process group.
#[must_use = "dropping it stops the program"]
pub struct StartingStdChild {
    request: FenceRequest,
    /// None once the program was handed over or ended.
    child: Option<Child>,
    pid: u32,
    keep_stdin: bool,
    merged: bool,
    answer_timeout: Duration,
}

impl FencedCommand {
    /// [Self::spawn] for a caller without a Tokio runtime.
    pub fn spawn_std(mut self) -> io::Result<StartingStdChild> {
        self.prepare()?;
        let child = answer::launch(&self.request, || {
            crate::spawn_guard::spawn_locked(|| self.command.spawn())
        })?;
        Ok(StartingStdChild {
            request: self.request,
            pid: child.id(),
            child: Some(child),
            keep_stdin: self.keep_stdin,
            merged: self.merged,
            answer_timeout: self.answer_timeout,
        })
    }
}

impl StartingStdChild {
    /// The launcher's process id, and later the program's.
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// [super::StartingChild::confirm] on this thread. The child it returns is an ordinary one of the standard library,
    /// so dropping it ends nothing.
    pub fn confirm_blocking(mut self) -> io::Result<Child> {
        let Some(mut child) = self.child.take() else {
            return Err(FenceStartError::from(FenceFailure::Closed).into());
        };
        let deadline = Instant::now() + self.answer_timeout;
        if let Err(failure) = ask(&mut child, &self.request.message(), deadline) {
            self.request.record_failed(failure.code());
            return Err(answer::failed(failure, &end(child)).into());
        }
        self.request.launcher_said_exec();
        if !self.keep_stdin {
            child.stdin.take();
        }
        if self.merged {
            child.stderr.take();
        }
        Ok(child)
    }
}

impl Drop for StartingStdChild {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            end(child);
        }
    }
}

/// Send the policy and read the answer. Ok means that the program was about to start, and that both pipes wait again
/// when the caller uses them.
fn ask(child: &mut Child, message: &[u8], deadline: Instant) -> Result<(), FenceFailure> {
    let (Some(stdin), Some(stdout)) = (child.stdin.as_mut(), child.stdout.as_mut()) else {
        return Err(FenceFailure::Closed);
    };
    let (input, output) = (stdin.as_raw_fd(), stdout.as_raw_fd());
    let both = |waits| set_waiting(input, waits).and_then(|()| set_waiting(output, waits));
    both(false).map_err(|_| FenceFailure::Closed)?;

    let mut unsent = message;
    let mut reads = true;
    let mut line = AnswerLine::default();
    let line = loop {
        // The write first: a launcher that got the whole policy may answer at once.
        while reads && !unsent.is_empty() {
            match stdin.write(unsent) {
                Ok(count) if count > 0 => unsent = &unsent[count..],
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Ok(_) | Err(_) => reads = false,
            }
        }
        match read_byte(stdout)? {
            Read1::Byte(byte) if line.push(byte)? => break line,
            Read1::Byte(_) => {}
            Read1::End => return Err(FenceFailure::Closed),
            Read1::Nothing => {
                let writes = (reads && !unsent.is_empty()).then_some(input);
                wait_for(output, writes, deadline)?;
            }
        }
    };
    let Some(code) = line.refusal(unsent.is_empty())? else {
        return both(true).map_err(|_| FenceFailure::Closed);
    };
    // One line and nothing else.
    loop {
        match read_byte(stdout)? {
            Read1::End => return Err(FenceFailure::Refused { code }),
            Read1::Byte(_) => return Err(FenceFailure::UnexpectedAnswer),
            Read1::Nothing => wait_for(output, None, deadline)?,
        }
    }
}

enum Read1 {
    Byte(u8),
    Nothing,
    End,
}

fn read_byte(stdout: &mut impl Read) -> Result<Read1, FenceFailure> {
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
fn wait_for(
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
fn set_waiting(fd: RawFd, waits: bool) -> io::Result<()> {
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

/// End the process group and return what the launcher wrote to its error output.
fn end(mut child: Child) -> Vec<u8> {
    // The child still holds its number, because nobody has read its status.
    GroupGuard::new(Some(child.id())).kill_now();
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
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    said
}
