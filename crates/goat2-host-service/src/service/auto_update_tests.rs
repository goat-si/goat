//! Automatic updates with a fake fleet: idle-only, a Child after its Home and following its
//! switches, retries with backoff kept across restarts, the server last and confirmed on return,
//! and a hung update bounded by its deadline. Nothing here runs a real updater or touches a real
//! runtime: the fleet backend and the host are fakes.

use std::collections::HashMap;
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

/// Audit R2 P1: one server updater at a time on this machine, whoever starts it (automatic updates or the Update
/// dialog): a second claim is refused until the first is released.
#[tokio::test]
async fn one_server_updater_at_a_time_whoever_starts_it() {
    let _serial = CLAIM_TEST_LOCK.lock().await;
    let first = claim_server_updater().unwrap();
    assert!(server_updater_running());
    let refused = claim_server_updater().err().unwrap();
    assert!(refused.contains("still running"), "{refused}");
    // A start refused that way never spawns anything.
    let started = start_detached_server_update(
        std::path::Path::new("/nonexistent/goat2-host"),
        std::path::Path::new("/nonexistent"),
        "goat2-v0.1.0",
        std::path::Path::new("/nonexistent/log"),
        0,
        false,
    );
    assert!(started.err().unwrap().contains("still running"));
    drop(first);
    assert!(!server_updater_running());
    drop(claim_server_updater().unwrap());
    assert!(!server_updater_running());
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
        migrate_from: None,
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
    /// What a failing update says (default: a network error).
    failure_detail: Mutex<Option<String>>,
    hang: Mutex<Vec<String>>,
    started: tokio::sync::Notify,
    /// Runtime probes run (each reads the release feeds).
    probes: AtomicU64,
    /// Probes of this machine take this long (the check's soft budget is 15 s).
    slow_probe: Mutex<Option<Duration>>,
    /// Reads of the GOAT 2 server release feed alone.
    feed_reads: AtomicU64,
    /// The runtime probe of this machine fails with this error (as it does on Windows).
    runtime_error: Mutex<Option<String>>,
    /// The server probe of this machine fails with this error.
    server_error: Mutex<Option<String>>,
    /// This machine's runtime rows from its second probe on (its first probe reads the rows set).
    then_local_runtimes: Mutex<Option<Vec<RuntimeProbeSnapshot>>>,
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
        if let Some(error) = self
            .server_error
            .lock()
            .unwrap()
            .clone()
            .filter(|_| target.is_local)
        {
            return Err(error);
        }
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
        if let Some(error) = self
            .runtime_error
            .lock()
            .unwrap()
            .clone()
            .filter(|_| target.is_local)
        {
            return Err(error);
        }
        let rows = self
            .runtimes
            .lock()
            .unwrap()
            .get(&target.id)
            .cloned()
            .unwrap_or_default();
        if target.is_local
            && let Some(next) = self.then_local_runtimes.lock().unwrap().take()
        {
            self.set_runtimes("local", next);
        }
        Ok(rows)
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
            return Err(self
                .failure_detail
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| "npm ERR! network".to_owned()));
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
    /// The update window's end, while one is open.
    window: Mutex<Option<u64>>,
    /// Until when each started server update may stop running threads.
    stops_work: Mutex<Vec<Option<u64>>>,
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
    /// Each start's blocking scheduler command, run the way the Windows one-shot task start runs
    /// schtasks and PowerShell.
    start_contexts: Mutex<Vec<Result<(), String>>>,
    /// This machine's provider instances (None: unreadable).
    providers: Mutex<Option<Vec<crate::service::runtime_providers::ProviderUse>>>,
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
            window: Mutex::new(None),
            stops_work: Mutex::new(Vec::new()),
            now: AtomicU64::new(1_000_000),
            run_slips_in: Mutex::new(false),
            remote_busy: Mutex::new(HashMap::new()),
            holds: AtomicU64::new(0),
            open_holds: Arc::new(AtomicU64::new(0)),
            updater_done: Arc::new(Mutex::new(None)),
            stopping: Mutex::new(false),
            start_contexts: Mutex::new(Vec::new()),
            providers: Mutex::new(None),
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
    fn providers(&self) -> Option<Vec<crate::service::runtime_providers::ProviderUse>> {
        self.providers.lock().unwrap().clone()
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
    fn update_window_end(&self) -> Option<u64> {
        (*self.window.lock().unwrap()).filter(|end| self.now_ms() < *end)
    }
    fn hold_new_work_now(&self) -> Option<Box<dyn Send + Sync>> {
        self.open_holds.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(HoldGuard(Arc::clone(&self.open_holds))))
    }
    fn start_server_replacement(
        &self,
        version: &str,
        stop_work_until: Option<u64>,
    ) -> Result<UpdaterWatch, String> {
        self.stops_work.lock().unwrap().push(stop_work_until);
        // The real start blocks: systemd-run's confirmation, or on Windows schtasks and PowerShell
        // through task::ProcessRunner, which drives its own runtime and so cannot run on one.
        let blocking =
            std::panic::catch_unwind(blocking_scheduler_command).unwrap_or_else(|panic| {
                Err(panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "panicked".to_owned()))
            });
        self.start_contexts.lock().unwrap().push(blocking);
        self.replacements.lock().unwrap().push(version.to_owned());
        let (sender, done) = tokio::sync::oneshot::channel();
        *self.updater_done.lock().unwrap() = Some(sender);
        Ok(UpdaterWatch {
            done,
            release_after_ms: self.now_ms() + UPDATER_BOUND_MS,
        })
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

