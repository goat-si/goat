//! Automatic updates with a fake fleet: idle-only, a Child after its Home and following its
//! switches, retries with backoff kept across restarts, the server last and confirmed on return,
//! and a hung update bounded by its deadline. Nothing here runs a real updater or touches a real
//! runtime: the fleet backend and the host are fakes.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use goat2_contracts::fleet_update::{FleetRuntimeUpdateEntry, FleetServerUpdateEntry};

use super::*;
use crate::service::fleet_updater::{
    ApplyStepOutcome, FleetBackend, FleetTarget, RuntimeProbeSnapshot, ServerProbeSnapshot,
};

fn target(id: &str, local: bool) -> FleetTarget {
    FleetTarget {
        id: id.to_owned(),
        host: if local {
            "local".to_owned()
        } else {
            format!("goat2-{id}")
        },
        machine_label: if local {
            "This machine".to_owned()
        } else {
            id.to_owned()
        },
        is_local: local,
        platform: "linux-x64".to_owned(),
        aliases: vec![if local {
            "local".to_owned()
        } else {
            id.to_owned()
        }],
    }
}

fn runtime(
    name: &str,
    role: Option<OpenCodexRole>,
    current: &str,
    latest: &str,
) -> RuntimeProbeSnapshot {
    RuntimeProbeSnapshot {
        runtime: name.to_owned(),
        kind: if name == "opencodex" {
            FleetRuntimeKind::Opencodex
        } else {
            FleetRuntimeKind::ProviderCli
        },
        open_codex_role: role,
        current_version: Some(current.to_owned()),
        available_version: Some(latest.to_owned()),
        selectable: current != latest,
        reason: (current == latest).then(|| "up_to_date".to_owned()),
    }
}

fn server(current: &str, latest: &str) -> ServerProbeSnapshot {
    ServerProbeSnapshot {
        kind: FleetServerKind::HostServer,
        platform: "linux-x64".to_owned(),
        current_version: Some(current.to_owned()),
        available_version: Some(latest.to_owned()),
        selectable: current != latest,
        reason: (current == latest).then(|| "up_to_date".to_owned()),
    }
}

#[derive(Default)]
struct FakeFleet {
    targets: Vec<FleetTarget>,
    runtimes: Mutex<HashMap<String, Vec<RuntimeProbeSnapshot>>>,
    servers: Mutex<HashMap<String, ServerProbeSnapshot>>,
    /// Every update the runner asked for, in order.
    applied: Mutex<Vec<String>>,
    fail: Mutex<Vec<String>>,
    hang: Mutex<Vec<String>>,
    started: tokio::sync::Notify,
    /// Runtime probes run (each reads the release feeds).
    probes: AtomicU64,
    /// Probes of this machine take this long (the check's soft budget is 15 s).
    slow_probe: Mutex<Option<Duration>>,
    /// Reads of the GOAT 2 server release feed alone.
    feed_reads: AtomicU64,
}

impl FakeFleet {
    fn set_runtimes(&self, target: &str, rows: Vec<RuntimeProbeSnapshot>) {
        self.runtimes
            .lock()
            .unwrap()
            .insert(target.to_owned(), rows);
    }
    fn applied(&self) -> Vec<String> {
        self.applied.lock().unwrap().clone()
    }
}

