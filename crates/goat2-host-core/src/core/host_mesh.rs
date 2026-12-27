//! Pen links, remote card links, remote dispatch, the control plane, fleet counters and live
//! heads, SSH, identity and tailnet probes, code joins, phones and the LAN switch, held once as
//! `Inner.mesh` (PART_HOT W4 A6).

use super::*;
use goat2_host_kit::keep_awake::ActivityLeaseRegistry;

/// The member links slot of the current Pen service run, shared with the Pen service, the peer
/// dialer, the search client and fleet observers.
pub(crate) type PenLinksSlot = Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>;

/// Mesh state, held once as `Inner.mesh` (PART_HOT W4 A6). The fields and their four locks
/// (`fleet_work`, `live_heads`, `pen_links`, `ssh_transport`) are private to this module; the
/// rest of the crate goes through the accessors. The `pen_links` slot itself is shared with the
/// Pen service that fills it ([Self::pen_links_slot]).
/// This machine's identity slot: seeded synchronously on `Host::open` from `environment-id` + fast
/// OS hostname so Pen phone/peer streams never 503 during the 5s friendly-label (`scutil`/`hostnamectl`)
/// probe, then enriched asynchronously with the friendly label unless pinned by a test (`set_machine`).
struct MachineSlot {
    value: Option<Result<goat2_contracts::MachineRef, String>>,
    pinned: bool,
}

fn fast_machine_label() -> String {
    goat2_fleet::probe::hostname()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "GOAT environment".to_owned())
}

fn seed_machine(device_id: std::io::Result<String>) -> Result<goat2_contracts::MachineRef, String> {
    match device_id {
        Ok(id) => goat2_fleet::machine_ref(&id, &fast_machine_label()).ok_or_else(|| {
            "this machine's device id (environment-id in the data folder) is not a valid machine id"
                .to_owned()
        }),
        Err(error) => Err(format!("this machine's device id cannot be read: {error}")),
    }
}

pub struct MeshState {
    /// This machine's work counters for the fleet feed (lane C's FleetMachineWork, R-C3): kept from card changes,
    /// one thread at a time. None until seeded from the stored cards (the feed then sends no counts).
    fleet_work: Mutex<Option<goat2_fleet::work::WorkCounter>>,
    /// This machine's live heads (Plane ①, FLEET-WIRE-2): its running and needs-you threads as compact heads, kept by
    /// the same card task as [Self::fleet_work] and announced on `/mesh/host_status`. None until seeded.
    live_heads: Mutex<Option<goat2_mesh::live_heads::LiveHeadTracker>>,
    /// This machine for the fleet feed and Pen routers: its MachineRef, or why the feed is off (device id unreadable).
    machine: std::sync::RwLock<MachineSlot>,
    /// The machine name the person chose in Pen, shown on this machine's fleet rows (#5795).
    machine_name: crate::identity::ChosenMachineName,
    /// Remote machines' card links (R-D); unset = this host holds no remote cards.
    remote_links: OnceLock<Arc<crate::remote_links::RemoteLinks>>,
    /// This host's Pen service goat2 (R-D S14): stopped on shutdown.
    pen_service: OnceLock<PenServiceTask>,
    /// This host's embedded Raft control plane (`goat2-control`): stopped on shutdown.
    control_plane: OnceLock<Arc<crate::control_plane::ControlPlaneHandle>>,
    /// The test-only overflow trigger (set only under the mesh test switch).
    overflow_trigger: OnceLock<Arc<crate::ws::OverflowTrigger>>,
    /// The current Pen service run's member links (R-D S16): set while a run is in a mesh.
    pen_links: PenLinksSlot,
    /// Active UI/phone `subscribe_fleet*` observer count for Client-Gated Star.
    fleet_observers: Arc<std::sync::atomic::AtomicUsize>,
    /// Remote thread dispatch over Pen 2 (`/mesh/rpc`), scope bindings, and origin report routing.
    remote_dispatch: Arc<crate::mcp::remote_dispatch::RemoteDispatchService>,
    /// Pluggable SSH transport for `ssh_host_prepare` / `ssh.host_prepare`.
    ssh_transport: Mutex<Arc<dyn crate::ssh::host_prepare::SshTransport>>,
    /// Add a machine over SSH (\`ssh_hosts_list\`, \`ssh_connect\`, \`ssh_forget\`): made on first use; holds the
    /// pending host-key reviews.
    ssh_connector: OnceLock<Arc<crate::ssh::connect::SshConnector>>,
    /// Tailscale and OS reads behind `identity_read` (tests install fakes; first call wins).
    identity_probes: OnceLock<Arc<dyn crate::identity::IdentityProbes>>,
    /// Whether GOAT 2 answers at a tailnet address, behind `tailnet_peers_list` (tests install fakes; first call wins).
    goat_probe: OnceLock<Arc<dyn crate::tailnet::GoatProbe>>,
    /// Code joins on both sides (code_join_start / finish / answer, host_status.codeJoins).
    code_joins: Arc<crate::code_join::CodeJoins>,
    /// This machine's paired phones (R-D phones slice 3b): set by the server from the data folder.
    phones: OnceLock<Arc<crate::phones::Phones>>,
    /// Identity alerts (refused mesh hellos), host memory only (R-D S16).
    identity_alerts: Arc<crate::pen_links::IdentityAlerts>,
    /// Connections on this network (docs/design/pen-lan-off.md): the Pen service applies it, host_status shows it.
    lan: Arc<goat2_host_kit::lan_switch::LanSwitch>,
    activity_leases: Arc<ActivityLeaseRegistry>,
}

