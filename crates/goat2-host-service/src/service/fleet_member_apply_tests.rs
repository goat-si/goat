//! Pen members that apply their own updates over Pen (`fleet_update_apply`): their rows stay selectable here,
//! Windows included, and an apply sends each one its rows in one request, keyed back to this fleet.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::fleet_update::{
    FleetApplyItemResult, FleetApplyItemStatus, FleetHostErrorReasonKnown, FleetRuntimeKind,
    FleetRuntimeUpdateEntry, FleetServerKind, FleetServerUpdateEntry, FleetUpdateApplyResult,
    FleetUpdateCheckResult, OpenCodexRole,
};

use super::{MemberApply, MemberReader, MemberReport, UPDATE_ON_MACHINE};
use crate::service::fleet_updater::test_support::{
    MockFleetBackend, MockTargetBehavior, mk_target,
};
use crate::service::fleet_updater::{
    FleetTarget, FleetUpdater, FleetUpdaterConfig, RuntimeProbeSnapshot, ServerProbeSnapshot,
    pen_member_target,
};

fn member() -> FleetTarget {
    pen_member_target("pen2", "node-box", "dev-box", "box")
}

/// The member's host. `applies`: whether it advertises `fleet_update_apply`.
struct PenMember {
    platform: Option<String>,
    applies: bool,
    report: FleetUpdateCheckResult,
    /// Set once a report said it applies its own updates (as the real reader remembers it).
    known: AtomicBool,
    /// Each apply asked of it: (server ids, runtime ids).
    asked: Mutex<Vec<(Vec<String>, Vec<String>)>>,
    /// Its answer; None: every row it is sent is updated.
    answer: Mutex<Option<MemberApply>>,
    /// Records "member" in this trace when asked to apply.
    trace: Option<Arc<MockFleetBackend>>,
    /// Its first report waits (bounded) until this machine's SSH probe of it has started.
    wait_for_ssh: AtomicBool,
}

impl PenMember {
    fn new(platform: Option<&str>, applies: bool, report: FleetUpdateCheckResult) -> Arc<Self> {
        Self::traced(platform, applies, report, None)
    }

    fn traced(
        platform: Option<&str>,
        applies: bool,
        report: FleetUpdateCheckResult,
        trace: Option<Arc<MockFleetBackend>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            platform: platform.map(str::to_owned),
            applies,
            report,
            known: AtomicBool::new(false),
            asked: Mutex::new(Vec::new()),
            answer: Mutex::new(None),
            trace,
            wait_for_ssh: AtomicBool::new(false),
        })
    }

    fn asked(&self) -> Vec<(Vec<String>, Vec<String>)> {
        self.asked.lock().unwrap().clone()
    }
}

fn item(id: &str, status: FleetApplyItemStatus, error: Option<&str>) -> FleetApplyItemResult {
    FleetApplyItemResult {
        id: id.into(),
        host: "local".into(),
        target: id.split_once(':').map_or(id, |(_, t)| t).into(),
        status,
        from_version: Some("0.1.0".into()),
        to_version: (status == FleetApplyItemStatus::Updated).then(|| "0.2.0".into()),
        open_codex_role: None,
        error: error.map(str::to_owned),
        waiting: None,
    }
}

fn applied(servers: Vec<FleetApplyItemResult>, runtimes: Vec<FleetApplyItemResult>) -> MemberApply {
    MemberApply::Applied(FleetUpdateApplyResult {
        open_codex_order_enforced: true,
        succeeded: 0,
        failed: 0,
        skipped: 0,
        servers,
        runtimes,
    })
}

#[async_trait]
impl MemberReader for PenMember {
    fn platform(&self, _: &FleetTarget) -> Option<String> {
        self.platform.clone()
    }
    fn applies_itself(&self, _: &FleetTarget) -> bool {
        self.known.load(Ordering::SeqCst)
    }
    async fn report(&self, _: &FleetTarget, _: bool, _: Duration) -> MemberReport {
        // Never ready on the first poll: an SSH probe started beside this ask gets polled too.
        tokio::task::yield_now().await;
        if self.wait_for_ssh.load(Ordering::SeqCst) && !self.known.load(Ordering::SeqCst) {
            let backend = self.trace.as_ref().expect("a traced member");
            let started = std::time::Instant::now();
            while backend.probe_count("dev-box") == 0 {
                assert!(
                    started.elapsed() < Duration::from_secs(5),
                    "SSH never started"
                );
                tokio::task::yield_now().await;
            }
        }
        if self.applies {
            self.known.store(true, Ordering::SeqCst);
            MemberReport::AppliesItself(self.report.clone())
        } else {
            MemberReport::Answered(self.report.clone())
        }
    }
    async fn apply(
        &self,
        target: &FleetTarget,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        _: Duration,
        _force: bool,
    ) -> MemberApply {
        assert_eq!(target.id, "dev-box");
        if let Some(trace) = &self.trace {
            trace.record_trace("member".into());
        }
        self.asked
            .lock()
            .unwrap()
            .push((server_ids.clone(), runtime_ids.clone()));
        if let Some(answer) = self.answer.lock().unwrap().clone() {
            return answer;
        }
        let ok = |ids: &[String]| {
            ids.iter()
                .map(|id| item(id, FleetApplyItemStatus::Updated, None))
                .collect()
        };
        applied(ok(&server_ids), ok(&runtime_ids))
    }
}

