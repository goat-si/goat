//! #4264: the Update dialog said "desktop-7ita50e did not answer in 30 s" for a reachable Windows machine: this host
//! probed it with POSIX shell scripts over SSH, which a Windows machine never answers, and its own runtime probe can
//! take long there. Now the member's own host answers over Pen with what it already knows (its server) at once, keeps
//! probing its runtimes, and the next check gets them. It also applies its own updates over Pen, so its rows stay
//! selectable (fleet_update_apply.rs; an older member's updates say to update on that machine).

use super::*;

use super::fleet_update_apply::{Asker, check, local_target};
use goat2_contracts::{
    FleetHostErrorReasonKnown, FleetRuntimeKind, FleetRuntimeUpdateEntry, FleetServerKind,
    FleetServerUpdateEntry, OpenCodexRole,
};
use goat2_host::service::fleet_updater::{
    ApplyStepOutcome, FleetBackend, FleetTarget, FleetUpdater, FleetUpdaterConfig,
    RuntimeProbeSnapshot, ServerProbeSnapshot,
};

/// peer-b, a Windows machine whose runtime probe runs until the test lets it finish.
#[derive(Default)]
struct SlowOwnerBackend {
    probe_started: tokio::sync::Notify,
    started: std::sync::atomic::AtomicBool,
    finish: tokio::sync::Notify,
    finished: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl FleetBackend for SlowOwnerBackend {
    async fn discover_targets(&self, _: Option<&[String]>) -> Vec<FleetTarget> {
        vec![local_target()]
    }
    async fn probe_server(&self, _: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "windows-x64".into(),
            current_version: Some("0.1.0-nightly.20261207.3".into()),
            available_version: Some("0.1.0-nightly.20261207.4".into()),
            selectable: true,
            reason: None,
        }])
    }
    async fn probe_runtimes(&self, _: &FleetTarget) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        use std::sync::atomic::Ordering;
        self.started.store(true, Ordering::SeqCst);
        self.probe_started.notify_waiters();
        let finish = self.finish.notified();
        if !self.finished.load(Ordering::SeqCst) {
            finish.await;
        }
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

#[tokio::test]
async fn a_slow_windows_member_answers_with_its_server_at_once_and_its_runtimes_on_the_next_check()
{
    use std::sync::atomic::Ordering;
    let (a, b) = linked_pair().await;
    b.access.set_member_role("peer-a", PeerRole::Peer);
    let owner = Arc::new(SlowOwnerBackend::default());
    b.host.set_fleet_updater(Arc::new(FleetUpdater::with_config(
        owner.clone(),
        FleetUpdaterConfig {
            report_within: Duration::from_secs(2),
            ..FleetUpdaterConfig::default()
        },
    )));
    a.host.set_fleet_updater(Arc::new(FleetUpdater::with_config(
        Arc::new(Asker),
        FleetUpdaterConfig {
            member_wait: Duration::from_secs(10),
            ..FleetUpdaterConfig::default()
        },
    )));

    let started = Instant::now();
    let first = check(&a.host, "check-1").await;
    // The answer comes from what peer-b knows, long before the 30 s per-machine bound.
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "{:?}",
        started.elapsed()
    );
    assert!(
        owner.started.load(Ordering::SeqCst),
        "peer-b never started its runtime probe"
    );
    assert!(first.timed_out_hosts.is_empty(), "{first:?}");
    assert!(
        first
            .errors
            .iter()
            .all(|e| !e.error.contains("did not answer")),
        "{first:?}"
    );
    assert!(first.checking_more, "{first:?}");
    let server = first
        .app_and_servers
        .iter()
        .find(|e| e.id == "peer-b:server")
        .unwrap_or_else(|| panic!("no row for peer-b: {first:?}"));
    assert_eq!(server.host, "pen2-peer-b");
    assert_eq!(server.platform, "windows-x64");
    assert_eq!(
        server.current_version.as_deref(),
        Some("0.1.0-nightly.20261207.3")
    );
    assert!(server.update_available && server.selectable, "{server:?}");
    assert!(server.reason.is_none(), "{server:?}");
    let reasons: Vec<_> = first
        .errors
        .iter()
        .filter(|e| e.host == "pen2-peer-b")
        .filter_map(|e| {
            e.reason
                .clone()
                .and_then(Option::<FleetHostErrorReasonKnown>::from)
        })
        .collect();
    assert!(
        reasons.contains(&FleetHostErrorReasonKnown::StillChecking)
            && !reasons.contains(&FleetHostErrorReasonKnown::UpdateOnMachine),
        "{first:?}"
    );

    // peer-b's runtime probe ends; the next check asks it again and shows its runtimes (each ask
    // waits on peer-b's answer, which paces this bounded wait).
    owner.finished.store(true, Ordering::SeqCst);
    owner.finish.notify_waiters();
    let deadline = Instant::now() + Duration::from_secs(20);
    let full = loop {
        let next = check(&a.host, "check-again").await;
        if !next.checking_more {
            break next;
        }
        assert!(
            Instant::now() < deadline,
            "peer-b never answered in full: {next:?}"
        );
    };
    let codex = full
        .runtimes
        .iter()
        .find(|e| e.id == "peer-b:codex")
        .unwrap_or_else(|| panic!("no codex row for peer-b: {full:?}"));
    assert!(codex.selectable && codex.reason.is_none(), "{codex:?}");
    assert!(
        full.errors
            .iter()
            .all(|e| e.reason != Some(FleetHostErrorReasonKnown::StillChecking.into())),
        "{full:?}"
    );
}
