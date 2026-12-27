use super::*;
use crate::pen_node::{self, NodeAnswer};
use goat2_mesh::pen::PenImpl;

/// Default [`HealthProbe`] that connects to the local Pen node's control socket (its socket work lives in
/// crate::pen_node: the default path's status request, and the `GOAT_PEN_IMPL=rust` check).
#[derive(Debug, Clone)]
pub struct ControlSocketProbe {
    node: PenNode,
    timeout: Duration,
    implementation: PenImpl,
}

impl ControlSocketProbe {
    pub fn new(node: PenNode, timeout: Duration) -> Self {
        let implementation = goat2_mesh::pen::impl_selection().requested;
        Self {
            node,
            timeout,
            implementation,
        }
    }

    pub fn from_config(config: &SupervisorConfig) -> Self {
        let node = PenNode {
            dir: config.pen_home.clone(),
            channel: config.channel,
        };
        Self {
            node,
            timeout: config.health_probe_timeout,
            implementation: config.pen_impl,
        }
    }

    /// Any status on the default path (as before the switch); only a Rust daemon that passed the check with `rust`.
    pub(super) async fn query_status(&self) -> Result<ExternalPenStatus, String> {
        match pen_node::probe_node(&self.node, self.implementation, self.timeout).await {
            NodeAnswer::Rust(s) => Ok(s),
            NodeAnswer::Go(s) if self.implementation == PenImpl::Go => Ok(s),
            NodeAnswer::Go(_) => Err(goat2_mesh::pen::IMPL_MISMATCH_GO.into()),
            NodeAnswer::Absent(e) | NodeAnswer::Unverified(e) => Err(e),
        }
    }
}

impl HealthProbe for ControlSocketProbe {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.query_status().await.map(|_| ()) })
    }

    fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
        Box::pin(async move { self.query_status().await })
    }

    fn identify(&self) -> BoxFuture<'_, NodeAnswer> {
        Box::pin(pen_node::probe_node(
            &self.node,
            self.implementation,
            self.timeout,
        ))
    }

    fn yield_rust(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(pen_node::yield_node(&self.node, self.timeout))
    }

    /// Ends the process with the pid the node's status reported, without a down marker. Unix sends SIGTERM, on which
    /// goat2-pen up --foreground ends cleanly. Windows has no such signal for a process without a console, so
    /// [end_go_daemon] terminates it, as Task Scheduler's /End does to a daemon its task runs; Pen's files are written to
    /// survive that.
    fn stop_external(&self, pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let pid = pid
                .filter(|p| *p > 1 && *p != std::process::id())
                .ok_or("the node reported no pid to stop")?;
            #[cfg(unix)]
            {
                let pid =
                    libc::pid_t::try_from(pid).map_err(|_| "the node reported no pid to stop")?;
                // SAFETY: kill only sends SIGTERM to the pid the node itself reported moments ago.
                if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                Ok(())
            }
            #[cfg(windows)]
            {
                let answer = pen_node::probe_node(&self.node, PenImpl::Go, self.timeout);
                end_go_daemon(self.node.channel, pid, answer).await
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = pid;
                Err("stopping an external node is not supported here".into())
            }
        })
    }
}

/// Terminates process `pid` once it is proven to be the Go daemon of this node. Windows reuses pids soon, so the process is
/// identified (its program and creation time) before the node is asked again over its socket (`answer`): a node that still
/// names `pid` then is that very process, and only a process with the same identity is ended, on the handle it is checked on.
#[cfg(windows)]
async fn end_go_daemon(
    channel: PenChannel,
    pid: u32,
    answer: impl Future<Output = NodeAnswer>,
) -> Result<(), String> {
    use goat2_engine_api::windows_process::{identity, terminate_if};
    let daemon = identity(pid).filter(|p| pen_node::is_go_program(channel, &p.image));
    match answer.await {
        // it ended by itself
        NodeAnswer::Absent(_) => return Ok(()),
        NodeAnswer::Go(status) if status.pid == Some(pid) => {}
        _ => return Err(format!("the node no longer names process {pid}")),
    }
    let daemon = daemon.ok_or_else(|| {
        format!(
            "process {pid} is not {}.exe, or this user may not look at it",
            pen_node::go_program(channel)
        )
    })?;
    if terminate_if(pid, |p| *p == daemon) {
        Ok(())
    } else {
        Err(format!("process {pid} could not be ended"))
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
