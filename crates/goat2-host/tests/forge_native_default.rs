//! Forge Track B Step 6B: a real host serves forge natively and starts no forge child process, at
//! boot or on a forge RPC, even when an older parent still passes the retired
//! `GOAT2_FORGE_HELPER_*` variables; `GOAT2_FORGE_NATIVE=0` (the removed escape hatch) starts
//! nothing either. Its own test binary: it sets process environment variables, so it must not
//! share a process with other tests. Unix only (the fake Node is a shell script).
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws;
use goat2_host_testkit as _;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Variables a forge login could come from on the machine running the test.
const LOGIN_VARS: [&str; 8] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GITLAB_TOKEN",
    "GLAB_TOKEN",
    "GITEA_TOKEN",
    "AZURE_DEVOPS_EXT_PAT",
];

#[test]
fn forge_is_native_and_no_retired_helper_variable_starts_a_child() {
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let marker = scratch.path().join("forge-helper-started");
    // A stand-in for Node: it records that it was started and exits, so a host that starts it
    // leaves the marker behind whatever the call then answers.
    let fake_node = scratch.path().join("fake-node");
    std::fs::write(
        &fake_node,
        format!(
            "#!/bin/sh\necho started >> '{}'\nexit 1\n",
            marker.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&fake_node, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A stand-in for the GitHub CLI, first on PATH: the host resolves a forge login before it
    // routes any read, so without one the forge router is never asked and "nothing starts" proves nothing.
    // It signs in to every host with a placeholder token and account and touches no network.
    let fake_bin = scratch.path().join("bin");
    std::fs::create_dir_all(&fake_bin).unwrap();
    let fake_gh = fake_bin.join("gh");
    std::fs::write(
        &fake_gh,
        "#!/bin/sh\ncase \"$1\" in\n  auth) echo placeholder-forge-token ;;\n  api) echo octocat ;;\n  *) exit 1 ;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake_gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(std::iter::once(fake_bin.clone()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();

    // SAFETY: this binary holds this one test and no runtime or other thread exists yet.
    unsafe {
        std::env::set_var("PATH", &path);
        // What a desktop app from before Step 6B passes to the host it starts.
        std::env::set_var("GOAT2_FORGE_HELPER_NODE", &fake_node);
        std::env::set_var("GOAT2_FORGE_HELPER_ENTRY", scratch.path().join("main.js"));
        std::env::set_var("GOAT2_FORGE_HELPER_RUN_AS_NODE", "1");
        std::env::remove_var("GOAT2_FORGE_NATIVE");
        // No forge login of the machine running the test may be used.
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
        std::env::set_var("GH_CONFIG_DIR", home.join("gh"));
        for name in LOGIN_VARS {
            std::env::remove_var(name);
        }
    }

    // 1. Default (unset): boot, forge.providers and a pull request read, all native.
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (host, mut ws, server) = start_host(data.path()).await;
        assert!(
            host.forge().serves_forge(),
            "native forge serves by default"
        );
        exercise_forge(&mut ws).await;
        host.shutdown().await;
        server.abort();
    });
    assert!(
        !marker.exists(),
        "a host must never start a forge child from the retired GOAT2_FORGE_HELPER_* variables"
    );

    // 2. The removed escape hatch: the host still boots and answers forge calls (each refused,
    // native/router_tests.rs the_former_escape_hatch_refuses_every_forge_call), and nothing starts.
    // SAFETY: the first runtime and its threads are shut down; no other thread reads the
    // environment.
    unsafe { std::env::set_var("GOAT2_FORGE_NATIVE", "0") };
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (host, mut ws, server) = start_host(data.path()).await;
        assert!(host.forge().serves_forge());
        exercise_forge(&mut ws).await;
        host.shutdown().await;
        server.abort();
    });
    assert!(
        !marker.exists(),
        "GOAT2_FORGE_NATIVE=0 must not bring back a forge helper"
    );
}

fn run(fut: impl std::future::Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(fut);
    runtime.shutdown_timeout(Duration::from_secs(10));
}

/// forge.providers and a pull request read, each answered (with whatever result). The read goes out
/// from a thread's workspace: from any other folder the host refuses it before the forge router
/// (cwd outside known workspaces), and neither half of the test would prove anything. Its GitHub
/// Enterprise host is reserved (.invalid) and never resolves, so the native provider sends nothing.
async fn exercise_forge(ws: &mut Ws) {
    let workspace = tempfile::tempdir().unwrap();
    send_json(
        ws,
        json!({
            "type": "start_thread", "reqId": "st", "clientRequestId": "st", "kind": "user",
            "modelSelection": {"instanceId": "codex", "model": "m"},
            "cwd": workspace.path().to_string_lossy(),
        }),
    )
    .await;
    let started = recv_until(ws, |v| v["reqId"] == "st").await;
    assert_eq!(started["ok"], true, "{started}");
    send_json(
        ws,
        json!({"type": "forge_providers", "reqId": "fp", "clientRequestId": "fp"}),
    )
    .await;
    recv_until(ws, |v| v["reqId"] == "fp").await;
    send_json(
        ws,
        json!({
            "type": "pull_request_get",
            "reqId": "pg",
            "clientRequestId": "pg",
            "cwd": workspace.path().to_string_lossy(),
            "pullRequest": {"host": "ghe.invalid", "repository": "owner/repo", "number": 1},
            "includeDetail": false,
        }),
    )
    .await;
    let read = recv_until(ws, |v| v["reqId"] == "pg").await;
    assert_ne!(
        read["error"]["reason"], "not_allowed",
        "the read must reach the forge router: {read}"
    );
}

async fn start_host(data_dir: &Path) -> (Host, Ws, tokio::task::JoinHandle<()>) {
    let (store, _) = LaneAStore::open(data_dir).unwrap();
    let mut opts = HostOptions::new(
        data_dir.to_path_buf(),
        1,
        "ui-secret".into(),
        data_dir.to_string_lossy().into_owned(),
    );
    // Production forge wiring: no injected config, so the host reads GOAT2_FORGE_NATIVE.
    opts.forge = None;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let app = ws::router(Arc::new(host.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-secret"))
        .await
        .unwrap();
    (host, ws, server)
}

async fn send_json(ws: &mut Ws, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn recv_until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("ws frame before timeout")
            .expect("ws open")
            .expect("ws ok");
        if let Message::Text(text) = msg {
            let v: Value = serde_json::from_str(&text).unwrap();
            if pred(&v) {
                return v;
            }
        }
    }
}
