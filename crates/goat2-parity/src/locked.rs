//! std `Command::output()` / `status()` with only the spawn under the host's spawn lock
//! (goat2_engine_api::spawn_guard, macOS CLOEXEC leak); the wait runs outside it.

use std::io;
use std::process::{Command, ExitStatus, Output, Stdio};

/// std `output()` for a command whose stdio the caller left unset: its defaults (stdin null, stdout and
/// stderr piped), the spawn locked, the output collected outside the lock.
pub(crate) fn output(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?.wait_with_output()
}

/// std `status()`: the stdio the caller set (inherited otherwise), the spawn locked, the wait outside.
pub(crate) fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?.wait()
}
