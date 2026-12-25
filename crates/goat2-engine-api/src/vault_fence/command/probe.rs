//! Asking the launcher whether this machine can put up the fence.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use super::super::{FenceFailure, FenceStartError};
use super::answer::{self, AnswerLine};
use super::pipes::{Read1, end, expect_end, read_byte, set_waiting, wait_for, wait_for_exit};
use super::{FENCE_START_TIMEOUT, remove_loader_variables};

/// Ask `launcher`, an absolute path, whether this machine can put up the whole fence.
///
/// [FenceFailure::Refused] carries the reason the launcher gave. The host knows what its code means and whether agents
/// may then start without a fence. Every other failure means that nobody knows.
///
/// This waits on the calling thread, for at most [FENCE_START_TIMEOUT] and the time it takes to end the launcher. It
/// needs no Tokio runtime and starts no thread, because the host asks before it may have either.
pub fn probe_machine(launcher: &Path) -> Result<(), FenceStartError> {
    let child = start(launcher)?;
    finish(child, Instant::now() + FENCE_START_TIMEOUT)
}

fn start(launcher: &Path) -> Result<Child, FenceStartError> {
    let mut command = command(launcher, std::env::vars_os().map(|(name, _)| name));
    answer::run_launcher(launcher, || {
        crate::spawn_guard::spawn_locked(|| command.spawn())
    })
}

fn command(launcher: &Path, inherited: impl IntoIterator<Item = OsString>) -> Command {
    let mut command = Command::new(launcher);
    crate::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    crate::process::scrub_host_runtime_env(&mut command);
    remove_loader_variables(&mut command, inherited);
    command
        .arg("--probe-machine")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // The launcher puts the fence up in a child, and both have to end with this probe.
        .process_group(0);
    command
}

/// Read the answer and end what is left of the probe.
fn finish(mut child: Child, deadline: Instant) -> Result<(), FenceStartError> {
    let answer = read_answer(&mut child, deadline).and_then(|refusal| {
        wait_for_exit(&child, deadline)?;
        Ok(refusal)
    });
    let ended = end(child);
    let failure = match (answer, ended.status.and_then(|status| status.code())) {
        (Ok(None), Some(0)) => return Ok(()),
        (Ok(Some(code)), Some(1)) => FenceFailure::Refused { code },
        // The launcher exits with 0 or 1 after these lines, so another end means that it broke. Some reasons let agents
        // start without a fence, so a doubtful one must not count.
        (Ok(_), _) => FenceFailure::UnexpectedAnswer,
        (Err(failure), _) => failure,
    };
    Err(answer::failed(failure, &ended.said))
}

/// One line and nothing else. None when the launcher says that the fence can be put up.
fn read_answer(child: &mut Child, deadline: Instant) -> Result<Option<String>, FenceFailure> {
    use std::os::fd::AsRawFd;
    let stdout = child.stdout.as_mut().ok_or(FenceFailure::Closed)?;
    set_waiting(stdout.as_raw_fd(), false).map_err(|_| FenceFailure::Closed)?;
    let mut line = AnswerLine::default();
    loop {
        match read_byte(stdout)? {
            Read1::Byte(byte) if line.push(byte)? => break,
            Read1::Byte(_) => {}
            Read1::End => return Err(FenceFailure::Closed),
            Read1::Nothing => wait_for(stdout.as_raw_fd(), None, deadline)?,
        }
    }
    expect_end(stdout, deadline)?;
    // This launcher gets no policy, so there is none it could have left unread.
    line.refusal(true)
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
