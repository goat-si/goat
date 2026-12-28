//! One short run of the Muse CLI (`--version`, `skills list`), bounded in time and output.

use std::time::Duration;

use tokio::io::AsyncReadExt;

use crate::process::{ChildProcess, Launch};

pub(super) enum RunError {
    NotFound,
    Spawn,
    TimedOut,
}

pub(super) struct Finished {
    /// It exited with success and its whole output was read.
    pub(super) succeeded: bool,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: String,
}

pub(super) async fn run(
    command: &Launch,
    timeout: Duration,
    limit: usize,
) -> Result<Finished, RunError> {
    if timeout.is_zero() {
        return Err(RunError::TimedOut);
    }
    let mut child = ChildProcess::spawn(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            RunError::NotFound
        } else {
            RunError::Spawn
        }
    })?;
    drop(child.take_stdin());
    let stdout = child.take_stdout();
    let work = async {
        let read = async {
            let mut output = Vec::new();
            if let Some(mut stdout) = stdout {
                let mut buf = [0u8; 4096];
                loop {
                    let n = stdout.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    if output.len() + n > limit {
                        return Err(std::io::Error::other("output too large"));
                    }
                    output.extend_from_slice(&buf[..n]);
                }
            }
            Ok(output)
        };
        tokio::try_join!(read, child.wait())
    };
    let completed = tokio::time::timeout(timeout, work).await;
    child.shutdown().await;
    let (succeeded, stdout) = match completed {
        Err(_) => return Err(RunError::TimedOut),
        Ok(Ok((stdout, status))) => (status.success(), stdout),
        Ok(Err(_)) => (false, Vec::new()),
    };
    Ok(Finished {
        succeeded,
        stdout,
        stderr: child.stderr_tail(),
    })
}
