//! Remote `fleet_update_apply` over Pen: the Update dialog on any machine updates a Windows Pen member (no SSH, no sh)
//! through that member's own host, which applies its rows and restarts onto a new server only after it answered. A
//! member on an older GOAT 2 that reports but does not apply keeps saying to update on that machine.

use super::*;

use goat2_contracts::{
    FleetApplyItemStatus, FleetHostErrorReasonKnown, FleetRuntimeKind, FleetRuntimeUpdateEntry,
    FleetServerKind, FleetServerUpdateEntry, FleetUpdateApplyResult, FleetUpdateCheckResult,
    OpenCodexRole,
};
use goat2_host::service::fleet_updater::{
    ApplyStepOutcome, FleetBackend, FleetTarget, FleetUpdater, FleetUpdaterConfig,
    RuntimeProbeSnapshot, ServerProbeSnapshot,
};

pub(super) fn local_target() -> FleetTarget {
    FleetTarget {
        id: "local".into(),
        host: "local".into(),
        machine_label: "This machine".into(),
        is_local: true,
        platform: "linux-x64".into(),
        aliases: vec!["local".into()],
    }
}

/// peer-a's fleet: itself (up to date) and peer-b, which SSH never reaches.
pub(super) struct Asker;

#[async_trait]
impl FleetBackend for Asker {
    async fn discover_targets(&self, _: Option<&[String]>) -> Vec<FleetTarget> {
        vec![
            local_target(),
            FleetTarget {
                id: "peer-b".into(),
                host: "pen2-peer-b".into(),
                machine_label: "peer-b".into(),
                is_local: false,
                platform: "unknown".into(),
                aliases: vec!["peer-b".into(), "pen2-peer-b".into()],
            },
        ]
    }
    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        if !target.is_local {
            std::future::pending::<()>().await;
        }
        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "linux-x64".into(),
            current_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
            selectable: false,
            reason: Some("up_to_date".into()),
        }])
    }
    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        if !target.is_local {
            std::future::pending::<()>().await;
        }
        Ok(Vec::new())
    }
    async fn apply_server_update(
        &self,
        target: &FleetTarget,
        _: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        Err(format!("peer-a must not update {} itself", target.id))
    }
    async fn apply_runtime_update(
        &self,
        target: &FleetTarget,
        _: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        Err(format!("peer-a must not update {} itself", target.id))
    }
    async fn sync_opencodex(&self, _: &FleetTarget, _: OpenCodexRole) -> Result<u32, String> {
        Err("unused".into())
    }
}

/// peer-b, a Windows machine: its server and codex have updates; what it applies is recorded, its restart too.
#[derive(Default)]
struct WindowsOwner {
    events: Mutex<Vec<String>>,
}

#[async_trait]
impl FleetBackend for WindowsOwner {
    async fn discover_targets(&self, _: Option<&[String]>) -> Vec<FleetTarget> {
        vec![FleetTarget {
            platform: "windows-x64".into(),
            ..local_target()
        }]
    }
    async fn probe_server(&self, _: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: "windows-x64".into(),
            current_version: Some("goat2-v0.1.0-nightly.20261207.5".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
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
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("{}@{}", entry.id, target.id));
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: entry.current_version.clone(),
            to_version: entry.available_version.clone(),
        })
    }
    async fn apply_runtime_update(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("{}@{}", entry.id, target.id));
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: entry.current_version.clone(),
            to_version: entry.available_version.clone(),
        })
    }
    async fn sync_opencodex(&self, _: &FleetTarget, _: OpenCodexRole) -> Result<u32, String> {
        Err("unused".into())
    }
    async fn start_staged_server_update(&self, _interrupt_running: bool) -> Result<(), String> {
        self.events.lock().unwrap().push("restart".into());
        Ok(())
    }
}

