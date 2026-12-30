use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::watch;

use crate::api::WsHost;
use crate::ws::WsOptions;

use super::{
    AbortOnDrop, MeshParts, RETRY, pen_channel, pen_node, should_supervise, spawn_woken,
    wake_when_healthy,
};

/// Builds a [`crate::pen_supervisor::SupervisorConfig`] for `data_dir` when a channel-matching
/// `goat2-pen-rust` binary is available on this machine and GOAT2_MANAGED_PEN does not turn it off.
pub fn supervisor_config(data_dir: &Path) -> Option<crate::pen_supervisor::SupervisorConfig> {
    if goat2_mesh::pen::managed_pen_off() {
        return None;
    }
    let binary = crate::pen_links::pen_binary(pen_channel(data_dir))?;
    Some(crate::pen_supervisor::SupervisorConfig::for_data_dir(
        data_dir, binary,
    ))
}

/// Starts a host-managed `goat2-pen` supervisor for `data_dir` when the Pen node directory is
/// initialized for this host's channel (or not made yet, see [should_supervise]), has not left its
/// mesh or been marked down, and the binary is installed.
pub fn spawn_supervisor(data_dir: &Path) -> Option<crate::pen_supervisor::PenSupervisor> {
    should_supervise(&pen_node(data_dir))
        .then(|| supervisor_config(data_dir))
        .flatten()
        .map(crate::pen_supervisor::PenSupervisor::start)
}

/// Finds the supervisor configuration for a data folder (None: no matching `goat2-pen` here).
type SupervisorConfigFor =
    Box<dyn Fn(&Path) -> Option<crate::pen_supervisor::SupervisorConfig> + Send + Sync>;

/// How [spawn_managed] finds and starts its `goat2-pen`: production uses [supervisor_config] and
/// [crate::pen_supervisor::PenSupervisor::start]; tests inject a fake child.
pub(super) struct ManagedPen {
    pub(super) config: SupervisorConfigFor,
    pub(super) spawner: Option<Arc<dyn crate::pen_supervisor::ProcessSpawner>>,
}

impl ManagedPen {
    fn start(
        &self,
        config: crate::pen_supervisor::SupervisorConfig,
    ) -> crate::pen_supervisor::PenSupervisor {
        match &self.spawner {
            Some(spawner) => {
                crate::pen_supervisor::PenSupervisor::start_with_spawner(config, spawner.clone())
            }
            None => crate::pen_supervisor::PenSupervisor::start(config),
        }
    }
}