/// A scheduler command through [crate::service::task::ProcessRunner], as the Windows one-shot task
/// start runs schtasks.exe and powershell.exe: a program every OS has, run to its end.
fn blocking_scheduler_command() -> Result<(), String> {
    use crate::service::task::Runner as _;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = crate::service::task::ProcessRunner.run(
        &exe.to_string_lossy(),
        &["--list", "--exact", "no-such-test"],
        Duration::from_secs(60),
    )?;
    (out.code == Some(0))
        .then_some(())
        .ok_or_else(|| format!("exit {:?}", out.code))
}

/// DESKTOP-7ITA50E (Windows 11 Nightly): a service host starts its server updater as a one-shot
/// scheduled task, through schtasks and PowerShell run by task::ProcessRunner, which blocks on a
/// runtime of its own. The round called the start on its async worker, where that cannot run, so
/// the update never started. The start runs off the async workers and its blocking calls succeed.
#[tokio::test(start_paused = true)]
async fn the_server_replacement_starts_off_the_async_workers() {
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

    let state = runner.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
    assert_eq!(
        *host.start_contexts.lock().unwrap(),
        [Ok(())],
        "the updater start runs off the async workers"
    );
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

/// macmini-cf and lidge, 2026-12-16: a signed-out Cursor Agent and a root-owned npm prefix failed
/// the same way three times ("failed 3 times") although no retry could fix either. One attempt,
/// then the round names what the person must do, also after a restart and a long wait.
#[tokio::test(start_paused = true)]
async fn a_failure_no_retry_can_fix_is_tried_once_and_names_what_to_do() {
    for (name, error, action) in [
        (
            "cursor",
            "agent update on this machine exited with code 1: Checking for updates...\nError: Update failed: [unauthenticated] Error",
            "agent login",
        ),
        (
            "codex",
            "npm install -g --prefix /usr @openai/codex@0.178.0 (the npm in /usr) on this machine exited with code 243: npm error code EACCES\nnpm error syscall rename\nnpm error path /usr/lib/node_modules/@openai/codex\nnpm error Error: EACCES: permission denied, rename '/usr/lib/node_modules/@openai/codex' -> '/usr/lib/node_modules/@openai/.codex-XCNbUSl9'",
            "cannot write /usr/lib/node_modules/@openai/codex",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto-update.json");
        let fleet = Arc::new(FakeFleet {
            targets: vec![target("local", true)],
            ..FakeFleet::default()
        });
        fleet.set_runtimes("local", vec![runtime(name, None, "0.1.0", "0.2.0")]);
        fleet.fail.lock().unwrap().push(format!("local:{name}"));
        *fleet.failure_detail.lock().unwrap() = Some(error.to_owned());
        let host = Arc::new(FakeHost::new(false));

        let first = runner(&fleet, &host, Some(path.clone()));
        let failed = first.run_round().await;
        assert_eq!(failed.outcome, FleetAutoUpdateOutcome::UpToDate, "{name}");
        assert!(
            failed.needs_person.as_deref().unwrap().contains(action),
            "{failed:?}"
        );
        drop(first);

        let second = runner(&fleet, &host, Some(path));
        tokio::time::advance(Duration::from_secs(600)).await;
        host.later(policy::MAX_BACKOFF_MS);
        let held = second.run_round().await;
        assert_eq!(held.outcome, FleetAutoUpdateOutcome::UpToDate, "{name}");
        let detail = held.needs_person.as_deref().unwrap();
        assert!(detail.contains(action), "{held:?}");
        assert!(!detail.contains("failed"), "{held:?}");
        assert_eq!(fleet.applied(), vec![format!("local:{name}")], "{name}");
    }
}

/// clisu-oracle, macmini-cf, workout-box: a Cursor Agent nobody signed in to was updated
/// automatically (and failed). A runtime whose GOAT providers are all turned off or signed out is
/// left to the Update dialog; a provider whose sign-in is unknown still counts as in use.
#[tokio::test(start_paused = true)]
async fn runtimes_no_signed_in_provider_runs_are_not_updated_automatically() {
    use crate::service::runtime_providers::ProviderUse;
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![
            runtime("cursor", None, "2026.09.18-9a7762b", "2026.12.15-99da7c2"),
            runtime("codex", None, "0.177.3", "0.178.0"),
            runtime("claude", None, "2.1.0", "2.2.0"),
        ],
    );
    let host = Arc::new(FakeHost::new(false));
    let usage = |driver: &str, enabled: bool, signed_out: bool| ProviderUse {
        driver: driver.to_owned(),
        enabled,
        signed_out,
    };
    *host.providers.lock().unwrap() = Some(vec![
        usage("cursor", true, true),
        usage("codex", false, false),
        usage("claudeAgent", true, false),
    ]);
    let done = runner(&fleet, &host, None).run_round().await;
    assert_eq!(done.outcome, FleetAutoUpdateOutcome::Updated, "{done:?}");
    assert_eq!(fleet.applied(), vec!["local:claude".to_owned()]);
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

/// #4768: a server that comes back past the version it was replaced with (or spelled `v0.5.0`) is
/// confirmed; an exact string comparison failed it and backed off.
#[tokio::test(start_paused = true)]
async fn a_server_that_comes_back_newer_than_its_target_is_confirmed() {
    for came_back in ["0.5.1", "v0.5.0"] {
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
        fleet
            .servers
            .lock()
            .unwrap()
            .insert("local".into(), server(came_back, came_back));
        next_round(&host).await;
        assert_eq!(
            runner.run_round().await.outcome,
            FleetAutoUpdateOutcome::Updated,
            "{came_back}"
        );
    }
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
async fn a_child_that_cannot_read_its_home_settings_updates_no_runtime() {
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

/// The server follows this machine's own switch (GOAT 1 runs the server update per server,
/// apps/server/src/cloud/autoUpdate.ts:104-150): a Child whose Home cannot be found or read replaces
/// its server anyway; a Home known to be behind holds it back only while that Home updates its own
/// server, and at most MAX_HOME_SERVER_WAIT_MS (#4768). lidge, mac-studio,
/// macbookair, macbookpro2 and macmini sat on "Waiting to read its OpenCodex Home's automatic-update
/// settings" with an idle machine and a published server release (2026-12-07).
#[tokio::test(start_paused = true)]
async fn a_child_replaces_its_server_without_waiting_for_an_unknown_home_and_waits_bounded_for_one_behind()
 {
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
    // No Home among the fleet rows, and no Home switches to read.
    let host = Arc::new(FakeHost::new(true));
    let state = runner(&fleet, &host, None).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
    assert!(
        fleet.applied().is_empty(),
        "OpenCodex never runs ahead of its Home"
    );

    // Home found, its switches read, still on the old OpenCodex and server, updating its own server
    // automatically: the Child's server waits for it (#4768), and so does OpenCodex.
    fleet.set_runtimes(
        "studio",
        vec![runtime(
            "opencodex",
            Some(OpenCodexRole::Home),
            "2.100.12",
            "2.100.14",
        )],
    );
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("studio".into(), server("0.4.0", "0.5.0"));
    let host = Arc::new(FakeHost::new(true));
    *host.home.lock().unwrap() = Some(Switches {
        runtimes: true,
        servers: true,
    });
    let waiting = runner(&fleet, &host, None);
    let state = waiting.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Waiting, "{state:?}");
    assert!(host.replacements.lock().unwrap().is_empty());
    assert!(fleet.applied().is_empty());
    // Never for good: past the longest wait the server goes.
    next_round(&host).await;
    host.later(goat2_fleet::auto_update::MAX_HOME_SERVER_WAIT_MS);
    let state = waiting.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);

    // A Home that does not update its own server holds nothing back.
    let host = Arc::new(FakeHost::new(true));
    *host.home.lock().unwrap() = Some(Switches {
        runtimes: true,
        servers: false,
    });
    let state = runner(&fleet, &host, None).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);

    // The Home already took the release: the Child's server follows at once.
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("studio".into(), server("0.5.0", "0.5.0"));
    let host = Arc::new(FakeHost::new(true));
    *host.home.lock().unwrap() = Some(Switches {
        runtimes: true,
        servers: true,
    });
    let state = runner(&fleet, &host, None).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
}

/// DESKTOP-7ITA50E (2026-12-07): the runtime probe cannot run on Windows, and that error ended
/// every round before the server was looked at ("Could not check this machine: GOAT cannot tell
/// how runtimes are installed on Windows yet ..."). The server row was read, so it updates, and
/// the replacement it started is still confirmed while the runtime probe keeps failing.
#[tokio::test(start_paused = true)]
async fn a_failing_runtime_probe_never_holds_back_the_server() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    *fleet.runtime_error.lock().unwrap() =
        Some("GOAT cannot tell how runtimes are installed on Windows yet".to_owned());
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    let host = Arc::new(FakeHost::new(true));
    let runner = runner(&fleet, &host, None);

    let state = runner.run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Updating, "{state:?}");
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);

    end_updater(&host);
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.5.0", "0.5.0"));
    next_round(&host).await;
    let confirmed = runner.run_round().await;
    assert_eq!(
        confirmed.outcome,
        FleetAutoUpdateOutcome::Updated,
        "{confirmed:?}"
    );

    // With nothing left to do, the failing part stays visible instead of "up to date".
    next_round(&host).await;
    let after = runner.run_round().await;
    assert_eq!(after.outcome, FleetAutoUpdateOutcome::Waiting, "{after:?}");
    assert_eq!(
        after.detail.as_deref(),
        Some(
            "Could not check part of this machine: GOAT cannot tell how runtimes are installed on Windows yet"
        )
    );

    // Nothing at all read for this machine is still never "up to date".
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    *fleet.runtime_error.lock().unwrap() = Some("probe failed".to_owned());
    let host = Arc::new(FakeHost::new(true));
    let state = runner_for(&fleet, &host).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Waiting, "{state:?}");
    assert_eq!(
        state.detail.as_deref(),
        Some("Could not check this machine: probe failed")
    );
}