#[async_trait]
impl FleetBackend for FakeFleet {
    async fn discover_targets(&self, _filter: Option<&[String]>) -> Vec<FleetTarget> {
        self.targets.clone()
    }
    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        Ok(self
            .servers
            .lock()
            .unwrap()
            .get(&target.id)
            .cloned()
            .into_iter()
            .collect())
    }
    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        let slow = *self.slow_probe.lock().unwrap();
        if let Some(delay) = slow.filter(|_| target.is_local) {
            tokio::time::sleep(delay).await;
        }
        Ok(self
            .runtimes
            .lock()
            .unwrap()
            .get(&target.id)
            .cloned()
            .unwrap_or_default())
    }
    async fn apply_server_update(
        &self,
        _target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        panic!(
            "the runner replaces its own server itself, never through apply: {}",
            entry.id
        )
    }
    async fn apply_runtime_update(
        &self,
        _target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.applied.lock().unwrap().push(entry.id.clone());
        if self.hang.lock().unwrap().contains(&entry.id) {
            self.started.notify_one();
            std::future::pending::<()>().await;
        }
        if self.fail.lock().unwrap().contains(&entry.id) {
            return Err("npm ERR! network".to_owned());
        }
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: entry.current_version.clone(),
            to_version: entry.available_version.clone(),
        })
    }
    async fn sync_opencodex(
        &self,
        _target: &FleetTarget,
        _role: OpenCodexRole,
    ) -> Result<u32, String> {
        Ok(0)
    }
    async fn latest_server_release(&self) -> Option<String> {
        self.feed_reads.fetch_add(1, Ordering::SeqCst);
        self.servers
            .lock()
            .unwrap()
            .get("local")
            .and_then(|s| s.available_version.clone())
    }
}

struct FakeHost {
    busy: Mutex<Option<u32>>,
    switches: Mutex<Switches>,
    home: Mutex<Option<Switches>>,
    replaces_server: bool,
    replacements: Mutex<Vec<String>>,
    now: AtomicU64,
    /// A run slips in between the plan and the admission hold.
    run_slips_in: Mutex<bool>,
    /// Threads working on other machines, by target id.
    remote_busy: Mutex<HashMap<String, u32>>,
    holds: AtomicU64,
    /// Admission holds not yet released.
    open_holds: Arc<AtomicU64>,
    /// Ends the last detached updater this fake started.
    updater_done: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
    /// The host accepted a stop.
    stopping: Mutex<bool>,
}

struct HoldGuard(Arc<AtomicU64>);

impl Drop for HoldGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl FakeHost {
    fn new(replaces_server: bool) -> Self {
        Self {
            busy: Mutex::new(Some(0)),
            switches: Mutex::new(Switches {
                runtimes: true,
                servers: true,
            }),
            home: Mutex::new(None),
            replaces_server,
            replacements: Mutex::new(Vec::new()),
            now: AtomicU64::new(1_000_000),
            run_slips_in: Mutex::new(false),
            remote_busy: Mutex::new(HashMap::new()),
            holds: AtomicU64::new(0),
            open_holds: Arc::new(AtomicU64::new(0)),
            updater_done: Arc::new(Mutex::new(None)),
            stopping: Mutex::new(false),
        }
    }
    fn later(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

#[async_trait]
impl AutoUpdateHost for FakeHost {
    fn busy_threads(&self) -> Option<u32> {
        *self.busy.lock().unwrap()
    }
    fn switches(&self) -> Switches {
        *self.switches.lock().unwrap()
    }
    async fn home_switches(&self, home: &str) -> Option<Switches> {
        assert_eq!(
            home, "studio",
            "a Child asks its Home's own target for switches"
        );
        *self.home.lock().unwrap()
    }
    fn replaces_own_server(&self) -> bool {
        self.replaces_server
    }
    fn start_server_replacement(&self, version: &str) -> Result<UpdaterWatch, String> {
        self.replacements.lock().unwrap().push(version.to_owned());
        let (sender, done) = tokio::sync::oneshot::channel();
        *self.updater_done.lock().unwrap() = Some(sender);
        Ok(UpdaterWatch { done })
    }
    fn stopping(&self) -> bool {
        *self.stopping.lock().unwrap()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn hold_new_work(&self) -> Option<Box<dyn Send + Sync>> {
        if *self.run_slips_in.lock().unwrap() || self.busy_threads() != Some(0) {
            return None;
        }
        self.holds.fetch_add(1, Ordering::SeqCst);
        self.open_holds.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(HoldGuard(Arc::clone(&self.open_holds))))
    }
    async fn machine_busy(&self, target_id: &str) -> Option<u32> {
        self.remote_busy.lock().unwrap().get(target_id).copied()
    }
}

fn runner(fleet: &Arc<FakeFleet>, host: &Arc<FakeHost>, path: Option<PathBuf>) -> AutoUpdateRunner {
    let updater = Arc::new(FleetUpdater::new(Arc::clone(fleet) as Arc<dyn FleetBackend>));
    AutoUpdateRunner::new(updater, Arc::clone(host) as Arc<dyn AutoUpdateHost>, path)
}

/// Lets the fleet updater's 60 s probe cache expire between rounds.
async fn next_round(host: &FakeHost) {
    tokio::time::advance(Duration::from_secs(61)).await;
    host.later(61_000);
}

#[tokio::test(start_paused = true)]
async fn a_machine_with_running_work_is_updated_only_once_it_is_idle() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.172.0", "0.174.0")]);
    let host = Arc::new(FakeHost::new(false));
    *host.busy.lock().unwrap() = Some(1);
    let runner = runner(&fleet, &host, None);

    let busy = runner.run_round().await;
    assert_eq!(busy.outcome, FleetAutoUpdateOutcome::Waiting);
    assert_eq!(
        busy.detail.as_deref(),
        Some("Waiting for 1 running thread to finish")
    );
    assert!(busy.next_attempt_at.is_some());
    assert!(fleet.applied().is_empty(), "never mid-run");

    *host.busy.lock().unwrap() = None;
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Waiting
    );
    assert!(
        fleet.applied().is_empty(),
        "unknown activity counts as busy"
    );