/// Spawns both the Pen service loop and a managed [`crate::pen_supervisor::PenSupervisor`]
/// lifecycle loop for `data_dir`.
///
/// The supervisor starts when `<data_dir>/pen` is initialized for this host's channel, or on a
/// fresh install where no node exists yet (after connections on this network were stored off, so
/// the first Pen never listens on the LAN), and never when the node left its mesh, was marked down
/// or belongs to another channel ([should_supervise]). It checks periodically so a node that leaves
/// or is marked down stops cleanly. Host shutdown signals the returned task
/// ([goat2_host_core::core::PenServiceTask]): it stops the supervisor (SIGTERM, its grace, reaped)
/// and the service, then ends; an abort still tears both down, without waiting for goat2-pen.
pub fn spawn_managed(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> goat2_host_core::core::PenServiceTask {
    let (stop, stopping) = watch::channel(false);
    let pen = ManagedPen {
        config: Box::new(supervisor_config),
        spawner: None,
    };
    let task = spawn_managed_until(host, data_dir, options, mesh, pen, stopping);
    goat2_host_core::core::PenServiceTask::new(task, stop)
}

#[cfg(test)]
pub(super) fn spawn_managed_with(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
    pen: ManagedPen,
) -> tokio::task::JoinHandle<()> {
    // Never signalled: the task runs until it is aborted.
    spawn_managed_until(host, data_dir, options, mesh, pen, watch::channel(false).1)
}

pub(in crate::pen_service) fn spawn_managed_until(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
    pen: ManagedPen,
    mut stopping: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let lan = mesh.lan.clone();
        let node = pen_node(&data_dir);
        let report =
            goat2_host_mesh::pen_node::problem_report(node.channel, mesh.diagnostics.as_ref());
        let wake = Arc::new(tokio::sync::Notify::new());
        // A Pen session that registers or ends makes the supervisor probe at once (Perf-R7 idle cadence).
        let pen_seen = Arc::new(tokio::sync::Notify::new());
        let _service = AbortOnDrop(spawn_woken(
            host.clone(),
            data_dir.clone(),
            options.clone(),
            mesh.clone(),
            Some(wake.clone()),
            Some(pen_seen.clone()),
        ));
        if goat2_mesh::pen::managed_pen_off() {
            tracing::info!("GOAT2_MANAGED_PEN is off: this host starts no goat2-pen-rust");
        }
        // A fresh install (no Pen node yet) has nothing to migrate: its setting is stored off before any Pen starts
        // (docs/design/pen-lan-off.md, slice 2b review r2).
        let fresh = node.check_channel().is_err();
        if let Some(lan) = &lan {
            lan.settle_fresh_install(!fresh);
        }
        let mut supervisor: Option<crate::pen_supervisor::PenSupervisor> = None;
        let mut _ready = None;
        loop {
            if !should_supervise(&node) {
                _ready = None;
                if let Some(sup) = supervisor.take() {
                    tracing::info!(dir = %node.dir.display(), channel = ?node.channel, "stopping managed goat2-pen supervisor");
                    sup.stop().await;
                }
            } else if supervisor.is_none()
                && fresh_install_settled(lan.as_ref(), fresh)
                && let Some(mut config) = (pen.config)(&data_dir)
            {
                config.spawn_env = lan_spawn_env(lan.clone(), node.channel);
                config.report = report.clone();
                tracing::info!(dir = %node.dir.display(), channel = ?node.channel, "starting managed goat2-pen supervisor");
                let sup = pen.start(config);
                _ready = Some(AbortOnDrop(tokio::spawn(wake_when_healthy(
                    sup.subscribe(),
                    wake.clone(),
                ))));
                supervisor = Some(sup);
            }
            tokio::select! {
                () = tokio::time::sleep(RETRY) => {}
                () = pen_seen.notified() => if let Some(sup) = &supervisor { sup.probe_now(); },
                () = stop_requested(&mut stopping) => {
                    if let Some(sup) = supervisor.take() {
                        tracing::info!(dir = %node.dir.display(), "stopping managed goat2-pen: host shutdown");
                        sup.stop().await;
                    }
                    return;
                }
            }
        }
    })
}

/// Resolves once `stopping` turns true; never when its sender is gone without that.
async fn stop_requested(stopping: &mut watch::Receiver<bool>) {
    if stopping.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// A host run that found no node starts its first Pen only once connections on this network are stored (off), trying
/// to store it again each time: a Pen started while the setting is undecided would listen, now or after a restart that
/// no longer looks fresh. True when that is settled or this is no fresh install.
pub(super) fn fresh_install_settled(lan: Option<&crate::pen_lan::LanParts>, fresh: bool) -> bool {
    match lan {
        Some(lan) if fresh => {
            lan.settle_fresh_install(false);
            lan.settings.get().direct_mode_setting().is_some()
        }
        _ => true,
    }
}

/// GOAT2_PEN_DIRECT for a Pen the host starts: nothing while the switch is not live (lan None), so Pen gets it as the
/// host inherited it (slice 2a review r1 P1); when live, read at every spawn, so a restart follows the setting.
pub(super) fn lan_spawn_env(
    lan: Option<crate::pen_lan::LanParts>,
    channel: goat2_mesh::pen::PenChannel,
) -> Option<crate::pen_supervisor::SpawnEnv> {
    let lan = lan?;
    Some(crate::pen_supervisor::SpawnEnv(Arc::new(move || {
        vec![lan.spawn_env(channel)]
    })))
}
