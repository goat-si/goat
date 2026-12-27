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
) -> Option<(PathBuf, crate::pen_node::ServiceFile)> {
    let home = crate::pen_node::default_home(
        config.channel,
        &config.pen_home,
        std::env::var_os("HOME").map(PathBuf::from),
    )?;
    let file = crate::pen_node::service_file(config.channel, &home)?;
    Some((home, file))
}

/// The supervisor's probe as goat2-host-mesh's switch and catch-up helpers ask it.
pub(super) struct Adapter<'a>(pub(super) &'a dyn HealthProbe);

impl crate::pen_node::SwitchProbe for Adapter<'_> {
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
        None => crate::pen_node::bundled_version(&config.binary).await,
    }
}

/// The switch step for what answered ([crate::pen_node::switch_step]). `overdue`: the host waited long enough for the
/// installed service.
pub(super) async fn switch_step(
    c: &SupervisorConfig,
    probe: &dyn HealthProbe,
    answer: NodeAnswer,
    bundled: Option<&str>,
    overdue: bool,
) -> SwitchStep {
    let report = |p| c.report(p);
    let cx = crate::pen_node::SwitchContext {
        channel: c.channel,
        pen_home: &c.pen_home,
        probe_timeout: c.health_probe_timeout,
        graceful: c.graceful_stop_timeout,
        bundled,
        report: &report,
        binary: &c.binary,
        commands: &crate::pen_node::SystemCommands,
        overdue,
    };
    // the launchd job, systemd unit or Windows logon task of this node, and whether it still starts Go
    let installed = crate::pen_node::installed_service(
        c.channel,
        &c.pen_home,
        c.external_service_managed,
        goat2_engine_api::home::host_home(),
        &crate::pen_node::SystemCommands,
    );
    crate::pen_node::switch_step(
        &cx,
        &Adapter(probe),
        answer,
        stop_marker_present(&c.pen_home),
        installed,
    )
    .await
}