    *host.busy.lock().unwrap() = Some(0);
    next_round(&host).await;
    let done = runner.run_round().await;
    assert_eq!(done.outcome, FleetAutoUpdateOutcome::Updated);
    assert_eq!(done.detail.as_deref(), Some("Codex 0.172.0 → 0.174.0"));
    assert_eq!(fleet.applied(), ["local:codex"]);
}

#[tokio::test(start_paused = true)]
async fn a_child_updates_opencodex_only_after_its_home_and_follows_its_home_switches() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true), target("studio", false)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![
            runtime(
                "opencodex",
                Some(OpenCodexRole::Child),
                "2.100.12",
                "2.100.14",
            ),
            runtime("agy", None, "1.5.22", "1.5.24"),
        ],
    );
    fleet.set_runtimes(
        "studio",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Home),
            "2.100.12",
            "2.100.14",
        )],
    );
    let host = Arc::new(FakeHost::new(false));
    *host.home.lock().unwrap() = Some(Switches {
        runtimes: true,
        servers: true,
    });
    let runner = runner(&fleet, &host, None);

    let first = runner.run_round().await;
    assert_eq!(
        fleet.applied(),
        ["local:agy"],
        "the Home has not moved: OpenCodex waits"
    );
    assert_eq!(first.follows_home.as_deref(), Some("studio"));

    // The Home updated itself; the Child follows on its next round.
    fleet.set_runtimes(
        "studio",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Home),
            "2.100.14",
            "2.100.14",
        )],
    );
    fleet.set_runtimes(
        "local",
        vec![
            runtime(
                "opencodex",
                Some(OpenCodexRole::Child),
                "2.100.12",
                "2.100.14",
            ),
            runtime("agy", None, "1.5.24", "1.5.24"),
        ],
    );
    next_round(&host).await;
    let second = runner.run_round().await;
    assert_eq!(second.outcome, FleetAutoUpdateOutcome::Updated);
    assert_eq!(fleet.applied(), ["local:agy", "local:opencodex"]);

    // The Home turned runtime updates off: its Child stops too, whatever its own switch says.
    *host.home.lock().unwrap() = Some(Switches {
        runtimes: false,
        servers: true,
    });
    fleet.set_runtimes(
        "local",
        vec![
            runtime(
                "opencodex",
                Some(OpenCodexRole::Child),
                "2.100.14",
                "2.100.14",
            ),
            runtime("codex", None, "0.172.0", "0.174.0"),
        ],
    );
    next_round(&host).await;
    let off = runner.run_round().await;
    assert_eq!(off.outcome, FleetAutoUpdateOutcome::Off);
    assert_eq!(
        off.detail.as_deref(),
        Some("Automatic runtime updates are off (following studio)")
    );
    assert!(!off.runtimes && off.servers);
    assert_eq!(fleet.applied().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_failed_update_backs_off_and_its_record_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto-update.json");
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.172.0", "0.174.0")]);
    fleet.fail.lock().unwrap().push("local:codex".to_owned());
    let host = Arc::new(FakeHost::new(false));

    let first = runner(&fleet, &host, Some(path.clone()));
    let failed = first.run_round().await;
    assert_eq!(failed.outcome, FleetAutoUpdateOutcome::Failed);
    assert!(
        failed.detail.as_deref().unwrap().starts_with("Codex: "),
        "{failed:?}"
    );
    assert!(failed.next_attempt_at.is_some());
    drop(first);

    // A restarted host reads the record: still backing off, and it says why.
    let second = runner(&fleet, &host, Some(path.clone()));
    assert_eq!(
        second.state().map(|s| s.outcome),
        Some(FleetAutoUpdateOutcome::Failed)
    );
    next_round(&host).await;
    let waiting = second.run_round().await;
    assert_eq!(waiting.outcome, FleetAutoUpdateOutcome::Waiting);
    assert!(
        waiting
            .detail
            .as_deref()
            .unwrap()
            .starts_with("Retrying after a failure: Codex: ")
    );
    assert_eq!(fleet.applied().len(), 1);

    // After the backoff it tries again, and a success clears the failure.
    fleet.fail.lock().unwrap().clear();
    tokio::time::advance(Duration::from_secs(600)).await;
    host.later(policy::backoff_ms(1));
    let done = second.run_round().await;
    assert_eq!(done.outcome, FleetAutoUpdateOutcome::Updated);
    assert_eq!(fleet.applied().len(), 2);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["failures"], serde_json::json!({}));
}