impl MeshState {
    /// Built where `Host::open` built these fields, with the same expressions in the same order:
    /// `pen_links` is the slot whose clone `Host::open` already gave the fleet updater.
    pub(super) fn new(
        data_dir: &std::path::Path,
        pen_links: PenLinksSlot,
        device_id: std::io::Result<String>,
    ) -> Self {
        Self {
            fleet_work: Mutex::new(None),
            live_heads: Mutex::new(None),
            remote_links: OnceLock::new(),
            pen_service: OnceLock::new(),
            control_plane: OnceLock::new(),
            overflow_trigger: OnceLock::new(),
            pen_links: pen_links.clone(),
            fleet_observers: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            remote_dispatch: crate::mcp::remote_dispatch::RemoteDispatchService::open(
                Some(data_dir),
                Some(Arc::new(crate::mcp::remote_dispatch::PenPeerDialer::new(
                    pen_links,
                ))),
            ),
            ssh_transport: Mutex::new(Arc::new(
                crate::ssh::host_prepare::ProcessSshTransport::default(),
            )),
            ssh_connector: OnceLock::new(),
            identity_probes: OnceLock::new(),
            goat_probe: OnceLock::new(),
            code_joins: Arc::default(),
            phones: OnceLock::new(),
            identity_alerts: Arc::default(),
            machine: std::sync::RwLock::new(MachineSlot {
                value: Some(seed_machine(device_id)),
                pinned: false,
            }),
            machine_name: Default::default(),
            lan: Default::default(),
            activity_leases: ActivityLeaseRegistry::new(),
        }
    }

    /// Runs `f` on the fleet work counter under its lock (panics on a poisoned lock, as the
    /// callers' `.expect("fleet work")` did); the lock is released when `f` returns.
    pub(super) fn with_fleet_work<R>(
        &self,
        f: impl FnOnce(&mut Option<goat2_fleet::work::WorkCounter>) -> R,
    ) -> R {
        f(&mut self.fleet_work.lock().expect("fleet work"))
    }

    /// Runs `f` on the live heads tracker under its lock (panics on a poisoned lock, as the
    /// callers' `.expect("live heads")` did); the lock is released when `f` returns.
    pub(super) fn with_live_heads<R>(
        &self,
        f: impl FnOnce(&mut Option<goat2_mesh::live_heads::LiveHeadTracker>) -> R,
    ) -> R {
        f(&mut self.live_heads.lock().expect("live heads"))
    }

    /// This machine for the fleet feed and Pen routers, seeded synchronously on `Host::open`.
    pub(super) fn machine(&self) -> Option<Result<goat2_contracts::MachineRef, String>> {
        self.machine
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .value
            .clone()
    }