/// A replacement is judged only on a round that read this machine's server version: a server probe
/// that fails (while the runtime rows still read) neither confirms nor fails it, even past
/// SERVER_CONFIRM_MS, so a lost probe never counts against the target (three would give it up).
#[tokio::test(start_paused = true)]
async fn a_replacement_is_never_judged_on_a_round_that_could_not_read_the_server() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("codex", None, "0.174.0", "0.174.0")]);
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
    end_updater(&host);

    *fleet.server_error.lock().unwrap() = Some("ssh: connection reset".to_owned());
    next_round(&host).await;
    host.later(SERVER_CONFIRM_MS);
    let unknown = runner.run_round().await;
    assert_eq!(
        unknown.outcome,
        FleetAutoUpdateOutcome::Waiting,
        "{unknown:?}"
    );
    let detail = unknown.detail.unwrap_or_default();
    assert!(
        detail.contains("could not read this machine's server version"),
        "{detail}"
    );
    {
        let record = runner.lock();
        assert!(record.pending_server.is_some(), "still pending");
        assert!(record.failures.is_empty(), "no failure on a guess");
    }

    *fleet.server_error.lock().unwrap() = None;
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.5.0", "0.5.0"));
    next_round(&host).await;
    let confirmed = runner.run_round().await;
    assert_eq!(
        confirmed.outcome,
        FleetAutoUpdateOutcome::Updated,
        "{confirmed:?}"
    );
}