#[tokio::test(start_paused = true)]
async fn the_server_is_replaced_last_only_when_idle_and_confirmed_when_it_comes_back() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.172.0", "0.174.0")]);
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));

    // A desktop app's host never replaces its own server.
    let app = Arc::new(FakeHost::new(false));
    runner(&fleet, &app, None).run_round().await;
    assert!(app.replacements.lock().unwrap().is_empty());

    let service = Arc::new(FakeHost::new(true));
    let runner = runner(&fleet, &service, None);
    next_round(&service).await;
    let started = runner.run_round().await;
    assert_eq!(started.outcome, FleetAutoUpdateOutcome::Updating);
    assert_eq!(
        started.detail.as_deref(),
        Some("Codex 0.172.0 → 0.174.0, GOAT 2 server 0.4.0 → 0.5.0")
    );
    assert_eq!(*service.replacements.lock().unwrap(), ["0.5.0"]);

    // Nothing else starts while the replacement is unconfirmed.
    next_round(&service).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Updating
    );
    assert_eq!(service.replacements.lock().unwrap().len(), 1);

    // The host came back on 0.5.0.
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.5.0", "0.5.0"));
    next_round(&service).await;
    let confirmed = runner.run_round().await;
    assert_eq!(confirmed.outcome, FleetAutoUpdateOutcome::Updated);
    assert_eq!(
        confirmed.detail.as_deref(),
        Some("GOAT 2 server 0.4.0 → 0.5.0")
    );
}

