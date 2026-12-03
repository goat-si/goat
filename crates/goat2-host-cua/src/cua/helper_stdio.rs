//! The GOAT 2 Computer Use helper's stdio and overlay channel, set up without a `pre_exec` hook.
//!
//! The helper reads its overlay socket on fd 3, and so does GOAT 1's, which packaged hosts adopt
//! (`helper.rs`). std places only fds 0-2 when it uses `posix_spawn`; a pre_exec dup2 onto 3 makes
//! it fork instead, and on macOS a fork while another host thread is inside a libSystem
//! once-initializer can abort the child before exec (goat2-engine-acp `process.rs`). A copy passed
//! by number would need `FD_CLOEXEC` cleared, so children other threads start meanwhile would
//! inherit it. Instead the helper starts as `/bin/sh -c 'exec "$0" "$@" 3>&1 1>&0' <helper> <args>`
//! with the MCP socket as stdin and the overlay socket as stdout: sh moves the overlay onto 3, puts
//! the MCP socket on 1 as well and execs the helper in the same process (same pid and group). Every
//! descriptor reaches only this child, through spawn file actions. MCP runs over one socketpair
//! instead of two pipes, as with GOAT 1's Node host, whose stdio pipes are socketpairs (libuv).
//! sh may add `PWD`, `SHLVL` or `_` to the helper's environment.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::transport::Transport;
use rmcp::transport::async_rw::AsyncRwTransport;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, ChildStderr, Command};

/// The `/bin/sh -c` script; the helper executable follows as `$0`, then its arguments.
pub(super) const TRAMPOLINE: &str = r#"exec "$0" "$@" 3>&1 1>&0"#;

/// How long each step of [HelperProcess]'s close waits for the helper to exit (rmcp's value).
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// The started helper: its MCP transport and the child, which is killed when this is dropped.
pub(super) struct HelperProcess {
    child: Option<Child>,
    transport: AsyncRwTransport<RoleClient, OwnedReadHalf, OwnedWriteHalf>,
}

pub(super) struct Spawned {
    pub process: HelperProcess,
    pub pid: Option<u32>,
    pub stderr: Option<ChildStderr>,
    /// The host's end of the overlay socket (fd 3 in the helper), nonblocking.
    pub overlay: UnixStream,
}

/// Start `command` (`/bin/sh -c` [TRAMPOLINE] `<helper> <args>`, `kill_on_drop` set) with the
/// MCP socket on 0 and 1, the overlay socket on 3 and stderr piped.
pub(super) fn spawn(mut command: Command) -> io::Result<Spawned> {
    let (mcp, mcp_child) = UnixStream::pair()?;
    let (overlay, overlay_child) = UnixStream::pair()?;
    command
        .stdin(Stdio::from(OwnedFd::from(mcp_child)))
        .stdout(Stdio::from(OwnedFd::from(overlay_child)))
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    // The child's ends close here, so the helper's exit reads as EOF on both sockets.
    drop(command);
    let pid = child.id();
    let stderr = child.stderr.take();
    mcp.set_nonblocking(true)?;
    overlay.set_nonblocking(true)?;
    let (read, write) = tokio::net::UnixStream::from_std(mcp)?.into_split();
    Ok(Spawned {
        process: HelperProcess {
            child: Some(child),
            transport: AsyncRwTransport::new(read, write),
        },
        pid,
        stderr,
        overlay,
    })
}

impl Transport<RoleClient> for HelperProcess {
    type Error = io::Error;

    fn send(
        &mut self,
        item: rmcp::service::TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.transport.send(item)
    }

    fn receive(
        &mut self,
    ) -> impl Future<Output = Option<rmcp::service::RxJsonRpcMessage<RoleClient>>> + Send {
        self.transport.receive()
    }

    /// As rmcp's `TokioChildProcess` closes a stdio server: end the MCP stream and wait, then
    /// SIGTERM and wait, then kill.
    async fn close(&mut self) -> Result<(), Self::Error> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        self.transport.close().await?;
        for terminate in [true, false] {
            match tokio::time::timeout(EXIT_WAIT, child.wait()).await {
                Ok(Ok(_)) => {
                    self.child = None;
                    return Ok(());
                }
                // The child stays held (and killed on drop), as rmcp keeps its cleanup guard.
                Ok(Err(error)) => return Err(error),
                Err(_) => {}
            }
            if let (true, Some(pid)) = (terminate, child.id()) {
                // SAFETY: signals our own unreaped child (its pid cannot have been reused).
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            }
        }
        child.kill().await?;
        self.child = None;
        Ok(())
    }
}
