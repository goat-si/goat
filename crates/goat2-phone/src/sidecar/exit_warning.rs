//! Host log note about a sidecar that ended on its own after it was ready.

use std::process::ExitStatus;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

/// Exits are logged at most once in this time, so a sidecar that keeps dying does not fill the host log.
const EXIT_WARN_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct ExitWarning {
    last: StdMutex<Option<Instant>>,
}

impl ExitWarning {
    /// Logs the exit code only: the sidecar's own output can name devices.
    pub(super) fn note(&self, status: ExitStatus) {
        let now = Instant::now();
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|at| now.saturating_duration_since(at) < EXIT_WARN_INTERVAL) {
            return;
        }
        *last = Some(now);
        tracing::warn!(
            target: "goat2_phone::sidecar",
            exit_code = exit_code(status),
            "agent-iphone exited after startup"
        );
    }
}

/// On Unix a process ended by a signal reads as 128 plus the signal number.
fn exit_code(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.code().or_else(|| status.signal().map(|s| 128 + s))
    }
    #[cfg(not(unix))]
    status.code()
}