    /// Overwrites and pins this machine's identity (tests: `set_machine` / `set_machine_for_test`)
    /// so background friendly-label enrichment never clobbers a test-pinned value.
    pub(super) fn set_machine_pinned(&self, machine: goat2_contracts::MachineRef) {
        let mut slot = self.machine.write().unwrap_or_else(|p| p.into_inner());
        slot.value = Some(Ok(machine));
        slot.pinned = true;
    }

    /// Enriches the synchronously seeded machine's display name with the OS friendly label
    /// (`scutil --get ComputerName` / `hostnamectl --pretty`) unless pinned by a test. Returns
    /// `true` when the displayed name changed so fleet subscribers wake.
    pub(super) fn enrich_machine_label(&self, label: &str) -> bool {
        let mut slot = self.machine.write().unwrap_or_else(|p| p.into_inner());
        if slot.pinned {
            return false;
        }
        let Some(Ok(machine)) = slot.value.as_mut() else {
            return false;
        };
        let Some(updated) = goat2_fleet::machine_ref(&machine.node_id, label) else {
            return false;
        };
        if updated.name == machine.name {
            return false;
        }
        machine.name = updated.name;
        true
    }

    /// The machine name chosen in Pen for this machine's fleet rows.
    pub(super) fn machine_name(&self) -> &crate::identity::ChosenMachineName {
        &self.machine_name
    }

    /// Remote machines' card links, when this host holds remote cards.
    pub(crate) fn remote_links(&self) -> &OnceLock<Arc<crate::remote_links::RemoteLinks>> {
        &self.remote_links
    }

    /// This host's Pen service task.
    pub(super) fn pen_service(&self) -> &OnceLock<PenServiceTask> {
        &self.pen_service
    }

    /// This host's embedded control plane, once started.
    pub fn control_plane(&self) -> &OnceLock<Arc<crate::control_plane::ControlPlaneHandle>> {
        &self.control_plane
    }

    /// The test-only overflow trigger.
    pub(super) fn overflow_trigger(&self) -> &OnceLock<Arc<crate::ws::OverflowTrigger>> {
        &self.overflow_trigger
    }

    /// The shared slot itself, for the holders that keep it (the Pen service fills it, the peer
    /// dialer, search client and fleet observers read it later). Everything else reads the links
    /// through [Self::pen_links], [Self::pen_links_expect] or [Self::with_pen_links].
    pub(crate) fn pen_links_slot(&self) -> &PenLinksSlot {
        &self.pen_links
    }

