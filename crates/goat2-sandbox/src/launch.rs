//! The host side of `goat2-sandbox-exec --status-fd` (see the launcher binary).

/// Whether the dynamic loader reads this variable. It would act in the launcher before the launcher puts up anything.
fn is_loader_key(key: &std::ffi::OsStr) -> bool {
    let key = key.as_encoded_bytes();
    key.starts_with(b"LD_") || key.starts_with(b"DYLD_") || key == b"GLIBC_TUNABLES"
}

/// Remove the loader's variables from a command that starts `goat2-sandbox-exec`, inherited ones and set ones. Call it
/// after everything else was set.
pub fn scrub_loader_env(command: &mut std::process::Command) {
    let set = command.get_envs().map(|(key, _)| key.to_os_string());
    let keys: Vec<_> = set.chain(std::env::vars_os().map(|(key, _)| key)).collect();
    for key in keys.iter().filter(|key| is_loader_key(key)) {
        command.env_remove(key);
    }
}

/// Whether `goat2-sandbox-exec` got as far as exec'ing the program (`--status-fd`).
#[derive(Debug)]
pub struct LaunchStatus(Option<std::io::PipeReader>);

impl LaunchStatus {
    /// The read end of the pipe the launcher got as `--status-fd` (None: nothing to wait for).
    pub fn new(status: Option<std::io::PipeReader>) -> Self {
        Self(status)
    }

    /// Block until the launcher has exec'd the program (`Ok`) or stopped before it (its error
    /// text, or a note that it exited or that the start could not be confirmed within `timeout`).
    /// Started means only: it said `exec` and then the pipe closed, which the close-on-exec
    /// descriptor does when the exec succeeds. Text after `exec` is the exec's failure. A pipe that
    /// stays open after `exec` (a stray copy of the write end, e.g. on macOS where std marks a new
    /// pipe CLOEXEC in a second call) is not confirmed and fails closed: a stray holder can turn a
    /// start into a reported failure, never a failure into a start.
    pub fn wait(self, timeout: std::time::Duration) -> Result<(), String> {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let Some(mut reader) = self.0 else {
            return Ok(());
        };
        let deadline = std::time::Instant::now() + timeout;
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
                return Err(if exec_said {
                    "the sandbox launcher's exec was not confirmed in time (its status pipe stayed open)"
                } else {
                    "the sandbox launcher did not start the program in time"
                }
                .into());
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
#[cfg(test)]
mod tests {
    #[test]
    fn the_loader_gets_nothing_from_the_environment() {
        let mut command = std::process::Command::new("/usr/bin/env");
        for key in [
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "GLIBC_TUNABLES",
        ] {
            command.env(key, "planted");
        }
        command.env("LDFLAGS", "kept").env("PLAIN", "kept");
        super::scrub_loader_env(&mut command);
        let output = String::from_utf8(command.output().unwrap().stdout).unwrap();
        assert!(!output.contains("planted"), "{output}");
        assert!(output.contains("LDFLAGS=kept") && output.contains("PLAIN=kept"));
    }
}