/// The whole-fleet check re-probes this machine and replaces the rows an apply reads: if it reports
/// another OpenCodex role than the round planned on (say none at all), OpenCodex is never applied,
/// since the apply would run without the Home check the planned role required.
#[tokio::test(start_paused = true)]
async fn a_role_that_changes_during_the_check_applies_nothing() {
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
    *fleet.then_local_runtimes.lock().unwrap() =
        Some(vec![runtime("opencodex", None, "2.100.12", "2.100.14")]);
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
    *host.home.lock().unwrap() = Some(Switches {
        runtimes: true,
        servers: true,
    });
    let state = runner(&fleet, &host, None).run_round().await;
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Waiting, "{state:?}");
    assert_eq!(
        state.detail.as_deref(),
        Some("This machine's OpenCodex role changed during the check; checking again soon")
    );
    assert!(fleet.applied().is_empty());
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
        None,
        false,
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

/// R4-UPDATE-MLDSA plan audit: a transient systemd unit does not inherit the host's environment, so
/// an opt-in ML-DSA-65 `require` travels on the updater's command line and parses back unchanged.
#[test]
fn the_automatic_replacement_carries_the_ml_dsa_policy_on_its_command_line() {
    use crate::update::pq::Policy;
    for policy in [Policy::Require, Policy::Prefer] {
        let argv = server_update_argv(
            std::path::Path::new("/h/goat2-host"),
            std::path::Path::new("/d"),
            "goat2-v0.5.0",
            1_796_452_286_577,
            Some(policy),
            false,
        );
        let mut args = argv[2..].to_vec();
        args.extend([
            "--base-url".to_owned(),
            "https://example.com/releases/".to_owned(),
        ]);
        let parsed = crate::update::Options::parse(args).unwrap();
        assert_eq!(parsed.mldsa65_policy, Some(policy), "{argv:?}");
    }
    let unset = server_update_argv(
        std::path::Path::new("/h/goat2-host"),
        std::path::Path::new("/d"),
        "goat2-v0.5.0",
        1,
        None,
        true,
    );
    assert!(!unset.iter().any(|a| a == "--mldsa65-policy"), "{unset:?}");
    // So does the delta opt-out: without it an operator could not get past a refused delta.
    let mut args = unset[2..].to_vec();
    args.extend([
        "--base-url".to_owned(),
        "https://example.com/releases/".to_owned(),
    ]);
    assert!(crate::update::Options::parse(args).unwrap().no_delta);
}
/// How long after starting it the fake updater's bound (deadline plus grace) ends.
const UPDATER_BOUND_MS: u64 = 2 * 3600 * 1000;

