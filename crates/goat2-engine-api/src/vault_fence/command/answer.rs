//! The launcher's answer: one line, `exec` or `fence:<code>`. Both forms of waiting read it with these rules.

use std::path::Path;
use std::time::Duration;

use super::super::{FenceFailure, FenceRequest, FenceStartError};

/// The longest answer, without its newline.
const MAX_ANSWER_BYTES: usize = 128;
/// How much of the launcher's error output goes into the log.
pub(super) const MAX_DETAIL_BYTES: usize = 4096;
/// How long a launcher that was stopped may take to disappear and to release its error output.
pub(super) const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

/// The answer as far as it was read. It takes one byte at a time, because what follows belongs to the program.
#[derive(Default)]
pub(super) struct AnswerLine(Vec<u8>);

impl AnswerLine {
    /// True at the end of the line.
    pub(super) fn push(&mut self, byte: u8) -> Result<bool, FenceFailure> {
        if byte == b'\n' {
            return Ok(true);
        }
        if self.0.len() == MAX_ANSWER_BYTES {
            return Err(FenceFailure::UnexpectedAnswer);
        }
        self.0.push(byte);
        Ok(false)
    }

    /// The code of a refusal, or None when the program was about to start.
    ///
    /// `whole_policy` says whether the launcher took all of the policy. If not, the fence cannot be up, and the rest of
    /// the policy would reach the program.
    pub(super) fn refusal(self, whole_policy: bool) -> Result<Option<String>, FenceFailure> {
        if self.0 == b"exec" {
            return if whole_policy {
                Ok(None)
            } else {
                Err(FenceFailure::UnexpectedAnswer)
            };
        }
        self.0
            .strip_prefix(b"fence:")
            .and_then(|code| std::str::from_utf8(code).ok())
            .filter(|code| is_code(code))
            .map(|code| Some(code.to_owned()))
            .ok_or(FenceFailure::UnexpectedAnswer)
    }
}

/// A code goes into messages, so it may only look like one.
fn is_code(code: &str) -> bool {
    !code.is_empty()
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The error for a start that ended with `failure`, with what the launcher wrote about it.
pub(super) fn failed(failure: FenceFailure, said: &[u8]) -> FenceStartError {
    let said = String::from_utf8_lossy(said);
    FenceStartError::new(failure, goat2_secret_redaction::redact_text(said.trim()))
}

/// Start the launcher for `request` through `spawn`, which must take the spawn lock. `id` gives the number of the process.
pub(super) fn launch<T>(
    request: &FenceRequest,
    id: impl FnOnce(&T) -> Option<u32>,
    spawn: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    request.claim()?;
    let started = run_launcher(request.launcher(), spawn);
    request.launched(started.as_ref().ok().and_then(id));
    started.map_err(|error| {
        request.record_failed(error.failure.code());
        error.into()
    })
}

/// Start `launcher` through `spawn`, which must take the spawn lock. A name would be looked up on `PATH`, which agents
/// can change.
pub(super) fn run_launcher<T>(
    launcher: &Path,
    spawn: impl FnOnce() -> std::io::Result<T>,
) -> Result<T, FenceStartError> {
    let started = if launcher.is_absolute() {
        spawn()
    } else {
        Err(std::io::ErrorKind::InvalidInput.into())
    };
    started.map_err(|error| {
        let failure = FenceFailure::LauncherFailed(error.kind());
        FenceStartError::new(failure, error.to_string())
    })
}