fn server_row(kind: FleetServerKind, platform: &str) -> FleetServerUpdateEntry {
    let desktop = kind == FleetServerKind::DesktopApp;
    FleetServerUpdateEntry {
        id: if desktop {
            "local:desktop"
        } else {
            "local:server"
        }
        .into(),
        host: "local".into(),
        machine_label: "This machine".into(),
        platform: platform.into(),
        is_local: true,
        is_home: false,
        kind,
        current_version: Some("goat2-v0.1.0-nightly.20261207.5".into()),
        available_version: (!desktop).then(|| "goat2-v0.1.0-nightly.20261208.1".into()),
        update_available: !desktop,
        selectable: !desktop,
        reason: desktop.then(|| "managed by desktop app updater".into()),
    }
}

fn runtime_row(runtime: &str, role: Option<OpenCodexRole>) -> FleetRuntimeUpdateEntry {
    FleetRuntimeUpdateEntry {
        id: format!("local:{runtime}"),
        host: "local".into(),
        machine_label: "This machine".into(),
        runtime: runtime.into(),
        kind: if role.is_some() {
            FleetRuntimeKind::Opencodex
        } else {
            FleetRuntimeKind::ProviderCli
        },
        open_codex_role: role,
        current_version: Some("0.1.0".into()),
        available_version: Some("0.2.0".into()),
        update_available: true,
        selectable: true,
        reason: None,
        migrate_from: None,
    }
}

/// A Windows desktop machine's own report: its desktop app (the app updates it), its server and codex.
fn windows_desktop() -> FleetUpdateCheckResult {
    FleetUpdateCheckResult {
        checked_at: "2026-12-08T00:00:00Z".into(),
        checking_more: false,
        app_and_servers: vec![
            server_row(FleetServerKind::DesktopApp, "windows-x64"),
            server_row(FleetServerKind::HostServer, "windows-x64"),
        ],
        runtimes: vec![runtime_row("codex", None)],
        timed_out_hosts: Vec::new(),
        errors: Vec::new(),
        auto_update: Vec::new(),
    }
}

fn headless(runtimes: Vec<FleetRuntimeUpdateEntry>) -> FleetUpdateCheckResult {
    FleetUpdateCheckResult {
        app_and_servers: vec![server_row(FleetServerKind::HostServer, "linux-x64")],
        runtimes,
        ..windows_desktop()
    }
}

/// SSH to the member never answers (Windows has no sh; a hung connection otherwise).
fn ssh_hangs() -> MockTargetBehavior {
    MockTargetBehavior {
        target: member(),
        servers: Err("unused".into()),
        runtimes: Err("unused".into()),
        probe_delay: None,
        hang_probe: true,
    }
}

fn local(
    servers: Vec<ServerProbeSnapshot>,
    runtimes: Vec<RuntimeProbeSnapshot>,
) -> MockTargetBehavior {
    MockTargetBehavior {
        target: mk_target("local", "local", "This machine", true, &["local"]),
        servers: Ok(servers),
        runtimes: Ok(runtimes),
        probe_delay: None,
        hang_probe: false,
    }
}

fn updater(backend: Arc<MockFleetBackend>, reader: Arc<PenMember>) -> FleetUpdater {
    let updater = FleetUpdater::with_config(
        backend,
        FleetUpdaterConfig {
            per_host_timeout: Duration::from_secs(20),
            check_soft_budget: Duration::from_secs(20),
            member_wait: Duration::from_secs(5),
            member_ssh_budget: Duration::from_millis(400),
            ..FleetUpdaterConfig::default()
        },
    );
    updater.set_member_reader(reader);
    updater
}

fn find<'a>(items: &'a [FleetApplyItemResult], id: &str) -> &'a FleetApplyItemResult {
    items
        .iter()
        .find(|i| i.id == id)
        .unwrap_or_else(|| panic!("no result for {id}: {items:?}"))
}

fn local_current() -> MockTargetBehavior {
    local(
        vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "darwin-arm64".into(),
            current_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
            selectable: false,
            reason: Some("up_to_date".into()),
        }],
        Vec::new(),
    )
}

