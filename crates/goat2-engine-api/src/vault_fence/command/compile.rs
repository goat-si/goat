//! Letting the launcher compile the profile of a policy, for starts that come later.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use super::super::{FenceFailure, FenceStartError};
use super::answer;
use super::pipes::{end, set_waiting, wait_for, wait_for_exit};
use super::{FENCE_START_TIMEOUT, remove_loader_variables};

/// Far above a real one. The launcher has a limit of its own.
const MAX_BYTES: usize = 1024 * 1024;

/// What [super::FenceRequest::with_compiled_profile] takes, for the fence of `policy` as the disk is now. `launcher` is an absolute
/// path. Nothing is started behind the fence.
///
/// Waits on the calling thread for at most [FENCE_START_TIMEOUT] and the time it takes to end the launcher.
pub fn compile_profile(launcher: &Path, policy: &[u8]) -> Result<Vec<u8>, FenceStartError> {
    let mut command = Command::new(launcher);
    crate::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    crate::process::scrub_host_runtime_env(&mut command);
    remove_loader_variables(&mut command, std::env::vars_os().map(|(name, _)| name));
    command
        .arg("--compile-vault-fence")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = answer::run_launcher(launcher, || {
        crate::spawn_guard::spawn_locked(|| command.spawn())
    })?;
    let deadline = Instant::now() + FENCE_START_TIMEOUT;
    let read =
        exchange(&mut child, &super::super::request::framed(policy), deadline).and_then(|out| {
            wait_for_exit(&child, deadline)?;
            Ok(out)
        });
    let ended = end(child);
    let is_done = ended.status.is_some_and(|status| status.success());
    match read {
        Ok(out) if is_done && !out.is_empty() => Ok(out),
        Ok(_) => Err(answer::failed(FenceFailure::Closed, &ended.said)),
        Err(failure) => Err(answer::failed(failure, &ended.said)),
    }
}

/// Send `message`, close the launcher's input and read its output to the end.
fn exchange(child: &mut Child, message: &[u8], deadline: Instant) -> Result<Vec<u8>, FenceFailure> {
    let closed = |_| FenceFailure::Closed;
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.as_mut().ok_or(FenceFailure::Closed)?;
    set_waiting(stdout.as_raw_fd(), false).map_err(closed)?;
    if let Some(stdin) = &stdin {
        set_waiting(stdin.as_raw_fd(), false).map_err(closed)?;
    }
    let mut unsent = message;
    let mut out = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        while let Some(pipe) = &mut stdin {
            match pipe.write(unsent) {
                Ok(count) if count > 0 => unsent = &unsent[count..],
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                // All of it is sent, or the launcher reads no more. Then its error output says why.
                Ok(_) | Err(_) => stdin = None,
            }
            if unsent.is_empty() {
                stdin = None;
            }
        }
        match stdout.read(&mut buffer) {
            Ok(0) => return Ok(out),
            Ok(count) if out.len() + count > MAX_BYTES => {
                return Err(FenceFailure::UnexpectedAnswer);
            }
            Ok(count) => out.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let writable = stdin.as_ref().map(AsRawFd::as_raw_fd);
                wait_for(stdout.as_raw_fd(), writable, deadline)?;
            }
            Err(error) => return Err(closed(error)),
        }
    }
}

#[cfg(test)]
#[path = "compile_tests.rs"]
mod tests;
