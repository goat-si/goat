//! End-to-end host command wiring & phone-policy tests for:
//! - `ssh_host_prepare`
//! - `fleet_update_check`
//! - `fleet_update_apply` (OpenCodex Home-before-Children invariant)
//! - `opencodex_sync`

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, FleetApplyItemStatus, FleetRuntimeKind, FleetRuntimeUpdateEntry, FleetServerKind,
    FleetServerUpdateEntry, OpenCodexRole, SshHostPrepareStage, SshHostPrepareStatus,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::service::fleet_updater::{
    ApplyStepOutcome, FleetBackend, FleetTarget, FleetUpdater, RuntimeProbeSnapshot,
    ServerProbeSnapshot,
};
use goat2_host::ssh::host_prepare::{SshExecOutput, SshTransport, SshTransportError};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::phone_frame_allowed;

struct MockReadySshTransport;

#[async_trait]
impl SshTransport for MockReadySshTransport {
    async fn exec(
        &self,
        _host: &str,
        remote_cmd: &str,
        _timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        if remote_cmd.contains("uname -s") {
            return Ok(SshExecOutput {
                exit_code: 0,
                stdout: [
                    "OS=Linux",
                    "ARCH=x86_64",
                    "BIN=/home/ubuntu/.local/bin/goat2-host",
                    "VERSION=0.2.0",
                    "HEALTHY=yes",
                    "WRITABLE=yes",
                ]
                .join("\n"),
                stderr: String::new(),
            });
        }
        Ok(SshExecOutput {
            exit_code: 0,
            stdout: [
                "PROVIDER\tcodex\t1\t/usr/local/bin/codex\t1\t0.167.2",
                "PROVIDER\tclaude\t0\t\t0\tnot installed",
                "PROVIDER\tagy\t0\t\t0\tnot installed",
                "PROVIDER\tcursor\t0\t\t0\tnot installed",
                "PROVIDER\topencode\t0\t\t0\tnot installed",
                "PROVIDER\tpi\t0\t\t0\tnot installed",
                "PROVIDER\tocx\t1\t/usr/local/bin/ocx\t1\t2.98.0",
            ]
            .join("\n"),
            stderr: String::new(),
        })
    }

    async fn upload_file(
        &self,
        _host: &str,
        _local_path: &Path,
        _remote_path: &str,
        _timeout: Duration,
    ) -> Result<(), SshTransportError> {
        Ok(())
    }
}

struct MockFleetBackend {
    trace: Arc<Mutex<Vec<String>>>,
    fail_home: bool,
}

#[async_trait]
impl FleetBackend for MockFleetBackend {
    async fn discover_targets(&self, _hosts_filter: Option<&[String]>) -> Vec<FleetTarget> {
        vec![
            FleetTarget {
                id: "local".into(),
                host: "local".into(),
                machine_label: "Home Mac".into(),
                is_local: true,
                platform: "darwin-arm64".into(),
                aliases: vec!["local".into()],
            },
            FleetTarget {
                id: "peer-1".into(),
                host: "peer-1".into(),
                machine_label: "Build Linux".into(),
                is_local: false,
                platform: "linux-x64".into(),
                aliases: vec!["peer-1".into()],
            },
        ]
    }

    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform: target.platform.clone(),
            current_version: Some("0.1.0".into()),
            available_version: Some("0.2.0".into()),
            selectable: true,
            reason: None,
        }])
    }

    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        let role = if target.is_local {
            Some(OpenCodexRole::Home)
        } else {
            Some(OpenCodexRole::Child)
        };
        Ok(vec![
            RuntimeProbeSnapshot {
                runtime: "codex".into(),
                kind: FleetRuntimeKind::ProviderCli,
                open_codex_role: None,
                current_version: Some("0.167.0".into()),
                available_version: Some("0.167.2".into()),
                selectable: true,
                reason: None,
                migrate_from: None,
            },
            RuntimeProbeSnapshot {
                runtime: "opencodex".into(),
                kind: FleetRuntimeKind::Opencodex,
                open_codex_role: role,
                current_version: Some("2.97.0".into()),
                available_version: Some("2.98.0".into()),
                selectable: true,
                reason: None,
                migrate_from: None,
            },
        ])
    }

    async fn apply_server_update(
        &self,
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.trace
            .lock()
            .unwrap()
            .push(format!("server:{}", target.id));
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
        self.trace
            .lock()
            .unwrap()
            .push(format!("runtime:{}:{}", target.id, entry.runtime));
        if self.fail_home
            && entry.kind == FleetRuntimeKind::Opencodex
            && entry.open_codex_role == Some(OpenCodexRole::Home)
        {
            return Err("home ocx upgrade failed".into());
        }
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: entry.current_version.clone(),
            to_version: entry.available_version.clone(),
        })
    }

    async fn home_link_status(&self, _home: &FleetTarget) -> Result<String, String> {
        Ok(r#"{"links":[{"id":"lnk_0000000000000001","alias":"peer-1","direction":"hub-initiated","state":"connected"}]}"#.to_owned())
    }

    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        role: OpenCodexRole,
    ) -> Result<u32, String> {
        self.trace
            .lock()
            .unwrap()
            .push(format!("sync:{}:{role:?}", target.id));
        Ok(12)
    }
}