#[tokio::test(start_paused = true)]
async fn a_server_that_does_not_come_back_on_its_version_fails_and_backs_off() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    let host = Arc::new(FakeHost::new(true));
    let runner = runner(&fleet, &host, None);
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Updating
    );

    tokio::time::advance(Duration::from_secs(61)).await;
    host.later(SERVER_CONFIRM_MS);
    let failed = runner.run_round().await;
    assert_eq!(failed.outcome, FleetAutoUpdateOutcome::Failed);
    assert_eq!(
        failed.detail.as_deref(),
        Some("GOAT 2 server: did not come back on 0.5.0 (still 0.4.0)")
    );
    assert!(failed.next_attempt_at.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_hung_update_is_bounded_and_reported_failed() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("claude", None, "2.1.0", "2.2.0")]);
    fleet.hang.lock().unwrap().push("local:claude".to_owned());
    let host = Arc::new(FakeHost::new(false));
    let runner = Arc::new(runner(&fleet, &host, None));

    let round = tokio::spawn({
        let runner = Arc::clone(&runner);
        async move { runner.run_round().await }
    });
    // The fake updater proves it started before any deadline is allowed to matter.
    fleet.started.notified().await;
    assert_eq!(fleet.applied(), ["local:claude"]);
    let state = round.await.unwrap();
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Failed);
    assert!(
        state.detail.as_deref().unwrap().starts_with("Claude: "),
        "{state:?}"
    );
    assert!(state.next_attempt_at.is_some());
}

#[tokio::test(start_paused = true)]
async fn an_up_to_date_machine_reads_the_feeds_again_only_hourly_or_when_a_switch_changes() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.174.0", "0.174.0")]);
    let host = Arc::new(FakeHost::new(false));
    let runner = runner(&fleet, &host, None);

    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::UpToDate
    );
    let probes = fleet.probes.load(Ordering::SeqCst);
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::UpToDate
    );
    assert_eq!(
        fleet.probes.load(Ordering::SeqCst),
        probes,
        "no feed read before the hour"
    );

    *host.switches.lock().unwrap() = Switches {
        runtimes: false,
        servers: true,
    };
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::UpToDate
    );
    assert!(
        fleet.probes.load(Ordering::SeqCst) > probes,
        "a switch change reads again"
    );

    let probes = fleet.probes.load(Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(3600)).await;
    host.later(policy::CHECK_INTERVAL_MS);
    runner.run_round().await;
    assert!(fleet.probes.load(Ordering::SeqCst) > probes, "hourly read");
}

#[tokio::test(start_paused = true)]
async fn a_run_that_starts_after_the_plan_keeps_every_update_for_the_next_round() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.172.0", "0.174.0")]);
    let host = Arc::new(FakeHost::new(false));
    *host.run_slips_in.lock().unwrap() = true;
    let runner = runner(&fleet, &host, None);

    let waiting = runner.run_round().await;
    assert_eq!(waiting.outcome, FleetAutoUpdateOutcome::Waiting);
    assert!(
        fleet.applied().is_empty(),
        "admission closed only after the run started: nothing replaced"
    );

    *host.run_slips_in.lock().unwrap() = false;
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Updated
    );
    assert_eq!(fleet.applied(), ["local:codex"]);
    assert_eq!(
        host.holds.load(Ordering::SeqCst),
        1,
        "the update ran under an admission hold"
    );
}

#[tokio::test(start_paused = true)]
async fn a_home_restarts_opencodex_only_once_its_children_are_idle() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true), target("cc01", false)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Home),
            "2.100.12",
            "2.100.14",
        )],
    );
    fleet.set_runtimes(
        "cc01",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Child),
            "2.100.12",
            "2.100.14",
        )],
    );
    let host = Arc::new(FakeHost::new(false));
    host.remote_busy.lock().unwrap().insert("cc01".into(), 2);
    let runner = runner(&fleet, &host, None);

    let waiting = runner.run_round().await;
    assert_eq!(waiting.outcome, FleetAutoUpdateOutcome::Waiting);
    assert!(waiting.detail.unwrap().contains("Children to be idle"));
    assert!(fleet.applied().is_empty());

    host.remote_busy.lock().unwrap().clear();
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Waiting,
        "unknown activity waits"
    );

    host.remote_busy.lock().unwrap().insert("cc01".into(), 0);
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Updated
    );
    assert_eq!(fleet.applied(), ["local:opencodex"]);
}