/// Review (2026-12-05) and #4768: admission never reopens while the detached updater may still stop
/// this server, and never stays closed past the updater's bound. It reopens once the watcher says the
/// updater can no longer stop this server (it ended, or its fence was revoked); a stopping host keeps
/// it closed; a lost watcher keeps it closed until the bound, then it reopens (it used to stay closed
/// until the host restarted). The updater is never ended by force.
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
    settle(Duration::from_secs(90 * 60)).await;
    assert_eq!(
        host.open_holds.load(Ordering::SeqCst),
        1,
        "no timer reopens it before the bound"
    );
    end_updater(&host);
    settle(Duration::ZERO).await;
    assert_eq!(host.open_holds.load(Ordering::SeqCst), 0);

    // The updater got a stop accepted, then ended (say its stop answer was lost): this host is
    // stopping, so admission stays closed until it exits, even past the bound.
    let host = Arc::new(FakeHost::new(true));
    runner_for(&fleet, &host).run_round().await;
    *host.stopping.lock().unwrap() = true;
    end_updater(&host);
    settle(Duration::from_secs(24 * 3600)).await;
    assert_eq!(host.open_holds.load(Ordering::SeqCst), 1, "stopping host");

    // A lost watcher (its sender dropped) is never read as an end: admission stays closed until the
    // updater's bound, then reopens (#4768: no permanent wedge).
    let host = Arc::new(FakeHost::new(true));
    runner_for(&fleet, &host).run_round().await;
    drop(host.updater_done.lock().unwrap().take());
    settle(Duration::from_secs(90 * 60)).await;
    assert_eq!(
        host.open_holds.load(Ordering::SeqCst),
        1,
        "lost watcher, within bound"
    );
    settle(Duration::from_secs(31 * 60)).await;
    assert_eq!(
        host.open_holds.load(Ordering::SeqCst),
        0,
        "lost watcher, past bound"
    );

    // A watcher that never answers at all is bounded the same way.
    let host = Arc::new(FakeHost::new(true));
    runner_for(&fleet, &host).run_round().await;
    settle(Duration::from_secs(2 * 3600 + 1)).await;
    assert_eq!(
        host.open_holds.load(Ordering::SeqCst),
        0,
        "silent watcher, past bound"
    );
}

fn runner_for(fleet: &Arc<FakeFleet>, host: &Arc<FakeHost>) -> AutoUpdateRunner {
    runner(fleet, host, None)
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

/// R-FP-7a: an updater left in the service's cgroup dies by the restart it triggers
/// (`KillMode=mixed` SIGKILLs what is left in the cgroup), so it never runs there (#4768: decided by
/// whether this host is that unit's main process, never by the unit's name alone).
#[test]
fn the_updater_never_stays_in_the_service_cgroup_it_restarts() {
    use super::{UpdaterPlacement, updater_placement};
    use crate::service::updater_fence::Containment;
    let at = |c: Containment| move || c;
    // A reachable user manager and systemd-run: a transient unit of its own, whatever the cgroup.
    assert_eq!(
        updater_placement(true, false, true, true, || unreachable!()),
        UpdaterPlacement::TransientUnit
    );
    // Inside its own service (or unknown) without a way out: refused.
    for (manager, run) in [(false, true), (true, false), (false, false)] {
        assert_eq!(
            updater_placement(true, false, manager, run, at(Containment::Bound)),
            UpdaterPlacement::Refuse
        );
    }
    // A login session, a container keepalive, or an SSH session inside sshd.service: it may stay.
    assert_eq!(
        updater_placement(true, false, false, false, at(Containment::Free)),
        UpdaterPlacement::ProcessGroup
    );
    assert_eq!(
        updater_placement(true, false, false, false, at(Containment::Foreign)),
        UpdaterPlacement::ProcessGroup
    );
    // Not Linux: launchd and a Windows host outside Task Scheduler start it in its own group.
    assert_eq!(
        updater_placement(false, false, false, false, || unreachable!()),
        UpdaterPlacement::ProcessGroup
    );
}

/// Task Scheduler's Job Object refuses breakaway (os error 5), and a child left in it keeps the service
/// task running: a host that runs as a scheduled task starts the updater as a one-shot task of its own.
#[test]
fn a_windows_service_task_starts_the_updater_as_a_task_of_its_own() {
    use super::{UpdaterPlacement, updater_placement};
    assert_eq!(
        updater_placement(false, true, false, false, || unreachable!()),
        UpdaterPlacement::TransientTask
    );
    // Linux never reports a Windows task; its placement is unchanged.
    assert_eq!(
        updater_placement(true, false, true, true, || unreachable!()),
        UpdaterPlacement::TransientUnit
    );
}

/// R-FP-7a (Terra P/A P1, C r1-r2 P1): only a systemd-run that exited 0 confirms the unit. A
/// nonzero exit (a refusal, or a start whose reply was lost) and no answer are both uncertain: the
/// unit is asked to stop and the caller keeps new work held past the updater's deadline.
#[cfg(unix)]
#[test]
fn only_an_answered_systemd_run_confirms_the_updater_unit() {
    use std::sync::atomic::AtomicU32;
    let stops = AtomicU32::new(0);
    let stop = || {
        stops.fetch_add(1, Ordering::SeqCst);
    };
    let mut created = std::process::Command::new("true").spawn().unwrap();
    assert!(super::confirm_unit_started(
        &mut created,
        Duration::from_secs(10),
        stop
    ));
    assert_eq!(
        stops.load(Ordering::SeqCst),
        0,
        "a confirmed unit is not stopped"
    );
    let mut refused = std::process::Command::new("sh")
        .args(["-c", "exit 1"])
        .spawn()
        .unwrap();
    assert!(!super::confirm_unit_started(
        &mut refused,
        Duration::from_secs(10),
        stop
    ));
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    // A client that never answers (started or not, sleep 30 cannot exit within the timeout).
    let mut hung = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    assert!(!super::confirm_unit_started(
        &mut hung,
        Duration::from_millis(300),
        stop
    ));
    assert_eq!(stops.load(Ordering::SeqCst), 2);
    assert!(
        hung.try_wait().unwrap().is_some(),
        "the hung client was killed and reaped"
    );
}

#[tokio::test(start_paused = true)]
async fn needs_person_does_not_hide_an_antigravity_update() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![
            runtime("agy", None, "1.5.22", "1.5.24"),
            runtime("cursor", None, "0.1.0", "0.2.0"),
        ],
    );
    fleet.fail.lock().unwrap().push("local:cursor".into());
    *fleet.failure_detail.lock().unwrap() = Some(
        "agent update on this machine exited with code 1: Error: Update failed: [unauthenticated] Error".into(),
    );
    let host = Arc::new(FakeHost::new(false));
    let result = runner(&fleet, &host, None).run_round().await;
    assert_eq!(
        result.outcome,
        FleetAutoUpdateOutcome::Updated,
        "{result:?}"
    );
    let detail = result.detail.unwrap();
    assert!(detail.contains("Antigravity") && !detail.contains("Cursor"));
    let needs = result.needs_person.unwrap();
    assert!(needs.contains("Cursor") && needs.contains("agent login"));
}

