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
    let home = default_home(config, std::env::var_os("HOME").map(PathBuf::from))?;
    let file = goat2_host_mesh::pen_node::service_file(config.channel, &home)?;
    Some((home, file))
}

/// home when the node lives in this channel's default folder under it (~/.goat2/pen, ~/.goat2-dev/pen), the only one
/// Pen gives a service.
fn default_home(config: &SupervisorConfig, home: Option<PathBuf>) -> Option<PathBuf> {
    let home = home?;
    let product = match config.channel {
        PenChannel::Release => ".goat2",
        PenChannel::Dev => ".goat2-dev",
    };
    (config.pen_home == home.join(product).join("pen")).then_some(home)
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
            let adapter = Adapter(probe);
            let (timeout, old_pid) = (config.health_probe_timeout, ext.pid);
            let ready = pen_node::ProbeReady {
                probe: &adapter,
                timeout,
                old_pid,
            };
            pen_node::refresh_service(&file, &config.binary, &home, &commands, &ready)
                .await
                .map(|r| format!("{r:?}"))
        }
        None => {
            pen_node::stop_unmanaged(
                &Adapter(probe),
                ext.pid,
                config.health_probe_timeout,
                config.graceful_stop_timeout,
            )
            .await
        }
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

/// The supervisor's probe as goat2-host-mesh's switch and catch-up helpers ask it.
pub(super) struct Adapter<'a>(pub(super) &'a dyn HealthProbe);

impl goat2_host_mesh::pen_node::SwitchProbe for Adapter<'_> {
    fn identify(&self) -> BoxFuture<'_, NodeAnswer> {
        self.0.identify()
    }
    fn yield_rust(&self) -> BoxFuture<'_, Result<(), String>> {
        self.0.yield_rust()
    }
    fn stop_external(&self, pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
        self.0.stop_external(pid)
    }
}

pub(super) async fn resolve_bundled_version(config: &SupervisorConfig) -> Option<String> {
    match &config.bundled_version {
        Some(v) => Some(v.clone()),
        None => goat2_host_mesh::pen_node::bundled_version(&config.binary).await,
    }
}

/// GOAT_PEN_IMPL's switch step for what answered (goat2_host_mesh::pen_node::switch_step).
pub(super) async fn switch_step(
    c: &SupervisorConfig,
    probe: &dyn HealthProbe,
    answer: NodeAnswer,
    bundled: Option<&str>,
) -> SwitchStep {
    let report = |p| c.impl_report.as_ref().map_or((), |r| (r.0)(p));
    let cx = goat2_host_mesh::pen_node::SwitchContext {
        implementation: c.pen_impl,
        pen_home: &c.pen_home,
        probe_timeout: c.health_probe_timeout,
        graceful: c.graceful_stop_timeout,
        bundled,
        report: &report,
    };
    let go_service = async { external_service_installed(c) || windows_task(c).await };
    goat2_host_mesh::pen_node::switch_step(
        &cx,
        &Adapter(probe),
        answer,
        stop_marker_present(&c.pen_home),
        go_service,
    )
    .await
}

/// The Go node's Windows logon task for this channel's default folder (rust row 6; never asked on the default path).
async fn windows_task(c: &SupervisorConfig) -> bool {
    use goat2_host_mesh::pen_node as pn;
    let home = default_home(c, goat2_engine_api::home::host_home());
    let (true, Some(_)) = (cfg!(windows), home) else {
        return false;
    };
    let Some(account) = pn::windows_account(&pn::SystemCommands).await else {
        return false;
    };
    pn::windows_task_installed(c.channel, &account, &pn::SystemCommands).await
}