    /// The current Pen links, if a Pen service run is in a mesh (a poisoned slot is taken over).
    pub fn pen_links(&self) -> Option<Arc<crate::pen_links::PenLinks>> {
        self.pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// The current Pen links, like [Self::pen_links], but panics on a poisoned slot, as the
    /// callers' `.expect("pen links")` did.
    pub fn pen_links_expect(&self) -> Option<Arc<crate::pen_links::PenLinks>> {
        self.pen_links.lock().expect("pen links").clone()
    }

    /// Runs `f` on the current Pen links under the slot's lock (a poisoned slot is taken over);
    /// the lock is released when `f` returns.
    pub fn with_pen_links<R>(
        &self,
        f: impl FnOnce(Option<&Arc<crate::pen_links::PenLinks>>) -> R,
    ) -> R {
        f(self
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref())
    }

    /// Active fleet observer count.
    pub(super) fn fleet_observers(&self) -> &Arc<std::sync::atomic::AtomicUsize> {
        &self.fleet_observers
    }

    /// Remote thread dispatch over Pen 2.
    pub fn remote_dispatch(&self) -> &Arc<crate::mcp::remote_dispatch::RemoteDispatchService> {
        &self.remote_dispatch
    }

    /// The SSH transport in use (a poisoned lock is taken over).
    pub(super) fn ssh_transport(&self) -> Arc<dyn crate::ssh::host_prepare::SshTransport> {
        self.ssh_transport
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Replaces the SSH transport (a poisoned lock is taken over).
    pub(super) fn set_ssh_transport(
        &self,
        transport: Arc<dyn crate::ssh::host_prepare::SshTransport>,
    ) {
        *self.ssh_transport.lock().unwrap_or_else(|p| p.into_inner()) = transport;
    }

    /// The Add a machine connector, once made.
    pub(super) fn ssh_connector(&self) -> &OnceLock<Arc<crate::ssh::connect::SshConnector>> {
        &self.ssh_connector
    }

    /// The identity probes, once installed.
    pub(super) fn identity_probes(&self) -> &OnceLock<Arc<dyn crate::identity::IdentityProbes>> {
        &self.identity_probes
    }

    /// The tailnet GOAT probe, once installed.
    pub(super) fn goat_probe(&self) -> &OnceLock<Arc<dyn crate::tailnet::GoatProbe>> {
        &self.goat_probe
    }

    /// Code joins on both sides.
    pub(super) fn code_joins(&self) -> &Arc<crate::code_join::CodeJoins> {
        &self.code_joins
    }

    /// This machine's paired phones, once set.
    pub fn phones(&self) -> &OnceLock<Arc<crate::phones::Phones>> {
        &self.phones
    }

    /// Identity alerts (refused mesh hellos).
    pub fn identity_alerts(&self) -> &Arc<crate::pen_links::IdentityAlerts> {
        &self.identity_alerts
    }

    /// The LAN switch the Pen service applies.
    pub(super) fn lan(&self) -> &Arc<goat2_host_kit::lan_switch::LanSwitch> {
        &self.lan
    }
}

impl Host {
    pub fn keep_awake_activity_leases(&self) -> Arc<ActivityLeaseRegistry> {
        Arc::clone(&self.inner.mesh.activity_leases)
    }
}

/// This host's Pen service task (goat2-host's `pen_service::spawn_managed`) and the signal that asks
/// it to end on its own: it then stops its managed `goat2-pen` (SIGTERM, the supervisor's grace,
/// reaped) before it returns (#4766: aborting it dropped the supervisor and returned at once, so the
/// process exited before `goat2-pen` had its grace).
pub struct PenServiceTask {
    task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    stop: tokio::sync::watch::Sender<bool>,
}

impl PenServiceTask {
    pub fn new(task: tokio::task::JoinHandle<()>, stop: tokio::sync::watch::Sender<bool>) -> Self {
        Self {
            task: std::sync::Mutex::new(Some(task)),
            stop,
        }
    }

    /// Asks the task to end and waits for it up to `budget`, then aborts it.
    pub(super) async fn stop(&self, budget: std::time::Duration) {
        let _ = self.stop.send(true);
        let task = self.task.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(mut task) = task
            && tokio::time::timeout(budget, &mut task).await.is_err()
        {
            tracing::warn!("the Pen service did not stop in time; aborting it");
            task.abort();
            let _ = task.await;
        }
    }
}

#[cfg(test)]
mod machine_slot_tests {
    use super::*;

    #[test]
    fn seeded_machine_can_be_enriched_until_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let mesh = MeshState::new(dir.path(), Arc::default(), Ok("dev-12345".to_owned()));
        let seeded = mesh
            .machine()
            .expect("machine seeded synchronously")
            .expect("valid id");
        assert_eq!(seeded.node_id, "dev-12345");
        assert!(!seeded.name.is_empty());

        // Background friendly label enrichment updates an unpinned machine name.
        assert!(mesh.enrich_machine_label("Studio Mac"));
        assert_eq!(mesh.machine().unwrap().unwrap().name, "Studio Mac");
        // No-op when label is unchanged.
        assert!(!mesh.enrich_machine_label("Studio Mac"));

        // Explicit test pin (`set_machine`) overrides and blocks later background enrichment.
        let pinned = goat2_contracts::MachineRef {
            node_id: "pinned-node".into(),
            name: "Pinned Host".into(),
        };
        mesh.set_machine_pinned(pinned.clone());
        assert!(!mesh.enrich_machine_label("Other Label"));
        assert_eq!(mesh.machine().unwrap().unwrap(), pinned);
    }

    #[test]
    fn invalid_device_id_seeds_error_and_ignores_enrichment() {
        let dir = tempfile::tempdir().unwrap();
        let mesh = MeshState::new(dir.path(), Arc::default(), Ok("not a valid id".to_owned()));
        let err = mesh
            .machine()
            .expect("error seeded synchronously")
            .expect_err("invalid id must be Err");
        assert!(err.contains("device id"));
        assert!(!mesh.enrich_machine_label("Studio Mac"));
    }
}
