//! The host side of `goat2-sandbox-exec --status-fd` (see the launcher binary).

/// After the launcher's `exec` line, how long a status pipe that neither closes nor says more is
/// waited on before the start counts as done. The descriptor closes on exec, so EOF normally comes at
/// once; it stays open only while some other process holds an inherited copy of the write end (on
/// macOS std marks a new pipe CLOEXEC in a second call, so a child spawned meanwhile can get one). An
/// exec failure writes its error right after the line, well inside this grace.
pub const AFTER_EXEC_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether `goat2-sandbox-exec` got as far as exec'ing the program (`--status-fd`).
#[derive(Debug)]
pub struct LaunchStatus(Option<std::io::PipeReader>);

impl LaunchStatus {
    /// The read end of the pipe the launcher got as `--status-fd` (None: nothing to wait for).
    pub fn new(status: Option<std::io::PipeReader>) -> Self {
        Self(status)
    }

    /// Block until the launcher has exec'd the program (`Ok`) or stopped before it (its error
    /// text, or a note that it exited or did not answer within `timeout`). Started means: it said
    /// `exec` and then the pipe closed (the exec succeeded), or nothing more came within
    /// [AFTER_EXEC_GRACE] (a stray holder keeps the pipe open). Anything after `exec` is the exec's
    /// failure.
    pub fn wait(self, timeout: std::time::Duration) -> Result<(), String> {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let Some(mut reader) = self.0 else {
            return Ok(());
        };
        let mut deadline = std::time::Instant::now() + timeout;
        let mut said = Vec::new();
        let mut exec_said = false;
        let mut chunk = [0u8; 4096];
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let mut poll = libc::pollfd {
                fd: reader.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polls one live descriptor owned by `reader`.
            let ready =
                unsafe { libc::poll(&mut poll, 1, left.as_millis().min(i32::MAX as u128) as i32) };
            if ready == 0 {
                return if exec_said {
                    Ok(())
                } else {
                    Err("the sandbox launcher did not start the program in time".into())
                };
            }
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("waiting for the sandbox launcher status: {error}"));
            }
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => said.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("reading the sandbox launcher status: {e}")),
            }
            if !exec_said && said.starts_with(b"exec\n") {
                exec_said = true;
                said.drain(..5);
                deadline = deadline.min(std::time::Instant::now() + AFTER_EXEC_GRACE);
            }
            let complete_line = said.contains(&b'\n');
            if complete_line && (exec_said || !b"exec\n".starts_with(&said)) {
                // A full line other than the first `exec`: the launcher's error.
                return Err(String::from_utf8_lossy(&said).trim().to_owned());
            }
            if said.len() > 64 * 1024 {
                break;
            }
        }
        match (exec_said, said.as_slice()) {
            (true, b"") => Ok(()),
            (false, b"") => Err("the sandbox launcher exited before starting the program".into()),
            (_, text) => Err(String::from_utf8_lossy(text).trim().to_owned()),
        }
    }
}
