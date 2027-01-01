//! #4264: a Pen member's own update report (fleet_member).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::fleet_update::{
    FleetHostErrorReason, FleetHostErrorReasonKnown, FleetRuntimeKind, FleetRuntimeUpdateEntry,
    FleetServerKind, FleetServerUpdateEntry, FleetUpdateCheckResult, OpenCodexRole,
};

use super::{MemberReader, MemberReport, UPDATE_ON_MACHINE};
use crate::service::fleet_updater::test_support::mk_cli;
use crate::service::fleet_updater::{
    ApplyStepOutcome, FleetBackend, FleetTarget, FleetUpdater, FleetUpdaterConfig, RoleRead,
    RuntimeProbeSnapshot, ServerProbeSnapshot,
};

/// How this machine's SSH probe of the member goes.
#[derive(Clone, Copy)]
enum Ssh {
    /// Never answers (a Windows machine, a hung connection).
    Hangs,
    NoRoute,
    Fails,
    Works,
    /// Reads everything; its OpenCodex says nothing.
    SilentOpenCodex,
    /// Reads the server; its runtime check fails.
    ServerOnly,
}

struct Backend {
    ssh: Ssh,
    ssh_probes: AtomicUsize,
}

impl Backend {
    fn new(ssh: Ssh) -> Arc<Self> {
        Arc::new(Self {
            ssh,
            ssh_probes: AtomicUsize::new(0),
        })
    }

    async fn ssh(&self) -> Result<(), String> {
        self.ssh_probes.fetch_add(1, Ordering::SeqCst);
        match self.ssh {
            Ssh::Hangs => std::future::pending().await,
            Ssh::Fails | Ssh::NoRoute => {
                Err("ssh: connect to host pen2-box port 22: Connection refused".into())
            }
            Ssh::Works | Ssh::SilentOpenCodex | Ssh::ServerOnly => Ok(()),
        }
    }
}

#[async_trait]
impl FleetBackend for Backend {
    async fn ssh_route_configured(&self, _: &str) -> bool {
        !matches!(self.ssh, Ssh::NoRoute)
    }
    async fn discover_targets(&self, _: Option<&[String]>) -> Vec<FleetTarget> {
        vec![member()]
    }
    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        assert!(!target.is_local);
        self.ssh().await?;
        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "linux-x64".into(),
            current_version: Some("1.0.0".into()),
            available_version: Some("1.1.0".into()),
            selectable: true,
            reason: None,
        }])
    }
    async fn probe_runtimes(&self, _: &FleetTarget) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        self.ssh().await?;
        if matches!(self.ssh, Ssh::ServerOnly) {
            return Err("the runtime probe on pen2-box exited with code 127: sh: not found".into());
        }
        let mut rows = vec![mk_cli("codex", "0.1.0", "0.2.0")];
        if matches!(self.ssh, Ssh::SilentOpenCodex) {
            rows.push(RuntimeProbeSnapshot {
                kind: FleetRuntimeKind::Opencodex,
                open_codex_role: Some(RoleRead::Silent),
                selectable: false,
                ..mk_cli("opencodex", "", "")
            });
        }
        Ok(rows)
    }
    async fn apply_server_update(
        &self,
        _: &FleetTarget,
        _: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        Err("unused".into())
    }
    async fn apply_runtime_update(
        &self,
        _: &FleetTarget,
        _: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        Err("unused".into())
    }
    async fn sync_opencodex(&self, _: &FleetTarget, _: OpenCodexRole) -> Result<u32, String> {
        Err("unused".into())
    }
}

/// The member's host: answers each ask with the next queued report.
struct Reader {
    platform: Option<String>,
    reports: Mutex<Vec<MemberReport>>,
    asks: AtomicUsize,
}

