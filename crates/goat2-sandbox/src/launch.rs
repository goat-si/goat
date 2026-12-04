//! The host side of `goat2-sandbox-exec --status-fd` (see the launcher binary).

/// Whether `goat2-sandbox-exec` got as far as exec'ing the program (`--status-fd`).
#[derive(Debug)]
pub struct LaunchStatus(Option<std::io::PipeReader>);

impl LaunchStatus {
    /// The read end of the pipe the launcher got as `--status-fd` (None: nothing to wait for).
    pub fn new(status: Option<std::io::PipeReader>) -> Self {
        Self(status)
    }

    /// Block until the launcher has exec'd the program (`Ok`) or stopped before it: its error text,
    /// or a note that it exited (or did not answer within `timeout`) without saying `exec`. The
    /// answer is the first line: a stray holder of the write end (a child that inherited it, e.g. on
    /// macOS in the gap before std marks a new pipe CLOEXEC) can keep EOF from coming, never the line.
    pub fn wait(self, timeout: std::time::Duration) -> Result<(), String> {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let Some(mut reader) = self.0 else {
            return Ok(());
        };
        let deadline = std::time::Instant::now() + timeout;
        let mut said = Vec::new();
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
                return Err("the sandbox launcher did not start the program in time".into());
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
            if let Some(end) = said.iter().position(|&b| b == b'\n') {
                return match &said[..end] {
                    b"exec" => Ok(()),
                    line => Err(String::from_utf8_lossy(line).trim().to_owned()),
                };
            }
            if said.len() > 64 * 1024 {
                break;
            }
        }
        match said.as_slice() {
            b"" => Err("the sandbox launcher exited before starting the program".into()),
            text => Err(String::from_utf8_lossy(text).trim().to_owned()),
        }
    }
}