#[tokio::test]
async fn a_windows_member_that_applies_itself_is_selectable_and_updated_over_pen() {
    let backend = Arc::new(MockFleetBackend::new(vec![local_current(), ssh_hangs()]));
    let reader = PenMember::new(Some("windows"), true, windows_desktop());
    let updater = updater(backend.clone(), reader.clone());

    let checked = updater.check(true, None).await;
    let server = checked
        .app_and_servers
        .iter()
        .find(|e| e.id == "dev-box:server")
        .unwrap_or_else(|| panic!("{checked:?}"));
    assert_eq!(server.host, "pen2-box");
    assert_eq!(server.machine_label, "box");
    assert!(!server.is_local);
    assert!(server.selectable && server.reason.is_none(), "{server:?}");
    // The member's own refusal stays: its desktop app is updated by the app.
    let desktop = checked
        .app_and_servers
        .iter()
        .find(|e| e.id == "dev-box:desktop")
        .unwrap_or_else(|| panic!("{checked:?}"));
    assert!(!desktop.selectable);
    assert_eq!(
        desktop.reason.as_deref(),
        Some("managed by desktop app updater")
    );
    let codex = &checked.runtimes[0];
    assert_eq!(codex.id, "dev-box:codex");
    assert!(codex.selectable && codex.reason.as_deref() != Some(UPDATE_ON_MACHINE));
    assert!(
        checked
            .errors
            .iter()
            .all(|e| e.reason != Some(FleetHostErrorReasonKnown::UpdateOnMachine.into())),
        "{checked:?}"
    );
    assert_eq!(
        backend.probe_count("dev-box"),
        0,
        "SSH is never tried on Windows"
    );

    let result = updater
        .apply(
            vec!["dev-box:server".into(), "dev-box:desktop".into()],
            vec!["dev-box:codex".into()],
        )
        .await;
    // One request with the member's own ids; the desktop app row is never sent.
    assert_eq!(
        reader.asked(),
        vec![(
            vec!["local:server".to_owned()],
            vec!["local:codex".to_owned()]
        )]
    );
    let server = find(&result.servers, "dev-box:server");
    assert_eq!(server.status, FleetApplyItemStatus::Updated);
    assert_eq!(server.host, "pen2-box");
    let codex = find(&result.runtimes, "dev-box:codex");
    assert_eq!(codex.status, FleetApplyItemStatus::Updated);
    assert_eq!(codex.host, "pen2-box");
    assert_eq!(
        find(&result.servers, "dev-box:desktop").status,
        FleetApplyItemStatus::Failed
    );
    assert_eq!((result.succeeded, result.failed), (2, 1));
    // Nothing ran here or over SSH.
    assert!(backend.trace().is_empty(), "{:?}", backend.trace());
}

#[tokio::test]
async fn an_older_windows_member_still_says_to_update_there_and_is_never_sent_an_apply() {
    let backend = Arc::new(MockFleetBackend::new(vec![ssh_hangs()]));
    let reader = PenMember::new(Some("windows"), false, windows_desktop());
    let updater = updater(backend.clone(), reader.clone());

    let checked = updater.check(true, None).await;
    let server = checked
        .app_and_servers
        .iter()
        .find(|e| e.id == "dev-box:server")
        .unwrap_or_else(|| panic!("{checked:?}"));
    assert!(!server.selectable);
    assert_eq!(server.reason.as_deref(), Some(UPDATE_ON_MACHINE));
    assert!(
        checked
            .errors
            .iter()
            .any(|e| e.reason == Some(FleetHostErrorReasonKnown::UpdateOnMachine.into())),
        "{checked:?}"
    );

    let result = updater
        .apply(vec!["dev-box:server".into()], vec!["dev-box:codex".into()])
        .await;
    assert!(reader.asked().is_empty());
    assert_eq!(result.failed, 2, "{result:?}");
    assert!(backend.trace().is_empty(), "{:?}", backend.trace());
}

#[tokio::test]
async fn a_member_known_to_apply_itself_is_not_probed_over_ssh_again() {
    let backend = Arc::new(MockFleetBackend::new(vec![ssh_hangs()]));
    let reader = PenMember::traced(
        None,
        true,
        headless(vec![runtime_row("codex", None)]),
        Some(backend.clone()),
    );
    reader.wait_for_ssh.store(true, Ordering::SeqCst);
    let updater = updater(backend.clone(), reader);

    let started = std::time::Instant::now();
    let first = updater.check(true, None).await;
    // The hung SSH probe started beside the first report is dropped as soon as the report arrives.
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(first.errors.is_empty(), "{first:?}");
    assert!(first.app_and_servers[0].selectable);
    let probes = backend.probe_count("dev-box");
    assert_eq!(probes, 1, "the first check tries SSH beside the report");

    let again = updater.check_with_force(true, None, true).await;
    assert!(again.errors.is_empty(), "{again:?}");
    assert_eq!(
        backend.probe_count("dev-box"),
        probes,
        "SSH was tried again"
    );
}

