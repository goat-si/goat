//! Wires automatic updates (S2 runtimes, S3 this machine's GOAT 2 server) to this host: its busy
//! threads, its settings, its Home's published switches over Pen, and a detached self-update
//! when it runs as the background service. The policy lives in [goat2_fleet::auto_update], the
//! round in [crate::service::auto_update]; only production hosts start the loop
//! (`goat2_host::server::start_with_keep_awake`), so tests never update a real runtime.

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use goat2_fleet::auto_update::Switches;

use crate::core::{Host, Inner};
use crate::service::auto_update::{AutoUpdateHost, AutoUpdateRunner};

/// How long a live host-status read over Pen may take before the machine counts as unknown.
const LIVE_STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

struct HostAdapter {
    inner: Weak<Inner>,
    data_dir: PathBuf,
    service: bool,
}

impl HostAdapter {
    fn host(&self) -> Option<Host> {
        self.inner.upgrade().map(|inner| Host { inner })
    }
}

impl HostAdapter {
    /// This fleet machine's host status read now over Pen (bounded), never a stale cached one.
    async fn live_status(&self, target_id: &str) -> Option<crate::ws::peer::PeerHostStatus> {
        let host = self.host()?;
        let links = host.inner.mesh.pen_links()?;
        match tokio::time::timeout(LIVE_STATUS_TIMEOUT, links.fetch_host_status(target_id)).await {
            Ok(Ok((_, status))) => Some(status),
            _ => None,
        }
    }
}

#[async_trait::async_trait]
impl AutoUpdateHost for HostAdapter {
    fn busy_threads(&self) -> Option<u32> {
        self.host()
            .map(|host| u32::try_from(host.busy_threads()).unwrap_or(u32::MAX))
    }

    fn switches(&self) -> Switches {
        let settings = self
            .host()
            .map(|host| host.inner.settings.get())
            .unwrap_or_default();
        Switches {
            runtimes: settings.automatic_runtime_updates,
            servers: settings.automatic_server_updates,
        }
    }

    async fn home_switches(&self, home_target_id: &str) -> Option<Switches> {
        let state = self.live_status(home_target_id).await?.auto_update?;
        Some(Switches {
            runtimes: state.runtimes,
            servers: state.servers,
        })
    }

    fn replaces_own_server(&self) -> bool {
        self.service
    }

    fn start_server_replacement(
        &self,
        version: &str,
        stop_work_until: Option<u64>,
    ) -> Result<crate::service::auto_update::UpdaterWatch, String> {
        let exe = std::env::current_exe().map_err(|e| format!("cannot find this binary: {e}"))?;
        let log = self.data_dir.join("auto-update.log");
        let deadline = crate::service::auto_update::UPDATER_DEADLINE;
        let not_after_ms = self
            .now_ms()
            .saturating_add(u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX))
            .min(stop_work_until.unwrap_or(u64::MAX));
        crate::service::auto_update::start_detached_server_update(
            &exe,
            &self.data_dir,
            version,
            &log,
            not_after_ms,
            stop_work_until.is_some(),
        )
    }

    fn update_window_end(&self) -> Option<u64> {
        let window = self.host()?.inner.settings.get().automatic_update_window;
        crate::service::auto_update::window_end(window, self.now_ms())
    }

    fn hold_new_work_now(&self) -> Option<Box<dyn Send + Sync>> {
        Some(hold_new_work_now(&self.host()?))
    }

    fn hold_new_work(&self) -> Option<Box<dyn Send + Sync>> {
        hold_new_work(&self.host()?)
    }

    async fn machine_busy(&self, target_id: &str) -> Option<u32> {
        let status = self.live_status(target_id).await?;
        let threads = status
            .threads
            .running
            .saturating_add(status.threads.subagents_running);
        let admitted = status
            .admission
            .as_ref()
            .map(|a| a.running)
            .or_else(|| status.work.as_ref().map(|w| w.running))?;
        Some(threads.max(admitted))
    }

    fn providers(&self) -> Option<Vec<crate::service::runtime_providers::ProviderUse>> {
        let list = self.host()?.inner.providers.current()?;
        Some(list.iter().map(Into::into).collect())
    }

    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    fn stopping(&self) -> bool {
        // A host already gone counts as stopping: nothing may reopen its admission.
        self.host().is_none_or(|host| host.is_shutting_down())
    }
}

/// Closes admission of new runs on this host and answers the hold only when no thread works under it (automatic
/// updates, and the fenced OpenCodex Child sync, P1-03.1). Dropping the hold reopens admission.
pub(crate) fn hold_new_work(host: &Host) -> Option<Box<dyn Send + Sync>> {
    let hold = host.inner.sched.hold_new_runs();
    // Under the hold no new run starts; anything admitted before it still counts: a run, a thread
    // with work, and an engine start admitted but not settled yet (#4768).
    let idle = work_in_flight(host) == 0;
    idle.then(|| Box::new(hold) as Box<dyn Send + Sync>)
}