#[tokio::test(start_paused = true)]
async fn a_child_that_cannot_read_its_home_settings_updates_nothing() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true), target("studio", false)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![
            runtime(
                "opencodex",
                Some(OpenCodexRole::Child),
                "2.100.14",
                "2.100.14",
            ),
            runtime("codex", None, "0.172.0", "0.174.0"),
        ],
    );
    fleet.set_runtimes(
        "studio",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Home),
            "2.100.14",
            "2.100.14",
        )],
    );
    let host = Arc::new(FakeHost::new(false));
    let runner = runner(&fleet, &host, None);

    let state = runner.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Waiting);
    assert_eq!(
        state.detail.as_deref(),
        Some("Waiting to read studio's automatic-update settings")
    );
    assert!(fleet.applied().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_check_that_cannot_finish_is_never_read_as_up_to_date() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.172.0", "0.174.0")]);
    *fleet.slow_probe.lock().unwrap() = Some(Duration::from_secs(600));
    let host = Arc::new(FakeHost::new(false));
    let runner = runner(&fleet, &host, None);

    let state = runner.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Waiting);
    assert!(
        state.detail.unwrap().starts_with("Could not"),
        "says it could not check"
    );
    assert!(fleet.applied().is_empty());

    // Not quiet for an hour: the next round reads again and updates.
    *fleet.slow_probe.lock().unwrap() = None;
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Updated
    );
}

/// Owner report 2026-12-05 (cc-13): idle hosts stayed on Nightly .8 after .20261205.1 was
/// published, because an up-to-date round kept the machine quiet for an hour without looking at
/// the server feed. An idle service host takes a new server release on its next round (10 min).
#[tokio::test(start_paused = true)]
async fn an_idle_host_takes_a_new_server_release_on_its_next_round_not_after_the_hour() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.174.0", "0.174.0")]);
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.4.0"));
    let host = Arc::new(FakeHost::new(true));
    let runner = runner(&fleet, &host, None);
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::UpToDate
    );
    let probes = fleet.probes.load(Ordering::SeqCst);

    // Nothing new: the next round stays quiet (no runtime probe) but looks at the server feed.
    next_round(&host).await;
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::UpToDate
    );
    assert_eq!(fleet.probes.load(Ordering::SeqCst), probes);
    assert!(fleet.feed_reads.load(Ordering::SeqCst) > 0);

    // The release is published: the very next round replaces the server.
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    next_round(&host).await;
    let state = runner.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
}

/// Owner report 2026-12-05 (cc-09): a Codex update that never took ("still on 0.167.2") ended
/// every round before the server step and backed the whole machine off. GOAT 1 updates its server
/// on its own loop (apps/server/src/cloud/autoUpdate.ts:104-216), whatever a provider CLI does.
#[tokio::test(start_paused = true)]
async fn a_failing_runtime_update_never_holds_back_the_server() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.167.2", "0.174.0")]);
    fleet.fail.lock().unwrap().push("local:codex".to_owned());
    let host = Arc::new(FakeHost::new(true));
    let first = runner(&fleet, &host, None);

    // Only Codex is due: it fails and backs off.
    assert_eq!(
        first.run_round().await.outcome,
        FleetAutoUpdateOutcome::Failed
    );

    // A server release appears while Codex is still backing off: the server goes anyway.
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    next_round(&host).await;
    let state = first.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
    assert_eq!(
        fleet.applied(),
        ["local:codex"],
        "Codex waits out its backoff"
    );

    // Both due in one round and Codex fails: the server is still replaced, and the Codex failure
    // stays visible.
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.167.2", "0.174.0")]);
    fleet.fail.lock().unwrap().push("local:codex".to_owned());
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    let host = Arc::new(FakeHost::new(true));
    let state = runner(&fleet, &host, None).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
    let detail = state.detail.unwrap_or_default();
    assert!(detail.contains("Codex: "), "{detail}");
    assert!(detail.contains("GOAT 2 server 0.4.0 → 0.5.0"), "{detail}");
}