fn asker() -> Arc<FleetUpdater> {
    Arc::new(FleetUpdater::with_config(
        Arc::new(Asker),
        FleetUpdaterConfig {
            member_wait: Duration::from_secs(10),
            member_apply_wait: Duration::from_secs(30),
            ..FleetUpdaterConfig::default()
        },
    ))
}

pub(super) async fn check(host: &Host, key: &str) -> FleetUpdateCheckResult {
    *host
        .command(ClientFrame::FleetUpdateCheck {
            req_id: key.into(),
            client_request_id: key.into(),
            include_runtimes: Some(true),
            force: Some(true),
            hosts: None,
        })
        .await
        .expect("fleet_update_check")
        .fleet_update_check
        .expect("fleet_update_check payload")
}

async fn apply(host: &Host, key: &str) -> FleetUpdateApplyResult {
    *host
        .command(ClientFrame::FleetUpdateApply {
            req_id: key.into(),
            client_request_id: key.into(),
            server_ids: vec!["peer-b:server".into()],
            runtime_ids: vec!["peer-b:codex".into()],
            force: None,
        })
        .await
        .expect("fleet_update_apply")
        .fleet_update_apply
        .expect("fleet_update_apply payload")
}

/// Checks until peer-b's rows are in (its runtime probe may still run on the first ask).
async fn check_full(host: &Host) -> FleetUpdateCheckResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let result = check(host, "check").await;
        if !result.checking_more && result.runtimes.iter().any(|r| r.id == "peer-b:codex") {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "peer-b never answered in full: {result:?}"
        );
    }
}

#[tokio::test]
async fn a_windows_member_is_selectable_and_updated_over_pen() {
    let (a, b) = linked_pair().await;
    b.access.set_member_role("peer-a", PeerRole::Peer);
    let owner = Arc::new(WindowsOwner::default());
    b.host
        .set_fleet_updater(Arc::new(FleetUpdater::new(owner.clone())));
    a.host.set_fleet_updater(asker());

    let checked = check_full(&a.host).await;
    let server = checked
        .app_and_servers
        .iter()
        .find(|e| e.id == "peer-b:server")
        .unwrap_or_else(|| panic!("no row for peer-b: {checked:?}"));
    assert_eq!(server.platform, "windows-x64");
    assert_eq!(server.host, "pen2-peer-b");
    assert!(server.update_available && server.selectable, "{server:?}");
    assert!(server.reason.is_none(), "{server:?}");
    let codex = checked
        .runtimes
        .iter()
        .find(|e| e.id == "peer-b:codex")
        .unwrap();
    assert!(codex.selectable && codex.reason.is_none(), "{codex:?}");
    assert!(
        checked
            .errors
            .iter()
            .all(|e| e.reason != Some(FleetHostErrorReasonKnown::UpdateOnMachine.into())),
        "{checked:?}"
    );

    let result = apply(&a.host, "apply-1").await;
    let server = &result.servers[0];
    assert_eq!(server.id, "peer-b:server");
    assert_eq!(server.host, "pen2-peer-b");
    assert_eq!(server.status, FleetApplyItemStatus::Updated, "{result:?}");
    assert_eq!(
        server.to_version.as_deref(),
        Some("goat2-v0.1.0-nightly.20261208.1")
    );
    let codex = &result.runtimes[0];
    assert_eq!(codex.id, "peer-b:codex");
    assert_eq!(codex.status, FleetApplyItemStatus::Updated, "{result:?}");
    assert_eq!((result.succeeded, result.failed), (2, 0), "{result:?}");
    // peer-b updated itself, keyed its own way, and restarts onto its new server last.
    assert_eq!(
        *owner.events.lock().unwrap(),
        vec!["local:server@local", "local:codex@local", "restart"]
    );

    // A narrower role is refused there before anything runs.
    b.access.set_member_role("peer-a", PeerRole::Worker);
    owner.events.lock().unwrap().clear();
    let refused = apply(&a.host, "apply-2").await;
    assert!(
        refused
            .servers
            .iter()
            .chain(&refused.runtimes)
            .all(|r| r.status == FleetApplyItemStatus::Failed),
        "{refused:?}"
    );
    assert!(owner.events.lock().unwrap().is_empty());
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// peer-b on an older GOAT 2: it answers `fleet_update_report` but does not advertise `fleet_update_apply`.
struct OlderMember {
    ops: Arc<Mutex<Vec<String>>>,
}

fn older_report() -> serde_json::Value {
    serde_json::to_value(FleetUpdateCheckResult {
        checked_at: "2026-12-08T00:00:00Z".into(),
        checking_more: false,
        app_and_servers: vec![FleetServerUpdateEntry {
            id: "local:server".into(),
            host: "local".into(),
            machine_label: "This machine".into(),
            platform: "windows-x64".into(),
            is_local: true,
            is_home: false,
            kind: FleetServerKind::HostServer,
            current_version: Some("goat2-v0.1.0-nightly.20261207.5".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261208.1".into()),
            update_available: true,
            selectable: true,
            reason: None,
        }],
        runtimes: Vec::new(),
        timed_out_hosts: Vec::new(),
        errors: Vec::new(),
        auto_update: Vec::new(),
    })
    .unwrap()
}

#[async_trait]
impl PeerDialer for OlderMember {
    fn bound_peers(&self) -> Vec<String> {
        vec!["peer-b".into()]
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == "peer-b"
    }
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use futures_util::{SinkExt, StreamExt};
        use goat2_contracts::{HostFrame, MeshHello};
        use tokio_tungstenite::tungstenite::Message;
        let (client, server) = tokio::io::duplex(1 << 16);
        let ops = self.ops.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH.into(),
                        "fleet.update_report/1".into(),
                    ],
                    host_version: "test".into(),
                },
                machine: serde_json::from_value(
                    serde_json::json!({"nodeId":"peer-b", "name":"peer-b"}),
                )
                .unwrap(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(message)) = ws.next().await {
                let Message::Text(text) = message else {
                    continue;
                };
                let Ok(request) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                let op = request["body"]["op"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                ops.lock().unwrap().push(op.clone());
                if op == "fleet_update_report" {
                    let answer = serde_json::json!({
                        "reqId": request["reqId"], "ok": true, "value": older_report(),
                    });
                    let _ = ws.send(Message::Text(answer.to_string().into())).await;
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "peer-b".into(),
            peer_name: "peer-b".into(),
            expect_device: Some("peer-b".into()),
        })
    }
}