#[test]
fn gave_up_without_a_person_action_is_a_failure() {
    let candidate = Candidate {
        id: "local:server".into(),
        kind: ItemKind::Server,
        label: "GOAT".into(),
        from_version: None,
        to_version: "2".into(),
    };
    let held = held_state(
        Switches {
            runtimes: true,
            servers: true,
        },
        None,
        &[(candidate, Held::GaveUp { attempts: 3 })],
        &BTreeMap::new(),
        0,
    );
    assert_eq!(held.outcome, FleetAutoUpdateOutcome::Failed);
    assert!(held.needs_person.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_pending_server_keeps_the_cursor_action_out_of_its_summary() {
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes("local", vec![runtime("cursor", None, "0.1.0", "0.2.0")]);
    fleet.fail.lock().unwrap().push("local:cursor".into());
    *fleet.failure_detail.lock().unwrap() = Some("agent update: [unauthenticated] Error".into());
    fleet
        .servers
        .lock()
        .unwrap()
        .insert("local".into(), server("0.4.0", "0.5.0"));
    let host = Arc::new(FakeHost::new(true));
    let runner = runner(&fleet, &host, None);
    let result = runner.run_round().await;
    assert_eq!(result.outcome, FleetAutoUpdateOutcome::Updating);
    assert!(!result.detail.unwrap().contains("Cursor"));
    assert!(result.needs_person.unwrap().contains("agent login"));
    let record = runner.lock();
    assert!(record.pending_server.is_some());
    assert!(record.last_failure.is_none());
}

/// macmini live bug: once a runtime is manually updated to `>=` its failed target version, a
/// re-check clears both the latched `failures` map entry and the stale red `Failed` banner.
#[tokio::test(start_paused = true)]
async fn stale_failed_three_times_clears_when_probed_version_catches_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto-update.json");
    let fleet = Arc::new(FakeFleet {
        targets: vec![target("local", true)],
        ..FakeFleet::default()
    });
    fleet.set_runtimes(
        "local",
        vec![runtime(
            "cursor",
            None,
            "2026.09.18-9a7762b",
            "2026.12.15-99da7c2",
        )],
    );
    fleet.fail.lock().unwrap().push("local:cursor".into());
    *fleet.failure_detail.lock().unwrap() = Some("transient network error".into());
    let host = Arc::new(FakeHost::new(false));
    let updater = Arc::new(FleetUpdater::new(
        Arc::clone(&fleet) as Arc<dyn FleetBackend>
    ));
    let runner = AutoUpdateRunner::new(
        Arc::clone(&updater),
        Arc::clone(&host) as Arc<dyn AutoUpdateHost>,
        Some(path.clone()),
    );

    // Fail 3 times so `local:cursor@2026.12.15-99da7c2` reaches GaveUp ("failed 3 times").
    for _ in 0..3 {
        let _ = runner.run_round().await;
        tokio::time::advance(Duration::from_secs(600)).await;
        host.later(policy::MAX_BACKOFF_MS);
    }
    let latched = runner.run_round().await;
    assert_eq!(latched.outcome, FleetAutoUpdateOutcome::Failed);
    assert!(
        latched
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("failed 3 times"),
        "{latched:?}"
    );

    // User manually updates Cursor out-of-band to 2026.12.15-99da7c2 and clicks "Check again".
    let mut updated_row = runtime("cursor", None, "2026.12.15-99da7c2", "2026.12.15-99da7c2");
    updated_row.selectable = false;
    updated_row.reason = Some("up_to_date".into());
    fleet.set_runtimes("local", vec![updated_row]);
    let _ = updater
        .check_with_force(true, Some(vec!["local".into()]), true)
        .await;

    let cleared = runner.state().expect("state present");
    assert_eq!(
        cleared.outcome,
        FleetAutoUpdateOutcome::UpToDate,
        "{cleared:?}"
    );
    assert!(cleared.detail.is_none(), "{cleared:?}");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["failures"], serde_json::json!({}));
    assert_eq!(saved["last"]["outcome"], serde_json::json!("up_to_date"));
}