/// Owner report 2026-12-05 (cc-02, lidge): an OpenCodex Child that cannot find or read its Home
/// updated nothing, not even its GOAT 2 server. GOAT 1 never ties the server to OpenCodex roles
/// (autoUpdate.ts reads only automaticServerUpdates); OpenCodex itself still waits for the Home.
#[tokio::test(start_paused = true)]
async fn a_child_without_a_readable_home_still_updates_its_server_but_not_opencodex() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true), target("studio", false)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Child),
            "2.100.12",
            "2.100.14",
        )],
    );
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    // No Home among the fleet rows, and none readable.
    let host = Arc::new(FakeHost::new(true));
    let state = runner(&fleet, &host, None).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
    assert!(
        fleet.applied().is_empty(),
        "OpenCodex never runs ahead of its Home"
    );
}
/// cc-01/04/06/07/10 (2026-12-05): the automatic replacement staged the release and switched the
/// launcher, then "No service is installed for this data directory": nothing restarted the host.
#[test]
fn the_automatic_replacement_restarts_a_server_no_service_manager_runs() {
    let argv = server_update_argv(
        std::path::Path::new("/h/goat2-host"),
        std::path::Path::new("/d"),
        "goat2-v0.5.0",
        1_796_452_286_577,
    );
    assert!(argv.iter().any(|a| a == "--restart-unmanaged"), "{argv:?}");
    let mut args = argv[2..].to_vec();
    args.extend([
        "--base-url".to_owned(),
        "https://example.com/releases/".to_owned(),
    ]);
    let parsed = crate::update::Options::parse(args).unwrap();
    assert!(parsed.yes && parsed.restart_unmanaged);
}
/// Review (2026-12-05): admission must never reopen while the detached updater may still stop this
/// server. It reopens only once the updater's end is confirmed and this host is not stopping; no
/// timer reopens it and the updater is never ended by force (GOAT 1 kills its replacement script
/// only before its drain, sshRuntimeAutoUpdate.ts:286-288,322-325).
#[tokio::test(start_paused = true)]
async fn admission_stays_closed_until_the_detached_updater_ends() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));

    // Long past the old 10 and 30 min timers, the updater still runs: admission stays closed;
    // once it ends, admission reopens.
    let host = Arc::new(FakeHost::new(true));
    let runner = runner(&fleet, &host, None);
    assert_eq!(
        runner.run_round().await.outcome,
        FleetAutoUpdateOutcome::Updating
    );
    assert_eq!(host.open_holds.load(Ordering::SeqCst), 1);
    settle(Duration::from_secs(24 * 3600)).await;
    assert_eq!(
        host.open_holds.load(Ordering::SeqCst),
        1,
        "no timer reopens it"
    );
    end_updater(&host);
    settle(Duration::ZERO).await;
    assert_eq!(host.open_holds.load(Ordering::SeqCst), 0);

    // The updater got a stop accepted, then ended (say its stop answer was lost): this host is
    // stopping, so admission stays closed until it exits.
    let host = Arc::new(FakeHost::new(true));
    runner_for(&fleet, &host).run_round().await;
    *host.stopping.lock().unwrap() = true;
    end_updater(&host);
    settle(Duration::from_secs(3600)).await;
    assert_eq!(host.open_holds.load(Ordering::SeqCst), 1, "stopping host");

    // A lost watcher (its sender dropped) is never read as an end.
    let host = Arc::new(FakeHost::new(true));
    runner_for(&fleet, &host).run_round().await;
    drop(host.updater_done.lock().unwrap().take());
    settle(Duration::from_secs(24 * 3600)).await;
    assert_eq!(host.open_holds.load(Ordering::SeqCst), 1, "lost watcher");
}

fn runner_for(fleet: &Arc<FakeFleet>, host: &Arc<FakeHost>) -> AutoUpdateRunner {
    runner(fleet, host, None)
}

