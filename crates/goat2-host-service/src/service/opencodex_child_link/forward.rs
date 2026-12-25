//! The supervised `goat2-pen forward`: started in the exact form bound to the Home's Pen identity, ready once it
//! printed its own `forwarding 127.0.0.1:<port> -> ...` line (it writes it after it listens, before it accepts), and
//! tied to this host by `--stop-on-stdin-eof`: its stdin is a pipe only this host holds, so the host's exit or crash
//! ends it, and closing that pipe is also how it is stopped.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use goat2_engine_api::spawn_guard::{NoConsoleWindow, OwnedChild};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::ChildStdin;

/// What a forward runs: the Pen binary and node, and both ends.
#[derive(Debug, Clone)]
pub(super) struct ForwardSpec {
    pub pen: PathBuf,
    pub pen_home_env: &'static str,
    pub pen_home: PathBuf,
    pub node_id: String,
    pub noise_pub: String,
    pub tunnel_port: u16,
    pub home_listener_port: u16,
}

pub(super) struct Forward {
    child: OwnedChild,
    stdin: Option<ChildStdin>,
    pub pid: Option<u32>,
}

/// Starts the forward and waits until it listens. Every failure, and a host that starts stopping meanwhile
/// (`cancel` turns true), stops and reaps what it started.
pub(super) async fn start(
    spec: &ForwardSpec,
    config: &super::ChildLinkConfig,
    mut cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<Forward, ()> {
    let (ready_timeout, grace) = (config.ready_timeout, config.stop_grace);
    let pen = goat2_host_kit::fenced_start::unchangeable(&spec.pen)
        .await
        .map_err(|error| goat2_host_kit::fenced_start::log_refusal("pen", &error))?;
    let mut cmd = tokio::process::Command::new(pen);
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.no_console_window();
    cmd.arg("forward")
        .arg("--node")
        .arg(&spec.node_id)
        .arg("--noise")
        .arg(&spec.noise_pub)
        .arg("--stop-on-stdin-eof")
        .arg(spec.tunnel_port.to_string())
        .arg(spec.home_listener_port.to_string())
        .env(spec.pen_home_env, &spec.pen_home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = OwnedChild::spawn(&mut cmd).map_err(|_| ())?;
    let stdin = child.stdin.take();
    let pid = child.id();
    let mut forward = Forward { child, stdin, pid };
    let Some(stdout) = forward.child.stdout.take() else {
        forward.stop(grace).await;
        return Err(());
    };
    let want = format!("forwarding 127.0.0.1:{} -> ", spec.tunnel_port);
    let mut lines = BufReader::new(stdout).lines();
    let ready = tokio::time::timeout(ready_timeout, async {
        loop {
            if *cancel.borrow() {
                return false;
            }
            let line = tokio::select! {
                changed = cancel.changed() => {
                    if changed.is_err() {
                        return false;
                    }
                    continue;
                }
                line = lines.next_line() => line,
            };
            match line {
                Ok(Some(line)) if line.starts_with(&want) => return true,
                Ok(Some(_)) => {}
                // Its stdout ended: it exited (or is about to) without listening.
                Ok(None) | Err(_) => return false,
            }
        }
    })
    .await;
    if ready != Ok(true) {
        forward.stop(grace).await;
        return Err(());
    }
    // Keep reading what it writes, so a later write never meets a closed pipe.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Ok(forward)
}

impl Forward {
    /// Waits for the forward to end by itself.
    pub async fn wait(&mut self) {
        let _ = self.child.wait().await;
    }

    /// Stops it: its stdin closes (it ends on its own, exit 0); past `grace` it is killed. Reaped either way.
    pub async fn stop(mut self, grace: Duration) {
        drop(self.stdin.take());
        if tokio::time::timeout(grace, self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
        }
    }
}