#[tokio::test]
async fn a_member_apply_failure_says_what_happened_on_each_row() {
    let backend = Arc::new(MockFleetBackend::new(vec![local_current(), ssh_hangs()]));
    let reader = PenMember::new(Some("windows"), true, windows_desktop());
    let updater = updater(backend, reader.clone());
    updater.check(true, None).await;
    let apply = || updater.apply(vec!["dev-box:server".into()], vec!["dev-box:codex".into()]);

    // Part of it failed there.
    *reader.answer.lock().unwrap() = Some(applied(
        vec![item("local:server", FleetApplyItemStatus::Updated, None)],
        vec![item(
            "LOCAL:codex",
            FleetApplyItemStatus::Failed,
            Some("npm: EACCES"),
        )],
    ));
    let result = apply().await;
    assert_eq!(
        find(&result.servers, "dev-box:server").status,
        FleetApplyItemStatus::Updated
    );
    let codex = find(&result.runtimes, "dev-box:codex");
    assert_eq!(codex.status, FleetApplyItemStatus::Failed);
    assert_eq!(codex.error.as_deref(), Some("npm: EACCES"));
    assert_eq!((result.succeeded, result.failed), (1, 1));

    // It answered without one row.
    *reader.answer.lock().unwrap() = Some(applied(
        vec![item("local:server", FleetApplyItemStatus::Updated, None)],
        Vec::new(),
    ));
    let result = apply().await;
    let codex = find(&result.runtimes, "dev-box:codex");
    assert_eq!(codex.status, FleetApplyItemStatus::Failed);
    assert!(
        codex.error.as_deref().unwrap().contains("without a result"),
        "{codex:?}"
    );

    // It refused before anything ran.
    *reader.answer.lock().unwrap() = Some(MemberApply::NotRun("it refused: not_allowed".into()));
    let result = apply().await;
    for row in result.servers.iter().chain(&result.runtimes) {
        assert_eq!(row.status, FleetApplyItemStatus::Failed);
        assert_eq!(
            row.error.as_deref(),
            Some("box did not update: it refused: not_allowed")
        );
    }

    // The request went out and no answer came back.
    *reader.answer.lock().unwrap() = Some(MemberApply::Unknown("the answer was lost".into()));
    let result = apply().await;
    for row in result.servers.iter().chain(&result.runtimes) {
        assert_eq!(row.status, FleetApplyItemStatus::Failed);
        let error = row.error.as_deref().unwrap();
        assert!(
            error.contains("the answer was lost") && error.contains("may still have run"),
            "{error}"
        );
    }
    assert_eq!(reader.asked().len(), 4);
}

fn ocx_home() -> RuntimeProbeSnapshot {
    RuntimeProbeSnapshot {
        runtime: "opencodex".into(),
        kind: FleetRuntimeKind::Opencodex,
        open_codex_role: Some(OpenCodexRole::Home),
        current_version: Some("0.1.0".into()),
        available_version: Some("0.2.0".into()),
        selectable: true,
        reason: None,
        migrate_from: None,
    }
}

/// The fleet's order holds across members: an OpenCodex Child on a member goes after this machine's Home, and is
/// skipped (never sent) when the Home failed; the member's other rows still go.
#[tokio::test]
async fn a_member_opencodex_child_waits_for_the_home_and_is_skipped_when_it_fails() {
    for home_fails in [false, true] {
        let backend = Arc::new(MockFleetBackend::new(vec![
            local(Vec::new(), vec![ocx_home()]),
            ssh_hangs(),
        ]));
        if home_fails {
            backend.set_runtime_outcome("local:opencodex", Err("home broke".into()));
        }
        let reader = PenMember::traced(
            Some("windows"),
            true,
            headless(vec![
                runtime_row("codex", None),
                runtime_row("opencodex", Some(OpenCodexRole::Child)),
            ]),
            Some(backend.clone()),
        );
        let updater = updater(backend.clone(), reader.clone());
        updater.check(true, None).await;
        let result = updater
            .apply(
                Vec::new(),
                vec![
                    "dev-box:opencodex".into(),
                    "local:opencodex".into(),
                    "dev-box:codex".into(),
                ],
            )
            .await;
        let child = find(&result.runtimes, "dev-box:opencodex");
        if home_fails {
            assert_eq!(child.status, FleetApplyItemStatus::Skipped, "{child:?}");
            assert!(
                child.error.as_deref().unwrap().contains("home broke"),
                "{child:?}"
            );
            assert_eq!(
                reader.asked(),
                vec![(Vec::new(), vec!["local:codex".to_owned()])]
            );
        } else {
            assert_eq!(child.status, FleetApplyItemStatus::Updated, "{child:?}");
            assert_eq!(
                reader.asked(),
                vec![(
                    Vec::new(),
                    vec!["local:opencodex".to_owned(), "local:codex".to_owned()]
                )]
            );
            let trace = backend.trace();
            let home_done = trace.iter().position(|e| e == "finish:local:opencodex");
            let member = trace.iter().position(|e| e == "member");
            assert!(home_done < member && home_done.is_some(), "{trace:?}");
        }
    }
}