/// Work this host runs now: threads with work, admitted runs and engine starts not settled yet.
/// Read under an admission hold, it can only fall.
pub(crate) fn work_in_flight(host: &Host) -> usize {
    host.busy_threads()
        .max(host.inner.sched.running())
        .saturating_add(host.admitted_starts())
}

/// Closes admission of new runs on this host for as long as the result lives, whatever runs now: a
/// person's forced update (#4750) interrupts running work, but no new run may start under it (#4768).
pub(crate) fn hold_new_work_now(host: &Host) -> Box<dyn Send + Sync> {
    Box::new(host.inner.sched.hold_new_runs())
}

/// The Update dialog's applies wait for idle machines like automatic updates (#4750), with the same hold and reads.
#[async_trait::async_trait]
impl crate::service::fleet_updater::ActivityReader for HostAdapter {
    fn hold_local(&self) -> Option<Box<dyn Send + Sync>> {
        hold_new_work(&self.host()?)
    }
    fn hold_local_now(&self) -> Option<Box<dyn Send + Sync>> {
        Some(hold_new_work_now(&self.host()?))
    }
    fn local_busy(&self) -> Option<u32> {
        AutoUpdateHost::busy_threads(self)
    }
    async fn machine_busy(&self, target_id: &str) -> Option<u32> {
        AutoUpdateHost::machine_busy(self, target_id).await
    }
}

pub(crate) fn fleet_activity(
    host: &Host,
) -> Arc<dyn crate::service::fleet_updater::ActivityReader> {
    let (inner, data_dir) = (
        Arc::downgrade(&host.inner),
        host.inner.opts.data_dir.clone(),
    );
    Arc::new(HostAdapter {
        inner,
        data_dir,
        service: false,
    })
}

/// Creates this host's runner (once) and returns it; `service` is true when the host runs as
/// the background service and may replace its own server.
pub fn runner(host: &Host, service: bool) -> Arc<AutoUpdateRunner> {
    Arc::clone(host.inner.auto_update.get_or_init(|| {
        let data_dir = host.inner.opts.data_dir.clone();
        let adapter = HostAdapter {
            inner: Arc::downgrade(&host.inner),
            data_dir: data_dir.clone(),
            service,
        };
        Arc::new(AutoUpdateRunner::new(
            host.fleet_updater(),
            Arc::new(adapter),
            Some(data_dir.join("auto-update.json")),
        ))
    }))
}

/// Starts this host's automatic-update loop (production hosts only, from
/// [Host::start_background]); [Host::shutdown] aborts it.
pub fn start(host: &Host, service: bool) {
    let runner = runner(host, service);
    let (keep_running, stop) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move {
        let _keep_running = keep_running;
        runner.run(stop).await;
    });
    if let Some(old) = host
        .inner
        .auto_update_task
        .lock()
        .expect("auto_update")
        .replace(task)
    {
        old.abort();
    }
}

/// Each checked machine's automatic-update state: this machine's from its runner, the others'
/// from the host status they last published over Pen.
pub fn fleet_states(
    host: &Host,
    check: &goat2_contracts::FleetUpdateCheckResult,
) -> Vec<goat2_contracts::FleetMachineAutoUpdate> {
    let mut out = Vec::new();
    if let Some(state) = host
        .inner
        .auto_update
        .get()
        .and_then(|runner| runner.state())
    {
        out.push(goat2_contracts::FleetMachineAutoUpdate {
            host: "local".to_owned(),
            state,
        });
    }
    let links = host.inner.mesh.pen_links();
    let Some(links) = links else {
        return out;
    };
    let mut seen = std::collections::BTreeSet::new();
    let rows = check
        .runtimes
        .iter()
        .map(|r| {
            (
                r.host.as_str(),
                r.id.strip_suffix(&format!(":{}", r.runtime)),
            )
        })
        .chain(check.app_and_servers.iter().map(|s| {
            (
                s.host.as_str(),
                s.id.strip_suffix(":server")
                    .or_else(|| s.id.strip_suffix(":desktop")),
            )
        }));
    for (row_host, target_id) in rows {
        let Some(target_id) = target_id else { continue };
        if row_host == "local" || !seen.insert(row_host.to_owned()) {
            continue;
        }
        if let Some(state) = links
            .cached_host_status(target_id)
            .and_then(|status| status.auto_update)
        {
            out.push(goat2_contracts::FleetMachineAutoUpdate {
                host: row_host.to_owned(),
                state,
            });
        }
    }
    out
}
