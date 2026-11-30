//! One isolated screen-cell process. The caller owns its thread and turn lifecycle.
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::watch,
    time::timeout,
};

const FRAME_LIMIT: u64 = 256 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const BACKSTOP: Duration = Duration::from_secs(2);

pub(super) async fn spawn_retry<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    #[cfg(unix)]
    let mut attempts = 0u64;
    loop {
        match spawn() {
            #[cfg(unix)]
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
            }
            result => return result,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ChildError {
    #[error("screen child I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("screen child sent an invalid frame")]
    Protocol,
    #[error("screen child deadline expired")]
    Deadline,
    #[error("screen child startup stopped")]
    StartupStopped,
}

/// A booted child, killed when dropped. Only one cell may run at a time.
pub struct ScreenChild {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

pub struct CellRequest<'a> {
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub cell_id: &'a str,
    pub code: &'a str,
    pub reset: bool,
    pub limits: Value,
    pub wall_ms: u64,
}

/// The packaged helper sits next to the host executable.
pub fn helper_path() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("goat2-screen-cell{}", std::env::consts::EXE_SUFFIX)))
}

impl ScreenChild {
    pub async fn spawn(path: &Path) -> Result<Self, ChildError> {
        Self::spawn_inner(path, None).await
    }

    pub(crate) async fn spawn_cancellable(
        path: &Path,
        cancel: watch::Receiver<bool>,
    ) -> Result<Self, ChildError> {
        Self::spawn_inner(path, Some(cancel)).await
    }

    async fn spawn_inner(
        path: &Path,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> Result<Self, ChildError> {
        let mut command = Command::new(path);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
            // SAFETY: setpriority is async-signal-safe and touches only the child process.
            unsafe {
                command.pre_exec(|| {
                    let current = libc::getpriority(libc::PRIO_PROCESS, 0);
                    if libc::setpriority(libc::PRIO_PROCESS, 0, (current + 10).min(19)) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        // A freshly installed executable can briefly be held open by another fork. Match the
        // host's Git spawn retry; every error other than ETXTBSY is returned immediately.
        let mut child = tokio::select! {
            biased;
            _ = async {
                match cancel.as_mut() {
                    Some(cancel) => { if !*cancel.borrow() { let _ = cancel.changed().await; } },
                    None => std::future::pending::<()>().await,
                }
            } => return Err(ChildError::StartupStopped),
            result = spawn_retry(|| command.spawn()) => result?,
        };
        let input = child.stdin.take().ok_or(ChildError::Protocol)?;
        let output = BufReader::new(child.stdout.take().ok_or(ChildError::Protocol)?);
        let mut session = Self {
            child,
            input,
            output,
        };
        let handshake = async {
            let hello = session.read_frame().await?;
            if hello["t"] != "hello" || hello["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            session.send(&json!({"t":"boot", "version":1})).await?;
            let ready = session.read_frame().await?;
            if ready["t"] != "ready" || ready["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            Ok(())
        };
        let stopped = async {
            match cancel.as_mut() {
                Some(cancel) => {
                    if !*cancel.borrow() {
                        let _ = cancel.changed().await;
                    }
                }
                None => std::future::pending::<()>().await,
            }
        };
        let boot = async {
            tokio::select! { biased; _ = stopped => Err(ChildError::StartupStopped), result = handshake => result }
        };
        match timeout(STARTUP_TIMEOUT, boot).await {
            Ok(Ok(())) => Ok(session),
            Ok(Err(e)) => {
                session.kill().await;
                Err(e)
            }
            Err(_) => {
                session.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }

    pub async fn kill(&mut self) {
        self.kill_group();
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }

    fn kill_group(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: the child is the leader of its own process group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }

    pub fn is_alive(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }

    async fn send(&mut self, frame: &Value) -> Result<(), ChildError> {
        let mut bytes = serde_json::to_vec(frame).map_err(|_| ChildError::Protocol)?;
        if bytes.len() as u64 > FRAME_LIMIT {
            return Err(ChildError::Protocol);
        }
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn read_frame(&mut self) -> Result<Value, ChildError> {
        let mut line = Vec::new();
        let n = (&mut self.output)
            .take(FRAME_LIMIT + 2)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 || n as u64 > FRAME_LIMIT + 1 || line.last() != Some(&b'\n') {
            return Err(ChildError::Protocol);
        }
        serde_json::from_slice(&line).map_err(|_| ChildError::Protocol)
    }

    /// Start the wall budget only after the child has completed its handshake.
    pub async fn run(&mut self, request: CellRequest<'_>) -> Result<Value, ChildError> {
        let CellRequest {
            run_id,
            turn_id,
            cell_id,
            code,
            reset,
            limits,
            wall_ms,
        } = request;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ChildError::Protocol)?
            .as_millis();
        let deadline_ms = (now.min(u64::MAX as u128) as u64).saturating_add(wall_ms);
        let remaining = Duration::from_millis(wall_ms).saturating_add(BACKSTOP);
        let work = async {
            self.send(&json!({"t":"cell", "runId":run_id, "turnId":turn_id, "cellId":cell_id, "code":code, "reset":reset, "limits":limits, "deadlineMs":deadline_ms})).await?;
            loop {
                let frame = self.read_frame().await?;
                if frame["cellId"] != cell_id {
                    return Err(ChildError::Protocol);
                }
                match frame["t"].as_str() {
                    Some("result") => return Ok(frame),
                    Some("call")
                        if frame["callId"].as_u64().is_some()
                            && frame["runId"] == run_id
                            && frame["turnId"] == turn_id =>
                    {
                        self.send(&json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"unavailable", "message":"screen targets are not connected yet", "effectStarted":false, "nextStep":"Connect a screen target."}})).await?;
                    }
                    _ => return Err(ChildError::Protocol),
                }
            }
        };
        match timeout(remaining, work).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(e)) => {
                self.kill().await;
                Err(e)
            }
            Err(_) => {
                self.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }
}

impl Drop for ScreenChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn helper_has_own_process_group_and_lower_priority() {
        let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
            .await
            .unwrap();
        let pid = child.child.id().unwrap() as libc::pid_t;
        // SAFETY: querying the live child does not change process state.
        let (group, priority) = unsafe {
            (
                libc::getpgid(pid),
                libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t),
            )
        };
        child.kill().await;
        assert_eq!(group, pid);
        assert!(priority >= 10, "priority was {priority}");
    }
}