/// A member's server that is not a Hub goes after the Hubs, and is skipped (never sent) when a Hub failed.
#[tokio::test]
async fn a_member_child_server_is_skipped_when_the_hub_failed() {
    for hub_fails in [true, false] {
        member_child_server_after_hub(hub_fails).await;
    }
}

/// `hub_fails`: this machine's own server (the Hub) fails; else it is staged and restarts after the apply, so its
/// child still waits (audit R1 P1: a staged Hub is not on its new version yet).
async fn member_child_server_after_hub(hub_fails: bool) {
    let desktop = ServerProbeSnapshot {
        kind: FleetServerKind::DesktopApp,
        platform: "darwin-arm64".into(),
        current_version: Some("1.0.0".into()),
        available_version: None,
        selectable: false,
        reason: Some("managed by desktop app updater".into()),
    };
    let server = ServerProbeSnapshot {
        kind: FleetServerKind::HostServer,
        platform: "darwin-arm64".into(),
        current_version: Some("goat2-v0.1.0-nightly.20261207.5".into()),
        available_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
        selectable: true,
        reason: None,
    };
    let backend = Arc::new(MockFleetBackend::new(vec![
        local(vec![desktop, server], Vec::new()),
        ssh_hangs(),
    ]));
    if hub_fails {
        backend.set_server_outcome("local:server", Err("download failed".into()));
    }
    let reader = PenMember::new(Some("windows"), true, headless(Vec::new()));
    let updater = updater(backend, reader.clone());
    updater.check(true, None).await;
    let result = updater
        .apply(
            vec!["local:server".into(), "dev-box:server".into()],
            Vec::new(),
        )
        .await;
    let member = find(&result.servers, "dev-box:server");
    assert_eq!(member.status, FleetApplyItemStatus::Skipped, "{member:?}");
    let why = if hub_fails {
        "download failed"
    } else {
        "restarts onto its new server"
    };
    assert!(member.error.as_deref().unwrap().contains(why), "{member:?}");
    let hub = find(&result.servers, "local:server");
    assert_eq!(
        hub.status,
        if hub_fails {
            FleetApplyItemStatus::Failed
        } else {
            FleetApplyItemStatus::Updated
        }
    );
    assert!(reader.asked().is_empty());
}

/// Multi-member Pen reader keyed by `target.id`, recording each member apply in execution order.
/// One recorded member apply: target id, selected server ids, selected runtime ids.
type AskedApply = (String, Vec<String>, Vec<String>);

struct MultiPenMembers {
    reports: std::collections::HashMap<String, FleetUpdateCheckResult>,
    /// Optional per-member custom answer override.
    answers: Mutex<std::collections::HashMap<String, MemberApply>>,
    /// Sequence of `(target_id, server_ids, runtime_ids)` in the order each member was asked.
    asked: Mutex<Vec<AskedApply>>,
}