fn open_test_host(dir: &Path) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "test-ui-token".into(),
        dir.display().to_string(),
    );
    let stall = StallRecorder::open(dir).unwrap();
    Host::open(opts, Arc::new(store), engine, stall).unwrap()
}

#[tokio::test]
async fn host_commands_execute_ssh_prepare_and_fleet_updater_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    let trace = Arc::new(Mutex::new(Vec::<String>::new()));

    host.set_ssh_transport(Arc::new(MockReadySshTransport));
    host.set_fleet_updater(Arc::new(FleetUpdater::new(Arc::new(MockFleetBackend {
        trace: trace.clone(),
        fail_home: false,
    }))));

    // 1. ssh_host_prepare succeeds via injected transport.
    let prep = host
        .command(ClientFrame::SshHostPrepare {
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            host: "peer-1".into(),
            archive: None,
            binary: None,
            sha256: None,
            base_url: None,
            version: None,
            data_dir: Some("~/.goat2".into()),
            join_code: None,
            port: Some(3773),
            force_upgrade: None,
        })
        .await
        .expect("ssh_host_prepare ok");
    let prep_res = prep.ssh_host_prepare.expect("ssh_host_prepare payload");
    assert_eq!(prep_res.status, SshHostPrepareStatus::Ready);
    assert_eq!(prep_res.stage, SshHostPrepareStage::Complete);
    assert!(prep_res.server_healthy);
    let diagnosed: Vec<&str> = prep_res
        .providers_diagnosed
        .iter()
        .map(|d| d.provider.as_str())
        .collect();
    assert_eq!(
        diagnosed,
        ["codex", "claude", "agy", "opencode", "pi", "ocx"]
    );

    // Unsafe host alias is rejected fail-closed.
    let bad = host
        .command(ClientFrame::SshHostPrepare {
            req_id: "r1b".into(),
            client_request_id: "c1b".into(),
            host: "peer-1;rm -rf /".into(),
            archive: None,
            binary: None,
            sha256: None,
            base_url: None,
            version: None,
            data_dir: None,
            join_code: None,
            port: None,
            force_upgrade: None,
        })
        .await;
    assert!(bad.is_err(), "metacharacter host alias must be refused");

    // 2. fleet_update_check scans local & remote.
    let check = host
        .command(ClientFrame::FleetUpdateCheck {
            req_id: "r2".into(),
            client_request_id: "c2".into(),
            include_runtimes: Some(true),
            force: Some(true),
            hosts: None,
        })
        .await
        .expect("fleet_update_check ok");
    let check_res = check
        .fleet_update_check
        .expect("fleet_update_check payload");
    assert_eq!(check_res.app_and_servers.len(), 2);
    assert_eq!(check_res.runtimes.len(), 4);

    // 3a. #4750: without force, rows on a machine whose activity this host cannot read (peer-1 has no live Pen
    //     status here) wait instead of running, each saying so.
    let waited = host
        .command(ClientFrame::FleetUpdateApply {
            req_id: "r3a".into(),
            client_request_id: "c3a".into(),
            server_ids: vec!["peer-1:server".into()],
            runtime_ids: vec!["peer-1:opencodex".into()],
            force: None,
        })
        .await
        .expect("fleet_update_apply ok")
        .fleet_update_apply
        .expect("fleet_update_apply payload");
    assert_eq!(waited.succeeded, 0);
    for item in waited.servers.iter().chain(waited.runtimes.iter()) {
        assert_eq!(item.status, FleetApplyItemStatus::Skipped, "{item:?}");
        assert_eq!(
            item.waiting.as_ref().map(|w| w.reason.as_str()),
            Some("activity_unknown"),
            "{item:?}"
        );
    }

    // 3. A forced fleet_update_apply enforces Hub-before-Children for servers and OpenCodex Home BEFORE
    //    Child even if Child is passed first.
    let apply = host
        .command(ClientFrame::FleetUpdateApply {
            req_id: "r3".into(),
            client_request_id: "c3".into(),
            server_ids: vec!["peer-1:server".into(), "local:server".into()],
            runtime_ids: vec!["peer-1:opencodex".into(), "local:opencodex".into()],
            force: Some(true),
        })
        .await
        .expect("fleet_update_apply ok");
    let apply_res = apply
        .fleet_update_apply
        .expect("fleet_update_apply payload");
    assert!(apply_res.open_codex_order_enforced);
    // This machine is the Hub: its new server is staged and runs only after the restart that follows this
    // apply, so the child server waits for the next apply instead of updating against an old Hub.
    assert_eq!(apply_res.succeeded, 3);
    assert_eq!(apply_res.failed, 0);
    assert_eq!(apply_res.skipped, 1);
    let child_server = apply_res
        .servers
        .iter()
        .find(|s| s.id == "peer-1:server")
        .expect("child server result");
    assert!(
        child_server
            .error
            .as_deref()
            .unwrap_or("")
            .contains("restarts onto its new server"),
        "{child_server:?}"
    );
    {
        let log = trace.lock().unwrap();
        assert!(log.iter().any(|e| e == "server:local"), "{log:?}");
        assert!(
            !log.iter().any(|e| e == "server:peer-1"),
            "the child server must not run before its Hub runs the new version: {log:?}"
        );
        let home_idx = log
            .iter()
            .position(|e| e == "runtime:local:opencodex")
            .unwrap();
        let child_idx = log
            .iter()
            .position(|e| e == "runtime:peer-1:opencodex")
            .unwrap();
        assert!(
            home_idx < child_idx,
            "Home must execute before Child: {log:?}"
        );
    }

    // 4. opencodex_sync syncs the Home and reports models_loaded. Its Child peer-1 is reached only over SSH (not a
    // Pen member with a GOAT host that can hold its work), so it is deferred and no `ocx sync` runs for it
    // (P1-03.1: a Child's sync restarts its OpenCodex runtime and ends the turns it relays).
    let sync = host
        .command(ClientFrame::OpencodexSync {
            req_id: "r4".into(),
            client_request_id: "c4".into(),
            hosts: None,
        })
        .await
        .expect("opencodex_sync ok");
    let sync_res = sync.opencodex_sync.expect("opencodex_sync payload");
    assert_eq!(sync_res.home_host.as_deref(), Some("local"));
    assert_eq!(sync_res.synced_hosts, vec!["local"]);
    assert!(sync_res.failed_hosts.is_empty());
    assert_eq!(sync_res.models_loaded, 12);
    let deferred: Vec<_> = sync_res
        .deferred_hosts
        .iter()
        .map(|d| (d.host.as_str(), d.reason.as_str()))
        .collect();
    assert_eq!(deferred, vec![("peer-1", "not_fenced")]);
    assert!(
        !trace
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.starts_with("sync:peer-1")),
        "{:?}",
        trace.lock().unwrap()
    );
}

#[test]
fn phone_connections_deny_all_fleet_updater_and_ssh_prepare_frames() {
    let frames = [
        ClientFrame::SshHostPrepare {
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            host: "peer-1".into(),
            archive: None,
            binary: None,
            sha256: None,
            base_url: None,
            version: None,
            data_dir: None,
            join_code: None,
            port: None,
            force_upgrade: None,
        },
        ClientFrame::FleetUpdateCheck {
            req_id: "r2".into(),
            client_request_id: "c2".into(),
            include_runtimes: Some(true),
            force: None,
            hosts: None,
        },
        ClientFrame::FleetUpdateApply {
            req_id: "r3".into(),
            client_request_id: "c3".into(),
            server_ids: vec![],
            runtime_ids: vec![],
            force: None,
        },
        ClientFrame::OpencodexSync {
            req_id: "r4".into(),
            client_request_id: "c4".into(),
            hosts: None,
        },
    ];
    for frame in &frames {
        assert!(
            !phone_frame_allowed(frame),
            "phone socket must deny privileged frame {frame:?}"
        );
    }
}