#[tokio::test]
async fn an_older_member_says_to_update_there_and_is_never_sent_an_apply() {
    let ops = Arc::new(Mutex::new(Vec::new()));
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host
        .set_peer_dialer(Arc::new(OlderMember { ops: ops.clone() }));
    a.host.set_fleet_updater(asker());

    let checked = check(&a.host, "older-check").await;
    let server = checked
        .app_and_servers
        .iter()
        .find(|e| e.id == "peer-b:server")
        .unwrap_or_else(|| panic!("no row for peer-b: {checked:?}"));
    assert!(server.update_available && !server.selectable, "{server:?}");
    assert_eq!(server.reason.as_deref(), Some("update_on_machine"));
    assert!(
        checked
            .errors
            .iter()
            .any(|e| e.reason == Some(FleetHostErrorReasonKnown::UpdateOnMachine.into())),
        "{checked:?}"
    );

    let result = apply(&a.host, "older-apply").await;
    let server = result
        .servers
        .iter()
        .find(|r| r.id == "peer-b:server")
        .unwrap();
    assert_eq!(server.status, FleetApplyItemStatus::Failed, "{result:?}");
    assert!(
        ops.lock()
            .unwrap()
            .iter()
            .all(|op| op != "fleet_update_apply"),
        "{:?}",
        ops.lock().unwrap()
    );
    assert!(
        ops.lock()
            .unwrap()
            .iter()
            .any(|op| op == "fleet_update_report")
    );
    a.host.shutdown().await;
}