impl MultiPenMembers {
    fn new(reports: Vec<(&str, FleetUpdateCheckResult)>) -> Arc<Self> {
        Arc::new(Self {
            reports: reports
                .into_iter()
                .map(|(id, report)| (id.to_owned(), report))
                .collect(),
            answers: Mutex::new(std::collections::HashMap::new()),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn set_answer(&self, target_id: &str, answer: MemberApply) {
        self.answers
            .lock()
            .unwrap()
            .insert(target_id.to_owned(), answer);
    }

    fn asked(&self) -> Vec<AskedApply> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl MemberReader for MultiPenMembers {
    fn platform(&self, target: &FleetTarget) -> Option<String> {
        self.reports
            .get(&target.id)
            .and_then(|r| r.app_and_servers.first().map(|s| s.platform.clone()))
    }

    fn applies_itself(&self, target: &FleetTarget) -> bool {
        self.reports.contains_key(&target.id)
    }

    async fn report(&self, target: &FleetTarget, _: bool, _: Duration) -> MemberReport {
        match self.reports.get(&target.id) {
            Some(report) => MemberReport::AppliesItself(report.clone()),
            None => MemberReport::NotMember,
        }
    }

    async fn apply(
        &self,
        target: &FleetTarget,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        _: Duration,
        _force: bool,
    ) -> MemberApply {
        self.asked.lock().unwrap().push((
            target.id.clone(),
            server_ids.clone(),
            runtime_ids.clone(),
        ));
        if let Some(answer) = self.answers.lock().unwrap().get(&target.id).cloned() {
            return answer;
        }
        let ok = |ids: &[String]| {
            ids.iter()
                .map(|id| item(id, FleetApplyItemStatus::Updated, None))
                .collect()
        };
        applied(ok(&server_ids), ok(&runtime_ids))
    }
}

fn server_row_versions(
    kind: FleetServerKind,
    platform: &str,
    current: &str,
    available: Option<&str>,
) -> FleetServerUpdateEntry {
    let desktop = kind == FleetServerKind::DesktopApp;
    FleetServerUpdateEntry {
        id: if desktop {
            "local:desktop"
        } else {
            "local:server"
        }
        .into(),
        host: "local".into(),
        machine_label: "This machine".into(),
        platform: platform.into(),
        is_local: true,
        is_home: false,
        kind,
        current_version: Some(current.into()),
        available_version: available.map(str::to_owned),
        update_available: available.is_some_and(|a| a != current) && !desktop,
        selectable: available.is_some_and(|a| a != current) && !desktop,
        reason: desktop.then(|| "managed by desktop app updater".into()),
    }
}

/// Production regression: when this machine (`local`) is the Pen Hub and already up to date, a remote
/// Pen peer that runs OpenCodex `Home` AND reports a stale `DesktopApp` row is NOT a GOAT server Hub.
/// Updating that peer's server over Pen (which stages a restart) must NOT block sibling remote servers.
#[tokio::test]
async fn remote_opencodex_home_and_desktop_app_member_does_not_block_sibling_child_servers() {
    let mac_studio = pen_member_target("goat2-pen", "node-mac-studio", "mac-studio", "mac-studio");
    let cc_01 = pen_member_target("goat2-pen", "node-cc-01", "cc-01", "cc-01");
    let lidge = pen_member_target("goat2-pen", "node-lidge", "lidge", "lidge");
    let cc_03 = pen_member_target("goat2-pen", "node-cc-03", "cc-03", "cc-03");

    let local_hub = local(
        vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "darwin-arm64".into(),
            current_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
            selectable: false,
            reason: Some("up_to_date".into()),
        }],
        Vec::new(),
    );
    let ssh_unused = |target: FleetTarget| MockTargetBehavior {
        target,
        servers: Err("unused".into()),
        runtimes: Err("unused".into()),
        probe_delay: None,
        hang_probe: true,
    };
    let cc_03_ssh = MockTargetBehavior {
        target: cc_03,
        servers: Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "linux-x64".into(),
            current_version: Some("goat2-v0.1.0-nightly.20261208.2".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
            selectable: true,
            reason: None,
        }]),
        runtimes: Ok(Vec::new()),
        probe_delay: None,
        hang_probe: false,
    };

    let mac_studio_report = FleetUpdateCheckResult {
        checked_at: "2026-12-09T00:30:00Z".into(),
        checking_more: false,
        app_and_servers: vec![
            server_row_versions(
                FleetServerKind::DesktopApp,
                "darwin-arm64",
                "0.1.0-nightly.20261205.6",
                None,
            ),
            server_row_versions(
                FleetServerKind::HostServer,
                "darwin-arm64",
                "goat2-v0.1.0-nightly.20261208.2",
                Some("goat2-v0.1.0-nightly.20261208.3"),
            ),
        ],
        runtimes: vec![runtime_row("opencodex", Some(OpenCodexRole::Home))],
        timed_out_hosts: Vec::new(),
        errors: Vec::new(),
        auto_update: Vec::new(),
    };
    let sibling_report = |platform: &str| FleetUpdateCheckResult {
        checked_at: "2026-12-09T00:30:00Z".into(),
        checking_more: false,
        app_and_servers: vec![server_row_versions(
            FleetServerKind::HostServer,
            platform,
            "goat2-v0.1.0-nightly.20261208.2",
            Some("goat2-v0.1.0-nightly.20261208.3"),
        )],
        runtimes: vec![runtime_row("opencodex", Some(OpenCodexRole::Child))],
        timed_out_hosts: Vec::new(),
        errors: Vec::new(),
        auto_update: Vec::new(),
    };

    let backend = Arc::new(MockFleetBackend::new(vec![
        local_hub,
        ssh_unused(mac_studio),
        ssh_unused(cc_01),
        ssh_unused(lidge),
        cc_03_ssh,
    ]));
    let reader = MultiPenMembers::new(vec![
        ("mac-studio", mac_studio_report),
        ("cc-01", sibling_report("linux-x64")),
        ("lidge", sibling_report("windows-x64")),
    ]);
    let fleet = FleetUpdater::with_config(
        backend.clone(),
        FleetUpdaterConfig {
            per_host_timeout: Duration::from_secs(20),
            check_soft_budget: Duration::from_secs(20),
            member_wait: Duration::from_secs(5),
            member_ssh_budget: Duration::from_millis(400),
            ..FleetUpdaterConfig::default()
        },
    );
    fleet.set_member_reader(reader.clone());

