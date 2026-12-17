use super::*;
use goat2_host_mesh::pen_node::{self, NodeAnswer};
use goat2_mesh::pen::PenImpl;

/// Default [`HealthProbe`] that connects to the local Pen node's control socket (its socket work lives in
/// goat2_host_mesh::pen_node: the default path's status request, and the `GOAT_PEN_IMPL=rust` check).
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

    /// SIGTERM to the pid the node's status reported: goat2-pen up --foreground ends cleanly on it and writes no down
    /// marker. Not on Windows (the supervisor leaves a Windows node alone).
    fn stop_external(&self, pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                let pid = pid
                    .and_then(|p| libc::pid_t::try_from(p).ok())
                    .filter(|p| *p > 1 && *p as u32 != std::process::id())
                    .ok_or("the node reported no pid to stop")?;
                // SAFETY: kill only sends SIGTERM to the pid the node itself reported moments ago.
                if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                Ok(())
            }
            #[cfg(not(unix))]
            {
                let _ = pid;
                Err("stopping an external node is not supported here".into())
            }
        })
    }
}
