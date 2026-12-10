//! The default health probe: the local Pen node's control socket.

use super::*;

/// Default [`HealthProbe`] that connects to the local Pen node's control socket.
#[derive(Debug, Clone)]
pub struct ControlSocketProbe {
    node: PenNode,
    timeout: Duration,
}

impl ControlSocketProbe {
    pub fn new(node: PenNode, timeout: Duration) -> Self {
        Self { node, timeout }
    }

    pub fn from_config(config: &SupervisorConfig) -> Self {
        Self {
            node: PenNode {
                dir: config.pen_home.clone(),
                channel: config.channel,
            },
            timeout: config.health_probe_timeout,
        }
    }

    pub(super) async fn query_status(&self) -> Result<ExternalPenStatus, String> {
        let probe_fut = async {
            use tokio::io::{
                AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader,
            };

            let mut stream = goat2_mesh::pen::connect(&self.node)
                .await
                .map_err(|err| err.to_string())?;
            stream
                .write_all(b"{\"op\":\"status\"}\n")
                .await
                .map_err(|err| format!("control socket probe write failed: {err}"))?;
            stream
                .flush()
                .await
                .map_err(|err| format!("control socket probe flush failed: {err}"))?;

            let mut reader = BufReader::new(stream).take(64 * 1024);
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .await
                .map_err(|err| format!("control socket probe read failed: {err}"))?;
            if n == 0 {
                return Err("control socket closed before status reply".to_owned());
            }
            let value: serde_json::Value = serde_json::from_str(line.trim())
                .map_err(|err| format!("control socket status reply invalid JSON: {err}"))?;
            let obj = value
                .as_object()
                .ok_or_else(|| "control socket status reply is not a JSON object".to_owned())?;
            for key in ["err", "error"] {
                if let Some(msg) = obj.get(key).and_then(serde_json::Value::as_str)
                    && !msg.trim().is_empty()
                {
                    return Err(format!("control socket status error: {msg}"));
                }
            }
            let version = obj
                .get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            let pid = obj
                .get("pid")
                .and_then(serde_json::Value::as_u64)
                .and_then(|p| u32::try_from(p).ok());
            let features = obj
                .get("features")
                .and_then(|f| serde_json::from_value::<Vec<String>>(f.clone()).ok());
            Ok(ExternalPenStatus {
                version,
                pid,
                features,
            })
        };

        match tokio::time::timeout(self.timeout, probe_fut).await {
            Ok(res) => res,
            Err(_) => Err("control socket probe timed out".to_owned()),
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