    fleet.check(true, None).await;
    let res = fleet
        .apply(
            vec![
                "mac-studio:server".into(),
                "cc-01:server".into(),
                "lidge:server".into(),
                "cc-03:server".into(),
            ],
            Vec::new(),
        )
        .await;

    assert_eq!(
        (res.succeeded, res.failed, res.skipped),
        (4, 0, 0),
        "all 4 remote servers must update in one pass without mac-studio blocking siblings: {res:?}"
    );
    for id in [
        "mac-studio:server",
        "cc-01:server",
        "lidge:server",
        "cc-03:server",
    ] {
        assert_eq!(
            find(&res.servers, id).status,
            FleetApplyItemStatus::Updated,
            "{res:?}"
        );
    }
    assert_eq!(backend.trace(), vec!["server:cc-03:server"]);
}

/// Separating GOAT server Hub from OpenCodex Home must preserve strict OpenCodex Home-before-Child
/// ordering when remote members apply both servers and OpenCodex runtimes together.
#[tokio::test]
async fn remote_opencodex_home_still_precedes_opencodex_child_when_both_update_with_servers() {
    for home_fails in [false, true] {
        let mac_studio =
            pen_member_target("goat2-pen", "node-mac-studio", "mac-studio", "mac-studio");
        let cc_01 = pen_member_target("goat2-pen", "node-cc-01", "cc-01", "cc-01");
        let lidge = pen_member_target("goat2-pen", "node-lidge", "lidge", "lidge");

        let local_hub = local(
            vec![ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform: "darwin-arm64".into(),
                current_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
                available_version: Some("goat2-v0.1.0-nightly.20261208.3".into()),
                selectable: false,
                reason: Some("up_to_date".into()),
            }],
            Vec::new(),
        );
        let ssh_unused = |target: FleetTarget| MockTargetBehavior {
            target,
            servers: Err("unused".into()),
            runtimes: Err("unused".into()),
            probe_delay: None,
            hang_probe: true,
        };
        let mac_studio_report = FleetUpdateCheckResult {
            checked_at: "2026-12-09T00:30:00Z".into(),
            checking_more: false,
            app_and_servers: vec![server_row_versions(
                FleetServerKind::HostServer,
                "darwin-arm64",
                "goat2-v0.1.0-nightly.20261208.2",
                Some("goat2-v0.1.0-nightly.20261208.3"),
            )],
            runtimes: vec![runtime_row("opencodex", Some(OpenCodexRole::Home))],
            timed_out_hosts: Vec::new(),
            errors: Vec::new(),
            auto_update: Vec::new(),
        };
        let cc_01_report = FleetUpdateCheckResult {
            checked_at: "2026-12-09T00:30:00Z".into(),
            checking_more: false,
            app_and_servers: vec![server_row_versions(
                FleetServerKind::HostServer,
                "linux-x64",
                "goat2-v0.1.0-nightly.20261208.2",
                Some("goat2-v0.1.0-nightly.20261208.3"),
            )],
            runtimes: vec![runtime_row("opencodex", Some(OpenCodexRole::Child))],
            timed_out_hosts: Vec::new(),
            errors: Vec::new(),
            auto_update: Vec::new(),
        };
        let lidge_report = FleetUpdateCheckResult {
            checked_at: "2026-12-09T00:30:00Z".into(),
            checking_more: false,
            app_and_servers: vec![server_row_versions(
                FleetServerKind::HostServer,
                "windows-x64",
                "goat2-v0.1.0-nightly.20261208.2",
                Some("goat2-v0.1.0-nightly.20261208.3"),
            )],
            runtimes: Vec::new(),
            timed_out_hosts: Vec::new(),
            errors: Vec::new(),
            auto_update: Vec::new(),
        };

        let backend = Arc::new(MockFleetBackend::new(vec![
            local_hub,
            ssh_unused(mac_studio),
            ssh_unused(cc_01),
            ssh_unused(lidge),
        ]));
        let reader = MultiPenMembers::new(vec![
            ("mac-studio", mac_studio_report),
            ("cc-01", cc_01_report),
            ("lidge", lidge_report),
        ]);
        if home_fails {
            reader.set_answer(
                "mac-studio",
                applied(
                    vec![item("local:server", FleetApplyItemStatus::Updated, None)],
                    vec![item(
                        "local:opencodex",
                        FleetApplyItemStatus::Failed,
                        Some("home ocx install failed"),
                    )],
                ),
            );
        }
        let fleet = FleetUpdater::with_config(
            backend,
            FleetUpdaterConfig {
                per_host_timeout: Duration::from_secs(20),
                check_soft_budget: Duration::from_secs(20),
                member_wait: Duration::from_secs(5),
                member_ssh_budget: Duration::from_millis(400),
                ..FleetUpdaterConfig::default()
            },
        );
        fleet.set_member_reader(reader.clone());

        fleet.check(true, None).await;
        let res = fleet
            .apply(
                vec![
                    "cc-01:server".into(),
                    "mac-studio:server".into(),
                    "lidge:server".into(),
                ],
                vec!["cc-01:opencodex".into(), "mac-studio:opencodex".into()],
            )
            .await;

        // All 3 remote servers must update regardless of OpenCodex Home outcome.
        for id in ["mac-studio:server", "cc-01:server", "lidge:server"] {
            assert_eq!(
                find(&res.servers, id).status,
                FleetApplyItemStatus::Updated,
                "home_fails={home_fails} res={res:?}"
            );
        }
        let asked = reader.asked();
        let home_pos = asked
            .iter()
            .position(|(id, _, _)| id == "mac-studio")
            .expect("mac-studio asked");
        let child_pos = asked
            .iter()
            .position(|(id, _, _)| id == "cc-01")
            .expect("cc-01 asked");
        assert!(
            home_pos < child_pos,
            "OpenCodex Home must run strictly before OpenCodex Child: {asked:?}"
        );
        let child_ocx = find(&res.runtimes, "cc-01:opencodex");
        if home_fails {
            assert_eq!(
                child_ocx.status,
                FleetApplyItemStatus::Skipped,
                "{child_ocx:?}"
            );
            assert!(
                asked[child_pos].2.is_empty(),
                "failed Home must prevent sending OpenCodex Child to cc-01: {asked:?}"
            );
        } else {
            assert_eq!(
                child_ocx.status,
                FleetApplyItemStatus::Updated,
                "{child_ocx:?}"
            );
            assert_eq!(asked[child_pos].2, vec!["local:opencodex".to_owned()]);
        }
    }
}

