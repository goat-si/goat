//! POST /lifecycle/stop-if-idle on the real server (lane R-L slice 1b, final review 72d03cd886
//! finding 4): the app's "Restart GOAT Host" ends a host only when the host itself reports no work
//! and is still app-owned; the token is required.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, FleetRuntimeUpdateEntry, FleetServerUpdateEntry, ModelSelection, OpenCodexRole,
    ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::service::fleet_updater::{
    ApplyStepOutcome, FleetBackend, FleetTarget, FleetUpdater, RuntimeProbeSnapshot,
    ServerProbeSnapshot,
};

fn cfg(dir: &std::path::Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: Some("install-a".into()),
    }
}

async fn post(port: u16, path: &str, token: Option<&str>) -> (u16, serde_json::Value) {
    lifecycle_request(port, path, token, "", "").await
}

async fn lifecycle_request(
    port: u16,
    path: &str,
    token: Option<&str>,
    instance: &str,
    target: &str,
) -> (u16, serde_json::Value) {
    let mut request = reqwest::Client::new().post(format!("http://127.0.0.1:{port}{path}"));
    request = request
        .header("x-goat-host-instance", instance)
        .header("x-goat-replacement-version", target);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (
        status,
        response.json().await.unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn stop_if_idle_needs_the_token_refuses_busy_and_detached_hosts_and_stops_an_idle_one() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running =
        goat2_host::server::start_with_engine(cfg(dir.path()), Some(Arc::new(fake.clone())))
            .await
            .unwrap();
    let port = running.ready.port;
    let thread = running
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            kind: ThreadKind::User,
            title: Some("busy".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while fake.active_turn(&thread).is_none() {
        assert!(Instant::now() < deadline, "the engine never ran");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert_eq!(post(port, "/lifecycle/stop-if-idle", None).await.0, 401);
    let route = "/lifecycle/stop-if-idle";
    let token = Some("ui-secret");
    let version = goat2_host::server::version();
    // A pre-contract desktop cannot use its old, unversioned request to retire this host.
    assert_eq!(post(port, route, token).await.0, 409);
    assert_eq!(
        lifecycle_request(port, route, token, "stale-instance", &version)
            .await
            .0,
        409
    );
    assert_eq!(
        lifecycle_request(port, route, token, &running.instance, "unknown")
            .await
            .0,
        409
    );
    let release = "/lifecycle/release-for-update";
    assert_eq!(
        lifecycle_request(port, release, token, "stale-instance", "")
            .await
            .0,
        409
    );
    assert_eq!(
        lifecycle_request(port, release, token, &running.instance, "")
            .await
            .0,
        200
    );
    // The old UI's stdin closing can no longer stop it, but the app still owns its replacement.
    assert!(running.lifecycle.stop_if_owned().is_err());
    assert!(!running.lifecycle.detached());
    let (status, body) = lifecycle_request(port, route, token, &running.instance, &version).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["refused"], "busy");
    assert_eq!(body["busyThreads"], 1);

    assert!(fake.finish_turn(&thread, "done"));
    let deadline = Instant::now() + Duration::from_secs(30);
    while running.host.busy_threads() > 0 {
        assert!(Instant::now() < deadline, "the run never finished");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (status, body) = lifecycle_request(port, route, token, &running.instance, &version).await;
    assert_eq!(status, 200, "{body}");
    tokio::time::timeout(Duration::from_secs(2), running.lifecycle.stopped())
        .await
        .expect("an accepted stop-if-idle asks the host to stop");
    running.shutdown().await;

    // A detached host is not the app's to replace.
    let other = tempfile::tempdir().unwrap();
    let detached = goat2_host::server::start_with_engine(
        cfg(other.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let port = detached.ready.port;
    assert_eq!(
        post(port, "/lifecycle/detach", Some("ui-secret")).await.0,
        200
    );
    let (status, body) = lifecycle_request(port, route, token, &detached.instance, &version).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["refused"], "detached");

    // #7237: an explicit stop reaches it too, for this start only, and says when it was taken.
    let explicit = |instance: String| async move {
        let response = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{port}/lifecycle/stop-if-idle"))
            .bearer_auth("ui-secret")
            .header("x-goat-explicit-stop", "1")
            .header("x-goat-host-instance", instance)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json::<serde_json::Value>().await.unwrap())
    };
    let (status, body) = explicit("another start".into()).await;
    assert_eq!((status, &body["refused"]), (409, &"other_instance".into()));
    assert!(!detached.lifecycle.stopping());
    let (status, body) = explicit(detached.instance.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert!(detached.lifecycle.stopping());
    detached.shutdown().await;
}

/// #7237: an install a person or an agent started from the provider list is no less an install.
#[tokio::test]
async fn an_unattended_stop_waits_for_a_provider_install_and_admits_no_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let installing = |phase: &str| -> goat2_contracts::ProviderInstallState {
        serde_json::from_value(serde_json::json!({
            "driver": "codex", "operationId": "op-1", "phase": phase, "downloadedBytes": 0,
            "totalBytes": null, "version": "0.169.0", "installedVersion": null, "canRemove": false,
            "message": null
        }))
        .unwrap()
    };
    fake.set_provider_setup(None, Some(installing("downloading")));
    let running = goat2_host::server::start_with_engine(cfg(dir.path()), Some(fake.clone()))
        .await
        .unwrap();
    let providers = Arc::clone(running.host.providers_service());
    let install = |key: &str| {
        running.host.command(ClientFrame::ProviderInstallStart {
            req_id: key.into(),
            client_request_id: key.into(),
            instance_id: "codex".into(),
            machine: None,
        })
    };
    install("first").await.unwrap();
    assert!(!providers.close_installs(|| true));
    // #7655: nor does an idle stop cut it off, which the app sends by itself after an update.
    let port = running.ready.port;
    let idle_stop = async || {
        let version = goat2_host::server::version();
        let route = "/lifecycle/stop-if-idle";
        lifecycle_request(port, route, Some("ui-secret"), &running.instance, &version).await
    };
    let busy = serde_json::json!({ "refused": "busy", "busyThreads": 1 });
    assert_eq!(idle_stop().await, (409, busy));
    assert!(!running.lifecycle.stopping());

    fake.install_updates()
        .unwrap()
        .send(installing("succeeded"))
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while idle_stop().await.0 != 200 {
        // discipline-allow: test-wall-clock bounds the poll below at 10 s, no timing is asserted
        assert!(Instant::now() < end, "the install never ended");
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let refused = install("second").await.unwrap_err();
    assert!(
        refused.message.contains("stopping for its own update"),
        "{refused:?}"
    );
    running.shutdown().await;
}

/// Installs something until told otherwise.
#[derive(Default)]
struct Installing(std::sync::atomic::AtomicBool);

#[async_trait::async_trait]
impl FleetBackend for Installing {
    fn close_installs(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn discover_targets(&self, _: Option<&[String]>) -> Vec<FleetTarget> {
        Vec::new()
    }
    async fn probe_server(&self, _: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        Ok(Vec::new())
    }
    async fn probe_runtimes(&self, _: &FleetTarget) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        Ok(Vec::new())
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

/// #7237: the app and this host both update themselves inside the window. The app's forced stop waits for an
/// installer when nobody watches. A person's own stop never does.
#[tokio::test]
async fn an_unattended_stop_waits_for_an_installer() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start_with_engine(
        cfg(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let installs = Arc::new(Installing::default());
    running
        .host
        .set_fleet_updater(Arc::new(FleetUpdater::new(installs.clone())));
    let port = running.ready.port;
    let stop = async |unattended: bool| {
        let mut request = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{port}/lifecycle/stop"))
            .bearer_auth("ui-secret");
        if unattended {
            request = request.header("x-goat-unattended", "1");
        }
        let response = request.send().await.unwrap();
        (
            response.status().as_u16(),
            response.json::<serde_json::Value>().await.unwrap(),
        )
    };
    assert_eq!(
        stop(true).await,
        (409, serde_json::json!({"refused": "installing"}))
    );
    installs.0.store(true, std::sync::atomic::Ordering::SeqCst);
    // The idle stop of a host its app kept running in the background waits for it too (#7655).
    assert_eq!(
        post(port, "/lifecycle/detach", Some("ui-secret")).await.0,
        200
    );
    let idle_stop = async || {
        let response = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{port}/lifecycle/stop-if-idle"))
            .bearer_auth("ui-secret")
            .header("x-goat-explicit-stop", "1")
            .header("x-goat-host-instance", &running.instance)
            .send()
            .await
            .unwrap();
        response.status().as_u16()
    };
    installs.0.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(idle_stop().await, 409);
    assert!(!running.lifecycle.stopping());
    installs.0.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(idle_stop().await, 200);
    assert_eq!(stop(true).await.0, 200);
    installs.0.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(stop(false).await.0, 200);
    running.shutdown().await;
}
