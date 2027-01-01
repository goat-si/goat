//! Lifetime of Aside CLI helpers and streaming process groups.

use std::process::ExitStatus;
use std::time::Duration;

use goat2_engine_api::process::GroupGuard;
use goat2_engine_api::spawn_guard::spawn_locked;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::time::timeout;

use crate::config::AsideAcpConfig;
use crate::errors::AsideError;

const MAX_SHORT_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
const SHORT_TERMINATE_GRACE: Duration = Duration::from_millis(500);
pub(crate) const TERMINATE_GRACE: Duration = Duration::from_secs(3);
const REAP_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct AbortOnDrop<T>(pub(crate) tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn read_output(pipe: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.take(MAX_SHORT_OUTPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_SHORT_OUTPUT_BYTES {
        return Err(std::io::Error::other(
            "aside CLI helper output exceeded 4 MiB",
        ));
    }
    Ok(bytes)
}

pub(crate) async fn finish_short_command(
    cfg: &AsideAcpConfig,
    mut cmd: Command,
    timeout_secs: u64,
) -> Result<String, AsideError> {
    let mut child = spawn_locked(|| cmd.spawn())
        .map_err(|e| AsideError::internal(format!("failed to spawn aside CLI: {e}")))?;
    let mut group = GroupGuard::new(child.id());
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AsideError::internal("aside CLI stdout pipe unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AsideError::internal("aside CLI stderr pipe unavailable"))?;
    // Keep the leader unreaped while descendants can still hold either pipe open.
    let output = async {
        let (stdout, stderr) = tokio::try_join!(read_output(stdout), read_output(stderr))?;
        let status = child.wait().await?;
        group.disarm();
        Ok::<_, std::io::Error>((status, stdout, stderr))
    };
    let (status, stdout, stderr) = match timeout(Duration::from_secs(timeout_secs), output).await {
        Ok(Ok(output)) => output,
        failure => {
            terminate_child(&mut child, &mut group, SHORT_TERMINATE_GRACE).await;
            return Err(match failure {
                Ok(Err(e)) => AsideError::internal(format!("aside CLI command failed: {e}")),
                _ => AsideError::internal("aside CLI helper command timed out"),
            });
        }
    };
    let stdout = String::from_utf8_lossy(&stdout).into_owned();
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    if status.success() {
        Ok(stdout)
    } else {
        let msg = if !stderr.trim().is_empty() {
            stderr
        } else if !stdout.trim().is_empty() {
            stdout
        } else {
            format!("aside CLI exited with status {status}")
        };
        Err(AsideError::classify(&cfg.without_token(&msg)))
    }
}

pub(crate) async fn terminate_child(
    child: &mut Child,
    group: &mut GroupGuard,
    grace: Duration,
) -> Option<ExitStatus> {
    #[cfg(unix)]
    if let Some(pgid) = child
        .id()
        .and_then(|p| i32::try_from(p).ok())
        .filter(|&p| p > 0)
    {
        // SAFETY: process_group(0) made our still-unreaped child the group leader.
        unsafe {
            libc::kill(-pgid, libc::SIGTERM);
        }
        let _ = timeout(grace, wait_unreaped_exit(pgid)).await;
    }
    #[cfg(not(unix))]
    {
        let _ = grace;
        let _ = child.start_kill();
    }
    // The leader still reserves the PGID even if only a grandchild ignored SIGTERM.
    group.kill_now();
    timeout(REAP_TIMEOUT, child.wait()).await.ok()?.ok()
}

#[cfg(unix)]
async fn wait_unreaped_exit(pid: i32) {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut chld) = signal(SignalKind::child()) else {
        return;
    };
    while !has_exited_unreaped(pid) {
        if chld.recv().await.is_none() {
            break;
        }
    }
}

#[cfg(unix)]
fn has_exited_unreaped(pid: i32) -> bool {
    loop {
        // SAFETY: zeroed siginfo_t is a valid output buffer for waitid(2).
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let options = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
        // SAFETY: queries our unreaped child without reaping it.
        let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) };
        if rc == 0 {
            // SAFETY: waitid filled `info`; si_pid stays 0 while the child is still running.
            return unsafe { info.si_pid() } != 0;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return true;
        }
    }
}
