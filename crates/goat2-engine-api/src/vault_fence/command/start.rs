//! Waiting for the launcher inside a Tokio runtime.

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

use super::super::{FenceFailure, FenceRequest, FenceStartError};
use super::answer::{self, AnswerLine, CLEANUP_TIMEOUT, MAX_DETAIL_BYTES};
use super::stop::LauncherGuard;
use super::{FencedCommand, Form, leave_open};

/// A launcher that was started and has not answered. Dropping it ends it with everything it started.
#[must_use = "dropping it stops the program"]
pub struct StartingChild {
    request: FenceRequest,
    /// Before the child, so that it acts while the child still holds its number.
    guard: LauncherGuard,
    child: Child,
    pid: u32,
    keep_stdin: bool,
    form: Form,
    answer_timeout: Duration,
}

impl FencedCommand {
    /// Start the launcher. Nothing waits here, so a caller can register the process before it calls
    /// [StartingChild::confirm].
    pub fn spawn(mut self) -> io::Result<StartingChild> {
        self.prepare()?;
        let mut command = Command::from(self.command);
        command.kill_on_drop(true);
        let folder = self.folder;
        let child = answer::launch(&self.request, Child::id, || {
            crate::spawn_guard::spawn_locked(move || {
                leave_open(folder.as_ref())?;
                command.spawn()
            })
        })?;
        // Tokio has no number only for a child somebody already waited for. Without it the group could not be ended.
        let Some(pid) = child.id() else {
            self.request.record_failed(FenceFailure::Closed.code());
            return Err(FenceStartError::from(FenceFailure::Closed).into());
        };
        Ok(StartingChild {
            request: self.request,
            guard: LauncherGuard::new(pid),
            child,
            pid,
            keep_stdin: self.keep_stdin,
            form: self.form,
            answer_timeout: self.answer_timeout,
        })
    }
}

impl StartingChild {
    /// The launcher's process id, and later the program's.
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// Wait until the launcher put the fence up and is about to become the program.
    ///
    /// The program can still fail to start, which looks like a program that exits at once. An engine therefore calls
    /// [FenceRequest::record_confirmed] after its own handshake. After any error nothing of this start runs. The child is
    /// ended when it is dropped, its process group is the caller's to end.
    pub async fn confirm(mut self) -> io::Result<Child> {
        let message = self.request.message();
        let asked = tokio::time::timeout(self.answer_timeout, ask(&mut self.child, &message)).await;
        let failure = match asked.unwrap_or(Err(FenceFailure::TimedOut)) {
            Ok(()) => {
                self.request.launcher_said_exec();
                if !self.keep_stdin {
                    self.child.stdin.take();
                }
                if self.form == Form::Discarded {
                    self.child.stdout.take();
                }
                if matches!(self.form, Form::Merged | Form::Discarded) {
                    self.child.stderr.take();
                }
                self.guard.disarm();
                return Ok(self.child);
            }
            Err(failure) => failure,
        };
        self.request.record_failed(failure.code());
        self.guard.kill_now();
        let mut said = Vec::new();
        // Both parts are bounded. A child that does not go away stays with Tokio, which reads its status later.
        let _ = tokio::time::timeout(CLEANUP_TIMEOUT, async {
            if let Some(stderr) = self.child.stderr.take() {
                let mut stderr = stderr.take(MAX_DETAIL_BYTES as u64);
                let _ = stderr.read_to_end(&mut said).await;
            }
            let _ = self.child.wait().await;
        })
        .await;
        Err(answer::failed(failure, &said).into())
    }
}

/// Send the policy and read the answer. Ok means that the program was about to start.
async fn ask(child: &mut Child, message: &[u8]) -> Result<(), FenceFailure> {
    let (Some(stdin), Some(stdout)) = (child.stdin.as_mut(), child.stdout.as_mut()) else {
        return Err(FenceFailure::Closed);
    };
    let mut sent = None;
    let line = {
        let send = async {
            stdin.write_all(message).await?;
            stdin.flush().await
        };
        let read = read_line(stdout);
        tokio::pin!(send, read);
        loop {
            // The write first: a launcher that got the whole policy may answer at once.
            tokio::select! {
                biased;
                result = &mut send, if sent.is_none() => sent = Some(result.is_ok()),
                line = &mut read => break line?,
            }
        }
    };
    let Some(code) = line.refusal(sent == Some(true))? else {
        return Ok(());
    };
    // One line and nothing else.
    match stdout.read(&mut [0u8; 1]).await {
        Ok(0) => Err(FenceFailure::Refused { code }),
        _ => Err(FenceFailure::UnexpectedAnswer),
    }
}

async fn read_line(stdout: &mut (impl AsyncRead + Unpin)) -> Result<AnswerLine, FenceFailure> {
    let mut line = AnswerLine::default();
    loop {
        let mut byte = [0u8; 1];
        match stdout.read(&mut byte).await {
            Ok(0) | Err(_) => return Err(FenceFailure::Closed),
            Ok(_) if line.push(byte[0])? => return Ok(line),
            Ok(_) => {}
        }
    }
}