/// #7237: a machine whose threads never stop takes its updates only inside the window its owner chose.
#[tokio::test(start_paused = true)]
async fn an_always_busy_machine_updates_only_inside_its_window() {
    let fleet = busy_fleet();
    let host = Arc::new(FakeHost::new(true));
    *host.busy.lock().unwrap() = Some(4);
    let runner = runner(&fleet, &host, None);

    let outside = runner.run_round().await;
    assert_eq!(
        outside.detail.as_deref(),
        Some("Waiting for 4 running threads to finish")
    );
    assert!(fleet.applied().is_empty() && host.replacements.lock().unwrap().is_empty());

    let end = host.now_ms() + 3_600_000;
    *host.window.lock().unwrap() = Some(end);
    next_round(&host).await;
    let inside = runner.run_round().await;
    assert_eq!(
        inside.outcome,
        FleetAutoUpdateOutcome::Updating,
        "{inside:?}"
    );
    assert_eq!(fleet.applied(), ["local:codex"]);
    assert_eq!(*host.replacements.lock().unwrap(), ["0.5.0"]);
    assert_eq!(
        *host.stops_work.lock().unwrap(),
        [Some(end)],
        "never later than the window's end"
    );
}

/// The installs before it can outlast the window. Then the server update does not stop anything.
#[tokio::test(start_paused = true)]
async fn a_window_that_closed_during_the_round_stops_no_thread() {
    let fleet = busy_fleet();
    fleet.hang.lock().unwrap().push("local:codex".into());
    let host = Arc::new(FakeHost::new(true));
    *host.busy.lock().unwrap() = Some(1);
    *host.window.lock().unwrap() = Some(host.now_ms() + 60_000);
    let runner = Arc::new(runner(&fleet, &host, None));
    let round = tokio::spawn({
        let runner = Arc::clone(&runner);
        async move { runner.run_round().await }
    });
    fleet.started.notified().await;
    host.later(120_000);
    let state = round.await.unwrap();
    assert_eq!(state.outcome, FleetAutoUpdateOutcome::Failed, "{state:?}");
    assert!(host.replacements.lock().unwrap().is_empty());
}

/// A version that stopped the threads once and did not take waits for idle in every later window, also after
/// the restart. An updater that ended without stopping anything may try again.
#[tokio::test(start_paused = true)]
async fn a_server_version_stops_running_threads_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto-update.json");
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
    *host.busy.lock().unwrap() = Some(2);
    *host.window.lock().unwrap() = Some(u64::MAX);

    let first = runner(&fleet, &host, Some(path.clone()));
    first.run_round().await;
    assert_eq!(host.replacements.lock().unwrap().len(), 1);
    // The same process is still here after the confirm time: nothing was stopped.
    host.later(SERVER_CONFIRM_MS);
    next_round(&host).await;
    assert_eq!(
        first.run_round().await.outcome,
        FleetAutoUpdateOutcome::Failed
    );
    host.later(policy::MAX_BACKOFF_MS);
    next_round(&host).await;
    first.run_round().await;
    assert_eq!(host.replacements.lock().unwrap().len(), 2, "tried again");

    // Now the server restarted, on its old version.
    let second = runner(&fleet, &host, Some(path));
    host.later(SERVER_CONFIRM_MS);
    next_round(&host).await;
    assert_eq!(
        second.run_round().await.outcome,
        FleetAutoUpdateOutcome::Failed
    );
    host.later(policy::MAX_BACKOFF_MS);
    next_round(&host).await;
    let waits = second.run_round().await;
    assert_eq!(waits.outcome, FleetAutoUpdateOutcome::Waiting, "{waits:?}");
    assert_eq!(host.replacements.lock().unwrap().len(), 2);

    // Idle when planned, but a run begins before new work is held: it still waits, and says so.
    *host.busy.lock().unwrap() = Some(0);
    *host.run_slips_in.lock().unwrap() = true;
    next_round(&host).await;
    let waits = second.run_round().await;
    assert_eq!(waits.outcome, FleetAutoUpdateOutcome::Waiting, "{waits:?}");
    assert_eq!(host.replacements.lock().unwrap().len(), 2);
    *host.run_slips_in.lock().unwrap() = false;

    next_round(&host).await;
    second.run_round().await;
    assert_eq!(*host.stops_work.lock().unwrap().last().unwrap(), None);
    assert_eq!(
        host.replacements.lock().unwrap().len(),
        3,
        "idle: it may run"
    );
}

