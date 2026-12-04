//! End-to-end host command wiring & phone-policy tests for:
//! - `ssh_host_prepare`
//! - `fleet_update_check`
//! - `fleet_update_apply` (OpenCodex Home-before-Children invariant)
//! - `opencodex_sync`

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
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
            },
            RuntimeProbeSnapshot {
                runtime: "opencodex".into(),
                kind: FleetRuntimeKind::Opencodex,
                open_codex_role: role,
                current_version: Some("2.97.0".into()),
                available_version: Some("2.98.0".into()),
                selectable: true,
                reason: None,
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

struct BlockingDiscovery {
    inner: MockFleetBackend,
    count: AtomicUsize,
    probes: AtomicUsize,
    started: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

#[async_trait]
impl FleetBackend for BlockingDiscovery {
    async fn discover_targets(&self, filter: Option<&[String]>) -> Vec<FleetTarget> {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.started.add_permits(1);
        self.release.acquire().await.unwrap().forget();
        self.inner.discover_targets(filter).await
    }

    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        self.inner.probe_server(target).await
    }

    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        self.inner.probe_runtimes(target).await
    }

    async fn apply_server_update(
        &self,
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.inner.apply_server_update(target, entry).await
    }

    async fn apply_runtime_update(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.inner.apply_runtime_update(target, entry).await
    }

    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        role: OpenCodexRole,
    ) -> Result<u32, String> {
        self.inner.sync_opencodex(target, role).await
    }
}

#[tokio::test]
async fn distinct_fleet_check_requests_share_discovery_without_holding_command_lock() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    let backend = Arc::new(BlockingDiscovery {
        inner: MockFleetBackend {
            trace: Arc::new(Mutex::new(Vec::new())),
            fail_home: false,
        },
        count: AtomicUsize::new(0),
        probes: AtomicUsize::new(0),
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    host.set_fleet_updater(Arc::new(FleetUpdater::new(backend.clone())));
    let frame = |id: &str| ClientFrame::FleetUpdateCheck {
        req_id: id.into(),
        client_request_id: id.into(),
        include_runtimes: Some(true),
        force: Some(true),
        hosts: None,
    };
    let first = host.command(frame("first"));
    tokio::pin!(first);
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    backend.started.acquire().await.unwrap().forget();
    let second = host.command(frame("second"));
    tokio::pin!(second);
    // Polling this while discovery is blocked must reach the updater, not the host lock.
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    backend.release.add_permits(1);
    let (first, second) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(first, second)
    })
    .await
    .expect("both requests must finish");
    assert_eq!(backend.count.load(Ordering::SeqCst), 1);
    assert_eq!(backend.probes.load(Ordering::SeqCst), 2);
    assert_eq!(
        first
            .unwrap()
            .fleet_update_check
            .unwrap()
            .app_and_servers
            .len(),
        2
    );
    assert_eq!(
        second
            .unwrap()
            .fleet_update_check
            .unwrap()
            .app_and_servers
            .len(),
        2
    );
}

#[tokio::test]
async fn cancelled_waiter_does_not_cancel_shared_check_or_cache_completed_discovery() {
    let backend = Arc::new(BlockingDiscovery {
        inner: MockFleetBackend {
            trace: Arc::new(Mutex::new(Vec::new())),
            fail_home: false,
        },
        count: AtomicUsize::new(0),
        probes: AtomicUsize::new(0),
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let updater = FleetUpdater::new(backend.clone());
    let mut first = Box::pin(updater.check_with_force(false, None, true));
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    backend.started.acquire().await.unwrap().forget();
    let mut second = Box::pin(updater.check_with_force(false, None, true));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    drop(first);
    backend.release.add_permits(1);
    assert_eq!(second.await.app_and_servers.len(), 2);
    assert_eq!(backend.count.load(Ordering::SeqCst), 1);
    backend.release.add_permits(1);
    assert_eq!(
        updater
            .check_with_force(false, None, true)
            .await
            .app_and_servers
            .len(),
        2
    );
    assert_eq!(backend.count.load(Ordering::SeqCst), 2);
    assert_eq!(backend.probes.load(Ordering::SeqCst), 4);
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
    assert_eq!(prep_res.providers_diagnosed.len(), 7);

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

    // 3. fleet_update_apply enforces OpenCodex Home BEFORE Child even if Child is passed first.
    let apply = host
        .command(ClientFrame::FleetUpdateApply {
            req_id: "r3".into(),
            client_request_id: "c3".into(),
            server_ids: vec!["peer-1:server".into()],
            runtime_ids: vec!["peer-1:opencodex".into(), "local:opencodex".into()],
        })
        .await
        .expect("fleet_update_apply ok");
    let apply_res = apply
        .fleet_update_apply
        .expect("fleet_update_apply payload");
    assert!(apply_res.open_codex_order_enforced);
    assert_eq!(apply_res.succeeded, 3);
    assert_eq!(apply_res.failed, 0);
    {
        let log = trace.lock().unwrap();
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

    // 4. opencodex_sync syncs Home then Child and reports models_loaded.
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
    assert_eq!(sync_res.synced_hosts, vec!["local", "peer-1"]);
    assert!(sync_res.failed_hosts.is_empty());
    assert_eq!(sync_res.models_loaded, 12);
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