impl Reader {
    fn new(platform: Option<&str>, reports: Vec<MemberReport>) -> Arc<Self> {
        Arc::new(Self {
            platform: platform.map(str::to_owned),
            reports: Mutex::new(reports),
            asks: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl MemberReader for Reader {
    fn platform(&self, _: &FleetTarget) -> Option<String> {
        self.platform.clone()
    }
    async fn report(&self, _: &FleetTarget, _: bool, wait: Duration) -> MemberReport {
        self.asks.fetch_add(1, Ordering::SeqCst);
        let next = {
            let mut reports = self.reports.lock().unwrap();
            if reports.len() > 1 {
                reports.remove(0)
            } else {
                reports[0].clone()
            }
        };
        if matches!(next, MemberReport::NoAnswer { .. }) {
            // discipline-allow: test-fixed-sleep latency injection: a member that never answers within the asker's wait; nothing is read after it
            tokio::time::sleep(wait).await;
        }
        next
    }
}

fn member() -> FleetTarget {
    crate::service::fleet_updater::pen_member_target("pen2", "node-box", "dev-box", "box")
}

fn config() -> FleetUpdaterConfig {
    FleetUpdaterConfig {
        per_host_timeout: Duration::from_secs(20),
        check_soft_budget: Duration::from_secs(20),
        member_wait: Duration::from_millis(200),
        member_ssh_budget: Duration::from_millis(400),
        ..FleetUpdaterConfig::default()
    }
}

fn updater(backend: Arc<Backend>, reader: Arc<Reader>) -> FleetUpdater {
    let updater = FleetUpdater::with_config(backend, config());
    updater.set_member_reader(reader);
    updater
}

/// The member's own report: its server (an update waits) and, unless still checking, a runtime.
fn report(platform: &str, still_checking: bool) -> MemberReport {
    let runtimes = if still_checking {
        Vec::new()
    } else {
        vec![FleetRuntimeUpdateEntry {
            id: "local:codex".into(),
            host: "local".into(),
            machine_label: "This machine".into(),
            runtime: "codex".into(),
            kind: FleetRuntimeKind::ProviderCli,
            open_codex_role: None,
            current_version: Some("0.1.0".into()),
            available_version: Some("0.2.0".into()),
            update_available: true,
            selectable: true,
            reason: None,
            migrate_from: None,
        }]
    };
    MemberReport::Answered(FleetUpdateCheckResult {
        checked_at: "2026-12-07T00:00:00Z".into(),
        checking_more: still_checking,
        app_and_servers: vec![FleetServerUpdateEntry {
            id: "local:server".into(),
            host: "local".into(),
            machine_label: "This machine".into(),
            platform: platform.into(),
            is_local: true,
            is_home: false,
            kind: FleetServerKind::HostServer,
            current_version: Some("0.1.0-nightly.20261207.3".into()),
            available_version: Some("0.1.0-nightly.20261207.4".into()),
            update_available: true,
            selectable: true,
            reason: None,
        }],
        runtimes,
        timed_out_hosts: Vec::new(),
        errors: Vec::new(),
        auto_update: Vec::new(),
    })
}

fn reason(known: FleetHostErrorReasonKnown) -> Option<FleetHostErrorReason> {
    Some(known.into())
}

#[tokio::test]
async fn a_windows_member_reports_itself_and_its_updates_say_to_update_there() {
    let backend = Backend::new(Ssh::Hangs);
    let reader = Reader::new(Some("windows"), vec![report("windows-x64", false)]);
    let started = std::time::Instant::now();
    let result = updater(backend.clone(), reader).check(true, None).await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(!result.checking_more);
    assert!(result.timed_out_hosts.is_empty(), "{result:?}");
    let server = &result.app_and_servers[0];
    assert_eq!(server.id, "dev-box:server");
    assert_eq!(server.host, "pen2-box");
    assert_eq!(server.machine_label, "box");
    assert!(!server.is_local && !server.selectable && server.update_available);
    assert_eq!(server.reason.as_deref(), Some(UPDATE_ON_MACHINE));
    assert_eq!(result.runtimes[0].id, "dev-box:codex");
    assert_eq!(
        result.runtimes[0].reason.as_deref(),
        Some(UPDATE_ON_MACHINE)
    );
    assert_eq!(result.errors.len(), 1, "{result:?}");
    assert_eq!(
        result.errors[0].reason,
        reason(FleetHostErrorReasonKnown::UpdateOnMachine)
    );
    assert!(result.errors[0].error.contains("open GOAT 2 on box"));
    // SSH is never tried on a machine known to run Windows.
    assert_eq!(backend.ssh_probes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_member_that_turns_out_to_be_windows_answers_without_waiting_for_ssh() {
    let backend = Backend::new(Ssh::Hangs);
    let reader = Reader::new(None, vec![report("windows-x64", false)]);
    let started = std::time::Instant::now();
    let result = updater(backend, reader).check(true, None).await;
    // The hung SSH probe is dropped as soon as the report names Windows.
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        result.app_and_servers[0].reason.as_deref(),
        Some(UPDATE_ON_MACHINE)
    );
}

#[tokio::test]
async fn a_member_still_probing_shows_its_server_and_is_asked_again_until_it_answers_in_full() {
    let backend = Backend::new(Ssh::Hangs);
    let reader = Reader::new(
        Some("windows"),
        vec![report("windows-x64", true), report("windows-x64", false)],
    );
    let updater = updater(backend, reader.clone());
    let first = updater.check(true, None).await;
    assert!(first.checking_more);
    assert!(first.timed_out_hosts.is_empty());
    assert_eq!(first.app_and_servers.len(), 1);
    assert!(first.runtimes.is_empty());
    assert!(
        first.errors.iter().any(
            |e| e.reason == reason(FleetHostErrorReasonKnown::StillChecking)
                && e.error.contains("still checking its runtimes")
        ),
        "{first:?}"
    );
    let second = updater.check(true, None).await;
    assert_eq!(reader.asks.load(Ordering::SeqCst), 2);
    assert!(!second.checking_more, "{second:?}");
    assert_eq!(second.runtimes.len(), 1);
    assert!(
        second
            .errors
            .iter()
            .all(|e| e.reason != reason(FleetHostErrorReasonKnown::StillChecking))
    );
    // A full answer is reused like any finished check.
    updater.check(true, None).await;
    assert_eq!(reader.asks.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_older_member_ssh_cannot_reach_says_to_update_it_there() {
    let backend = Backend::new(Ssh::Fails);
    let reader = Reader::new(None, vec![MemberReport::TooOld]);
    let result = updater(backend, reader).check(true, None).await;
    assert!(result.app_and_servers.is_empty());
    assert!(result.timed_out_hosts.is_empty());
    let error = &result.errors[0];
    assert_eq!(error.reason, reason(FleetHostErrorReasonKnown::HostTooOld));
    assert!(
        error.error.contains("box runs an older GOAT 2"),
        "{}",
        error.error
    );
    assert!(
        error.error.contains("Connection refused"),
        "{}",
        error.error
    );
    assert!(error.error.contains("goat2 update"), "{}", error.error);
}

#[tokio::test]
async fn a_relayed_member_that_does_not_answer_says_the_relay_may_be_slow() {
    let backend = Backend::new(Ssh::Hangs);
    let reader = Reader::new(None, vec![MemberReport::NoAnswer { relayed: true }]);
    let started = std::time::Instant::now();
    let result = updater(backend, reader).check(true, None).await;
    // Bounded by the member wait and the SSH budget, far below the per-machine bound.
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(result.timed_out_hosts, vec!["pen2-box".to_owned()]);
    let error = &result.errors[0];
    assert_eq!(error.reason, reason(FleetHostErrorReasonKnown::RelaySlow));
    assert!(error.error.contains("Pen relay"), "{}", error.error);
    assert!(
        !error.error.contains("did not answer in 20 s"),
        "{}",
        error.error
    );
}

/// A silent OpenCodex there is named, and it costs no other row.
#[tokio::test]
async fn a_member_reached_over_ssh_keeps_its_updates_selectable_here() {
    for (ssh, errors) in [(Ssh::Works, 0), (Ssh::SilentOpenCodex, 1)] {
        let reader = Reader::new(None, vec![report("linux-x64", false)]);
        let result = updater(Backend::new(ssh), reader).check(true, None).await;
        assert_eq!(result.errors.len(), errors, "{result:?}");
        let server = &result.app_and_servers[0];
        assert!(server.selectable && server.reason.is_none(), "{server:?}");
        let codex = &result.runtimes[0];
        assert!(codex.selectable && codex.reason.is_none(), "{codex:?}");
    }
}

#[tokio::test]
async fn a_member_ssh_cannot_reach_shows_its_own_rows_and_says_to_update_there() {
    let backend = Backend::new(Ssh::Fails);
    let reader = Reader::new(None, vec![report("linux-x64", false)]);
    let result = updater(backend, reader).check(true, None).await;
    assert_eq!(
        result.app_and_servers[0].reason.as_deref(),
        Some(UPDATE_ON_MACHINE)
    );
    let error = &result.errors[0];
    assert_eq!(
        error.reason,
        reason(FleetHostErrorReasonKnown::UpdateOnMachine)
    );
    assert!(
        error.error.contains("SSH did not reach it"),
        "{}",
        error.error
    );
}
/// Review R1 P2: SSH reads the server but its runtime check fails: the server stays updatable from
/// here and the member's own runtime rows still show.
#[tokio::test]
async fn a_member_whose_runtimes_ssh_cannot_check_shows_them_from_its_report() {
    let backend = Backend::new(Ssh::ServerOnly);
    let reader = Reader::new(None, vec![report("linux-x64", false)]);
    let result = updater(backend, reader).check(true, None).await;
    let server = &result.app_and_servers[0];
    assert_eq!(result.app_and_servers.len(), 1, "{result:?}");
    assert!(server.selectable && server.reason.is_none(), "{server:?}");
    assert_eq!(result.runtimes[0].id, "dev-box:codex");
    assert_eq!(
        result.runtimes[0].reason.as_deref(),
        Some(UPDATE_ON_MACHINE)
    );
    let error = &result.errors[0];
    assert_eq!(
        error.reason,
        reason(FleetHostErrorReasonKnown::UpdateOnMachine)
    );
    assert!(error.error.contains("sh: not found"), "{}", error.error);
}

/// This machine only: its server and one runtime, answered at once.
struct Here;

#[async_trait]
impl FleetBackend for Here {
    async fn discover_targets(&self, _: Option<&[String]>) -> Vec<FleetTarget> {
        vec![FleetTarget {
            id: "local".into(),
            host: "local".into(),
            machine_label: "This machine".into(),
            is_local: true,
            platform: "linux-x64".into(),
            aliases: vec!["local".into()],
        }]
    }
    async fn probe_server(&self, _: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "linux-x64".into(),
            current_version: Some("1.0.0".into()),
            available_version: Some("1.1.0".into()),
            selectable: true,
            reason: None,
        }])
    }
    async fn probe_runtimes(&self, _: &FleetTarget) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        Ok(vec![RuntimeProbeSnapshot {
            runtime: "codex".into(),
            kind: FleetRuntimeKind::ProviderCli,
            open_codex_role: None,
            current_version: Some("0.1.0".into()),
            available_version: Some("0.2.0".into()),
            selectable: true,
            reason: None,
            migrate_from: None,
        }])
    }
    async fn apply_server_update(
        &self,
        _: &FleetTarget,
        _: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        Err("unused".into())
    }
    async fn apply_runtime_update(
        &self,
        _: &FleetTarget,
        _: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        Err("unused".into())
    }
    async fn sync_opencodex(&self, _: &FleetTarget, _: OpenCodexRole) -> Result<u32, String> {
        Err("unused".into())
    }
}

/// Review R1 P2: answering another machine's ask never replaces the check this machine's own
/// applies read.
#[tokio::test]
async fn a_report_for_another_machine_leaves_the_checked_rows_applies_read() {
    let updater = FleetUpdater::with_config(Arc::new(Here), config());
    let checked = updater.check(true, None).await;
    assert_eq!(checked.runtimes.len(), 1);
    // Wait (bounded) until a later check would carry a later checkedAt (RFC 3339, whole seconds),
    // so a report that replaced the snapshot could not compare equal to it.
    let waited = std::time::Instant::now();
    while crate::util::now_rfc3339() == checked.checked_at {
        assert!(
            waited.elapsed() < Duration::from_secs(5),
            "the clock never moved on"
        );
        tokio::task::yield_now().await;
    }
    let report = updater.member_report(true).await;
    assert_eq!(report.runtimes.len(), 1, "{report:?}");
    assert_eq!(updater.last_check(), Some(checked));
}

#[tokio::test(start_paused = true)]
async fn no_route_never_starts_an_ssh_probe() {
    let backend = Backend::new(Ssh::NoRoute);
    let reader = Reader::new(None, vec![report("linux", false)]);
    let check = updater(backend.clone(), reader).check(true, None).await;
    assert_eq!(backend.ssh_probes.load(Ordering::SeqCst), 0);
    assert_eq!(
        check.errors[0].reason,
        reason(FleetHostErrorReasonKnown::UpdateOnMachine)
    );
    assert!(check.errors[0].error.contains("no SSH route"));
}