/// #4750: a member too old to hold its own threads is not sent an unforced apply (the host-core Pen side answers
/// Waiting); its rows wait as activity unknown and say why, and nothing ran there.
#[tokio::test]
async fn a_member_that_cannot_wait_for_its_threads_leaves_an_unforced_apply_waiting() {
    let backend = Arc::new(MockFleetBackend::new(vec![local_current(), ssh_hangs()]));
    let reader = PenMember::new(Some("windows"), true, windows_desktop());
    let updater = updater(backend, reader.clone());
    updater.check(true, None).await;
    *reader.answer.lock().unwrap() = Some(MemberApply::Waiting(
        "runs an older GOAT 2 that cannot wait for its threads during an update".into(),
    ));
    let result = updater
        .apply(vec!["dev-box:server".into()], vec!["dev-box:codex".into()])
        .await;
    for item in result.servers.iter().chain(&result.runtimes) {
        assert_eq!(item.status, FleetApplyItemStatus::Skipped, "{item:?}");
        assert_eq!(
            item.waiting.as_ref().map(|w| w.reason.as_str()),
            Some("activity_unknown"),
            "{item:?}"
        );
        assert!(
            item.error.as_deref().unwrap_or("").contains("older GOAT 2"),
            "{item:?}"
        );
    }
    assert_eq!((result.succeeded, result.failed, result.skipped), (0, 0, 2));
}
/// A member that also carries an OpenCodex Child row is updated in the late phase. Its server, skipped
/// because this Hub restarts onto its new server, is recorded for after that restart like any other
/// Child server (#4768), so the restarted Hub updates it.
#[tokio::test]
async fn a_member_server_with_an_opencodex_child_is_recorded_for_after_the_hub_restart() {
    let server = ServerProbeSnapshot {
        kind: FleetServerKind::HostServer,
        platform: "darwin-arm64".into(),
        current_version: Some("goat2-v0.1.0-nightly.20261207.5".into()),
        available_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
        selectable: true,
        reason: None,
    };
    let mut home = ocx_home();
    home.current_version.clone_from(&home.available_version);
    let backend = Arc::new(MockFleetBackend::new(vec![
        local(vec![server], vec![home]),
        ssh_hangs(),
    ]));
    let reader = PenMember::new(
        Some("windows"),
        true,
        headless(vec![runtime_row("opencodex", Some(OpenCodexRole::Child))]),
    );
    let updater = updater(backend, reader.clone());
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("fleet-rollout.json");
    updater.set_rollout_journal(journal.clone());
    updater.check(true, None).await;
    let result = updater
        .apply(
            vec!["local:server".into(), "dev-box:server".into()],
            vec!["dev-box:opencodex".into()],
        )
        .await;
    let member = find(&result.servers, "dev-box:server");
    assert_eq!(member.status, FleetApplyItemStatus::Skipped, "{member:?}");
    assert!(
        member
            .error
            .as_deref()
            .unwrap()
            .contains("restarts onto its new server"),
        "{member:?}"
    );
    let recorded: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&journal)
            .expect("the skipped member server was not recorded for after the Hub restart"),
    )
    .unwrap();
    let ids: Vec<&str> = recorded["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| child["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["dev-box:server"]);
}