/// cc-09's record on 2026-12-05, written by a build whose updater installed an npm copy while the
/// standalone ~/.local/bin/codex kept running.
fn given_up_record(recorded_by: Option<&str>) -> serde_json::Value {
    let mut record = serde_json::json!({
        "failures": { "local:codex@0.174.0": 3 },
        "notBeforeMs": 0,
        "lastFailure": "Codex: still on 0.167.2",
        "last": {
            "runtimes": true,
            "servers": true,
            "outcome": "failed",
            "detail": "Codex 0.167.2 → 0.174.0 failed 3 times; update it from the Update dialog",
            "at": "2026-12-05T08:45:07.314Z"
        }
    });
    if let Some(build) = recorded_by {
        record["recordedBy"] = serde_json::json!(build);
    }
    record
}

fn runner_of_build(
    fleet: &Arc<FakeFleet>,
    host: &Arc<FakeHost>,
    path: &Path,
    build: &str,
) -> AutoUpdateRunner {
    let updater = Arc::new(FleetUpdater::new(Arc::clone(fleet) as Arc<dyn FleetBackend>));
    AutoUpdateRunner::for_build(
        updater,
        Arc::clone(host) as Arc<dyn AutoUpdateHost>,
        Some(path.to_path_buf()),
        build,
    )
}

/// Owner report 2026-12-05: after the fixed updater reaches a machine, the target the old updater
/// gave up on is tried again (the new build updates the copy that runs); the same build keeps its
/// own give-up.
#[tokio::test(start_paused = true)]
async fn a_target_given_up_by_another_build_is_tried_again_by_this_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto-update.json");
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.167.2", "0.174.0")]);
    let host = Arc::new(FakeHost::new(false));

    // Written by the same build: still given up.
    std::fs::write(&path, given_up_record(Some("0.9.0")).to_string()).unwrap();
    let same = runner_of_build(&fleet, &host, &path, "0.9.0");
    let held = same.run_round().await;
    assert_eq!(held.outcome, FleetAutoUpdateOutcome::Failed, "{held:?}");
    assert!(fleet.applied().is_empty());
    drop(same);

    // Written before builds were recorded, or by another build: forgotten, tried at once.
    for recorded_by in [None, Some("0.8.0")] {
        std::fs::write(&path, given_up_record(recorded_by).to_string()).unwrap();
        let fresh = runner_of_build(&fleet, &host, &path, "0.9.0");
        assert_eq!(fresh.state(), None, "the old give-up is not shown any more");
        next_round(&host).await;
        let done = fresh.run_round().await;
        assert_eq!(done.outcome, FleetAutoUpdateOutcome::Updated, "{done:?}");
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["failures"], serde_json::json!({}));
        assert_eq!(saved["recordedBy"], "0.9.0");
    }
    assert_eq!(fleet.applied(), ["local:codex", "local:codex"]);
}

/// Owner report 2026-12-05: the dialog said only "failed 3 times; update it from the Update
/// dialog". A target the updater gave up on says what went wrong the last time.
#[tokio::test(start_paused = true)]
async fn a_given_up_target_says_why_its_last_try_failed() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.167.2", "0.174.0")]);
    fleet.fail.lock().unwrap().push("local:codex".to_owned());
    let host = Arc::new(FakeHost::new(false));
    let runner = runner_for(&fleet, &host);
    for attempt in 1..=policy::MAX_ATTEMPTS_PER_TARGET {
        let failed = runner.run_round().await;
        assert_eq!(failed.outcome, FleetAutoUpdateOutcome::Failed);
        next_round(&host).await;
        tokio::time::advance(Duration::from_millis(policy::backoff_ms(attempt))).await;
        host.later(policy::backoff_ms(attempt));
    }
    let given_up = runner.run_round().await;
    assert_eq!(given_up.outcome, FleetAutoUpdateOutcome::Failed);
    let detail = given_up.detail.unwrap_or_default();
    assert!(
        detail.contains("Codex 0.167.2 → 0.174.0 failed 3 times"),
        "{detail}"
    );
    assert!(detail.contains("npm ERR! network"), "{detail}");
    assert_eq!(fleet.applied().len(), 3);
}

fn end_updater(host: &FakeHost) {
    host.updater_done
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(())
        .unwrap();
}

/// Lets spawned tasks run, moves the paused clock on by `by`, and lets them run again.
async fn settle(by: Duration) {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(by).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}
