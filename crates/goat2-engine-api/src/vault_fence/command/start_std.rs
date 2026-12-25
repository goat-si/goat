//! Waiting for the launcher without a Tokio runtime and without starting a thread. The host starts programs this way
//! before it may have threads.

use std::io::{self, ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::process::Child;
use std::time::{Duration, Instant};

use super::super::{FenceFailure, FenceRequest, FenceStartError};
use super::answer::{self, AnswerLine};
use super::pipes::{Read1, end, expect_end, read_byte, set_waiting, wait_for};
use super::{FencedCommand, Form, leave_open};

/// A launcher that was started and has not answered. Dropping it ends it with everything it started.
#[must_use = "dropping it stops the program"]
pub struct StartingStdChild {
    request: FenceRequest,
    /// None once the program was handed over or ended.
    child: Option<Child>,
    pid: u32,
    keep_stdin: bool,
    form: Form,
    answer_timeout: Duration,
}

impl FencedCommand {
    /// [Self::spawn] for a caller without a Tokio runtime.
    pub fn spawn_std(mut self) -> io::Result<StartingStdChild> {
        self.prepare()?;
        let (folder, mut command) = (self.folder, self.command);
        let id = |child: &Child| Some(child.id());
        let child = answer::launch(&self.request, id, || {
            crate::spawn_guard::spawn_locked(move || {
                leave_open(folder.as_ref())?;
                command.spawn()
            })
        })?;
        Ok(StartingStdChild {
            request: self.request,
            pid: child.id(),
            child: Some(child),
            keep_stdin: self.keep_stdin,
            form: self.form,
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
            return Err(answer::failed(failure, &end(child).said).into());
        }
        self.request.launcher_said_exec();
        if !self.keep_stdin {
            child.stdin.take();
        }
        if self.form == Form::Discarded {
            child.stdout.take();
        }
        if matches!(self.form, Form::Merged | Form::Discarded) {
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
    expect_end(stdout, deadline)?;
    Err(FenceFailure::Refused { code })
}
