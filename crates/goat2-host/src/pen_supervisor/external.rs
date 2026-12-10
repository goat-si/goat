//! Probe, stop marker and external service helpers of the supervisor loop: catching up an installed
//! service node to the bundled `goat2-pen`, and stopping an unmanaged node.

use super::*;

pub(super) async fn run_probe(probe: &dyn HealthProbe, timeout: Duration) -> Result<(), String> {
    match tokio::time::timeout(timeout.max(Duration::from_millis(5)), probe.check()).await {
        Ok(res) => res,
        Err(_) => Err("health probe timed out".to_owned()),
    }
}

pub(super) fn stop_marker_present(pen_home: &Path) -> bool {
    pen_home.join("down").exists() || pen_home.join("left").exists()
}

pub(super) fn external_service_installed(config: &SupervisorConfig) -> bool {
    config.external_service_managed || service_file(config).is_some()
}

/// The launchd job or systemd unit goat2-pen up installed for this node: only for the channel's default folder
/// (~/.goat2/pen, ~/.goat2-dev/pen), the only one Pen gives a service.
pub(super) fn service_file(
    config: &SupervisorConfig,
) -> Option<(PathBuf, goat2_host_mesh::pen_node::ServiceFile)> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let product = match config.channel {
        PenChannel::Release => ".goat2",
        PenChannel::Dev => ".goat2-dev",
    };
    if config.pen_home != home.join(product).join("pen") {
        return None;
    }
    let file = goat2_host_mesh::pen_node::service_file(config.channel, &home)?;
    Some((home, file))
}

/// Brings a running node that is behind the bundled goat2-pen onto it, at most once per supervisor, and reports the
/// node's state. A service-managed node gets its definition pointed at the bundled goat2-pen and restarted; another
/// node is stopped so the supervisor starts the bundled one. True when the node was stopped or restarted.
pub(super) async fn catch_up_node(
    config: &SupervisorConfig,
    probe: &dyn HealthProbe,
    ext: &ExternalPenStatus,
    bundled: Option<&str>,
    tried: &mut bool,
) -> bool {
    use goat2_host_mesh::pen_node::{self, Stale};
    let report = |problem| {
        if let Some(r) = &config.node_report {
            (r.0)(problem);
        }
    };
    let stale = pen_node::staleness(ext.version.as_deref(), ext.features.as_deref(), bundled);
    let (Some(stale), Some(bundled)) = (stale, bundled) else {
        report(None);
        return false;
    };
    let problem = |action: String| crate::diagnostics::PenNodeProblem {
        kind: match stale {
            Stale::Older => "older",
            Stale::NoServiceDial => "no_service_dial",
        }
        .into(),
        running_version: ext.version.clone(),
        bundled_version: bundled.strip_prefix("pen ").unwrap_or(bundled).to_owned(),
        action,
    };
    let service = service_file(config);
    let left = if *tried {
        Some("left alone: still behind after one restart by this host")
    } else if cfg!(windows) || (config.external_service_managed && service.is_none()) {
        Some("left alone: restart it with goat2-pen down, then goat2-pen up")
    } else {
        None
    };
    if let Some(left) = left {
        report(Some(problem(left.into())));
        return false;
    }
    *tried = true;
    report(Some(problem(
        "restarting it onto the bundled goat2-pen".into(),
    )));
    let done = match service {
        Some((home, file)) => {
            let commands = pen_node::SystemCommands;
            let ready = ProbeReady {
                probe,
                timeout: config.health_probe_timeout,
                old_pid: ext.pid,
            };
            pen_node::refresh_service(&file, &config.binary, &home, &commands, &ready)
                .await
                .map(|r| format!("{r:?}"))
        }
        None => stop_unmanaged(config, probe, ext.pid).await,
    };
    match done {
        Ok(done) => {
            tracing::info!(target: "goat2_host::pen_supervisor", running = ?ext.version, bundled, %done, "restarted the Pen node onto the bundled goat2-pen");
            true
        }
        Err(err) => {
            report(Some(problem(format!("restart failed: {err}"))));
            false
        }
    }
}

/// A restarted service node is up once a node other than the old pid answers status, within 20 s.
pub(super) struct ProbeReady<'a> {
    probe: &'a dyn HealthProbe,
    timeout: Duration,
    old_pid: Option<u32>,
}

impl goat2_host_mesh::pen_node::NodeReady for ProbeReady<'_> {
    fn wait_ready<'b>(&'b self) -> BoxFuture<'b, bool> {
        Box::pin(async move {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                let status = tokio::time::timeout(self.timeout, self.probe.status()).await;
                if let Ok(Ok(s)) = status
                    && (s.pid.is_none() || s.pid != self.old_pid)
                {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            false
        })
    }
}

/// Stops a node no service manager runs, so the supervisor starts the bundled goat2-pen; an error when it still
/// answers after the graceful stop time.
pub(super) async fn stop_unmanaged(
    config: &SupervisorConfig,
    probe: &dyn HealthProbe,
    pid: Option<u32>,
) -> Result<String, String> {
    probe.stop_external(pid).await?;
    let deadline = Instant::now() + config.graceful_stop_timeout;
    while run_probe(probe, config.health_probe_timeout).await.is_ok() {
        if Instant::now() >= deadline {
            return Err("the node still answers after it was asked to stop".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok("stopped it".into())
}

pub(super) async fn resolve_bundled_version(config: &SupervisorConfig) -> Option<String> {
    if let Some(ref v) = config.bundled_version {
        return Some(v.clone());
    }
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = tokio::process::Command::new(&config.binary);
    cmd.no_console_window();
    cmd.arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let out = tokio::time::timeout(Duration::from_secs(2), child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    goat2_fleet::auto_update::compare_versions(&ver, &ver).map(|_| ver)
}