/// A download that outlasts the window every night says nothing about the version: it is never given up.
#[tokio::test(start_paused = true)]
async fn a_window_that_ends_too_early_is_no_failed_attempt() {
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
    *host.busy.lock().unwrap() = Some(2);
    let runner = runner(&fleet, &host, None);
    for night in 1..=policy::MAX_ATTEMPTS_PER_TARGET as usize + 1 {
        *host.window.lock().unwrap() = Some(host.now_ms() + 600_000);
        next_round(&host).await;
        runner.run_round().await;
        assert_eq!(host.replacements.lock().unwrap().len(), night);
        host.later(SERVER_CONFIRM_MS);
        next_round(&host).await;
        let state = runner.run_round().await;
        assert_eq!(state.outcome, FleetAutoUpdateOutcome::Waiting, "{state:?}");
    }
}

/// OpenCodex was planned for an idle machine. A run that begins before new work is held keeps it running.
#[tokio::test(start_paused = true)]
async fn the_window_never_restarts_opencodex_under_a_run_that_just_began() {
    let fleet = busy_fleet();
    fleet.set_runtimes(
        "local",
        vec![
            runtime("codex", None, "0.172.0", "0.174.0"),
            runtime(
                "opencodex",
                Some(OpenCodexRole::Home),
                "2.100.12",
                "2.100.14",
            ),
        ],
    );
    let host = Arc::new(FakeHost::new(true));
    *host.run_slips_in.lock().unwrap() = true;
    *host.window.lock().unwrap() = Some(u64::MAX);
    runner(&fleet, &host, None).run_round().await;
    assert_eq!(fleet.applied(), ["local:codex"]);
    assert_eq!(host.replacements.lock().unwrap().len(), 1);
}

#[test]
fn the_window_ends_on_the_minute_in_local_time() {
    use chrono::{Local, TimeZone};
    let at = |h, m, s| {
        let local = Local.with_ymd_and_hms(2026, 12, 24, h, m, s).unwrap();
        u64::try_from(local.timestamp_millis()).unwrap()
    };
    let window = goat2_contracts::AutomaticUpdateWindow::parse("04:00-05:00");
    assert_eq!(window_end(window, at(4, 20, 30)), Some(at(5, 0, 0)));
    assert_eq!(window_end(window, at(3, 59, 59)), None);
    assert_eq!(window_end(window, at(5, 0, 0)), None);
    assert_eq!(window_end(None, at(4, 20, 30)), None);
}

fn busy_fleet() -> Arc<FakeFleet> {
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
    fleet
}

/// Every machine appears once, by its own published state, and one that published none is left out.
#[test]
fn each_checked_machine_reports_its_own_automatic_updates() {
    let state = |detail: &str| {
        state(
            Switches {
                runtimes: true,
                servers: true,
            },
            None,
            FleetAutoUpdateOutcome::Waiting,
            Some(detail.into()),
            1,
            None,
        )
    };
    let runtime = |id: &str, host: &str, runtime: &str| {
        serde_json::json!({
            "id": id, "host": host, "machineLabel": host, "runtime": runtime, "kind": "provider_cli",
            "openCodexRole": null, "updateAvailable": false, "selectable": false,
        })
    };
    let server = |id: &str, host: &str, kind: &str| {
        serde_json::json!({
            "id": id, "host": host, "machineLabel": host, "platform": "linux-x64", "isLocal": false,
            "kind": kind, "updateAvailable": false, "selectable": false,
        })
    };
    let check: goat2_contracts::FleetUpdateCheckResult = serde_json::from_value(serde_json::json!({
        "checkedAt": "2026-12-24T00:00:00Z", "checkingMore": false,
        "runtimes": [
            runtime("local:codex", "local", "codex"), runtime("a:codex", "mac-a", "codex"),
            runtime("a:claude", "mac-a", "claude"),
        ],
        "appAndServers": [
            server("b:server", "mac-b", "host_server"), server("c:desktop", "mac-c", "desktop_app"),
        ],
    }))
    .unwrap();
    let states = fleet_states(&check, Some(state("own")), |id| {
        (id != "c").then(|| state(&format!("published by {id}")))
    });
    let said: Vec<_> = states
        .iter()
        .map(|s| (s.host.as_str(), s.state.detail.as_deref().unwrap()))
        .collect();
    assert_eq!(
        said,
        [
            ("local", "own"),
            ("mac-a", "published by a"),
            ("mac-b", "published by b")
        ]
    );
}

/// Agents can write to the temporary folder where the log of a decommission may lie.
#[cfg(unix)]
#[test]
fn the_log_of_a_detached_command_is_a_file_and_no_link_or_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let start = |log: &std::path::Path| {
        start_detached_command(&["/nonexistent/program".into()], log, "test").unwrap_err()
    };
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(start(&link).starts_with("cannot open"));
    assert!(!target.exists());
    let pipe = dir.path().join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    // Without a reader, opening it would wait for one.
    assert!(start(&pipe).starts_with("cannot open"));
    let mut options = std::fs::OpenOptions::new();
    std::os::unix::fs::OpenOptionsExt::custom_flags(options.read(true), libc::O_NONBLOCK);
    let _reader = options.open(&pipe).unwrap();
    assert!(start(&pipe).contains("not a file"));
}
