//! Two-host integration tests for Settings > Source Control on another machine over Pen 2
//! (`ui_remote_settings.source_control/1`, `PeerRpcBody::UiSettings`): Mac A's window checks Mac B's
//! git and forge CLIs and runs Mac B's GitHub App device sign-in against a loopback fake GitHub. The
//! token stays on Mac B; only the user code and verification URL come back. Workers, voters,
//! phones and older peers are refused.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use goat2_contracts::ClientFrame;
use goat2_host::forge::github_app::{GithubAppConfig, GithubAppOptions, GithubEndpoints};
use goat2_host::forge::host::ForgeHostConfig;
use goat2_host::forge::protocol::{
    ForgeProviderStatus as ProtoProviderStatus, ProviderAuth as ProtoProviderAuth,
};
use goat2_host::forge::{ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef};
use goat2_host::ws::peer::PeerRole;
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod remote_settings_support;
use remote_settings_support::*;

const APP_TOKEN: &str = "ghu_remote_app_token_for_octocat";
const DEVICE_CODE: &str = "dc-remote-secret";

/// A minimal GitHub: device code, one token grant (after one pending poll) and GET /user.
async fn fake_github() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let polls = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let polls = polls.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let Ok(n) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(end) = text.find("\r\n\r\n") else {
                        continue;
                    };
                    let length = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + length {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let path = text.split(' ').nth(1).unwrap_or("").to_owned();
                let (status, body) = match path.as_str() {
                    "/login/device/code" => (
                        200,
                        json!({
                            "device_code": DEVICE_CODE, "user_code": "WDJB-MJHT",
                            "verification_uri": format!("http://127.0.0.1:{port}/login/device"),
                            "expires_in": 900, "interval": 1,
                        }),
                    ),
                    "/login/oauth/access_token" if polls.fetch_add(1, Ordering::SeqCst) == 0 => {
                        (200, json!({"error": "authorization_pending"}))
                    }
                    "/login/oauth/access_token" => (
                        200,
                        json!({
                            "access_token": APP_TOKEN, "expires_in": 28800,
                            "refresh_token": "ghr_remote_refresh", "refresh_token_expires_in": 15897600,
                        }),
                    ),
                    "/api/v3/user" if text.contains(&format!("Bearer {APP_TOKEN}")) => {
                        (200, json!({"login": "octocat"}))
                    }
                    _ => (401, json!({"message": "Bad credentials"})),
                };
                let body = body.to_string();
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    port
}

/// Mac B's forge CLIs: its gh is signed in as an account Mac A does not have.
struct MacBCli;

#[async_trait::async_trait]
impl ForgeBackend for MacBCli {
    async fn read_pull_request(
        &self,
        _request: &PullRequestRef,
    ) -> Result<goat2_contracts::PullRequestSummary, ForgeBackendError> {
        Err(Box::new(goat2_host::forge::ForgeError::Unavailable))
    }
    async fn read_providers(
        &self,
        _request: &PullRequestRef,
    ) -> Result<Vec<ProtoProviderStatus>, ForgeBackendError> {
        Ok(vec![ProtoProviderStatus {
            kind: "github".into(),
            label: "GitHub".into(),
            executable: Some("gh".into()),
            status: "available".into(),
            version: Some("2.65.0".into()),
            install_hint: "Install gh".into(),
            detail: None,
            token_diagnostics: None,
            auth: ProtoProviderAuth {
                status: "authenticated".into(),
                account: Some("mac-b-octocat".into()),
                host: Some("github.com".into()),
                detail: None,
                accounts: None,
            },
        }])
    }
}

fn b_forge(port: u16) -> ForgeHostConfig {
    ForgeHostConfig {
        service: Some(ForgeService::new(Arc::new(MacBCli))),
        github_app: Some(GithubAppOptions {
            config: Some(
                GithubAppConfig::new("Iv23liTest", Some("GOAT for GitHub"), None, None).unwrap(),
            ),
            endpoints: Some(Arc::new(move |host: &str| {
                (host == "github.com").then(|| GithubEndpoints {
                    web: url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
                    api: url::Url::parse(&format!("http://127.0.0.1:{port}/api/v3/")).unwrap(),
                })
            })),
            refresher: false,
            poll_unit: Duration::from_millis(20),
            clock: None,
        }),
        ..Default::default()
    }
}

/// True when any file under `dir` holds `needle` (settings, credential stores, logs, the event store).
fn tree_contains(dir: &std::path::Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => tree_contains(&path, needle),
            Ok(t) if t.is_file() => std::fs::read(&path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
                .unwrap_or(false),
            _ => false,
        }
    })
}

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

fn app(id: &str, action: &str, host: Option<&str>) -> Value {
    let mut frame = json!({"type": "forge_github_app", "clientRequestId": id, "action": action,
        "machine": remote_machine()});
    if let Some(host) = host {
        frame["host"] = host.into();
    }
    frame
}

#[tokio::test]
async fn host_status_advertises_remote_source_control() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let frame = read_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs"
    })
    .await;
    // Clients send Source Control for another machine only to a host that says it forwards them.
    assert_eq!(frame["remoteSourceControl"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn github_app_sign_in_runs_on_the_target_and_its_token_stays_there() {
    let port = fake_github().await;
    let mesh = Mesh::with_b_forge(Some(b_forge(port))).await;
    let mut ws = mesh.connect().await;

    // Mac A has no GitHub App; Mac B has one: the answer is Mac B's.
    let status = command(&mut ws, "st-1", app("st-k1", "status", None)).await;
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(
        status["value"]["forgeGithubApp"]["configured"], true,
        "{status}"
    );
    let home = command(
        &mut ws,
        "home-st",
        json!({"type": "forge_github_app", "clientRequestId": "home-k", "action": "status"}),
    )
    .await;
    assert_ne!(
        home["value"]["forgeGithubApp"]["configured"], true,
        "{home}"
    );

    let started = command(
        &mut ws,
        "start-1",
        app("start-k1", "start", Some("github.com")),
    )
    .await;
    let row = &started["value"]["forgeGithubApp"]["hosts"][0];
    assert_eq!(row["state"], "pending", "{started}");
    assert_eq!(row["prompt"]["userCode"], "WDJB-MJHT", "{started}");
    assert!(
        row["prompt"]["verificationUri"]
            .as_str()
            .unwrap()
            .ends_with("/login/device")
    );
    assert!(!started.to_string().contains(DEVICE_CODE), "{started}");

    // Mac B polls GitHub; Mac A reads its status until it is signed in (bounded).
    let mut signed_in = Value::Null;
    for i in 0..200 {
        let id = format!("poll-{i}");
        let reply = command(&mut ws, &id, app(&format!("poll-k{i}"), "status", None)).await;
        if reply["value"]["forgeGithubApp"]["hosts"][0]["state"] == "signedIn" {
            signed_in = reply;
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll (200 x 50 ms) until the target's flow reports signedIn.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        signed_in["value"]["forgeGithubApp"]["hosts"][0]["account"], "octocat",
        "{signed_in}"
    );
    for reply in [&status, &started, &signed_in] {
        let text = reply.to_string();
        assert!(
            !text.contains(APP_TOKEN)
                && !text.contains("ghr_remote_refresh")
                && !text.contains(DEVICE_CODE),
            "{text}"
        );
    }
    for secret in [APP_TOKEN, "ghr_remote_refresh", DEVICE_CODE] {
        assert!(
            !tree_contains(mesh.a.data_dir(), secret),
            "Mac A's data dir holds a credential"
        );
    }
    // Mac B itself reports the sign-in: the credential lives there.
    let own = goat2_host::api::WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({"type": "forge_github_app", "reqId": "b", "clientRequestId": "b-own", "action": "status"})).unwrap(),
    )
    .await
    .unwrap();
    let own = serde_json::to_value(own).unwrap();
    assert_eq!(
        own["forgeGithubApp"]["hosts"][0]["state"], "signedIn",
        "{own}"
    );

    let out = command(
        &mut ws,
        "out-1",
        app("out-k1", "signOut", Some("github.com")),
    )
    .await;
    assert_eq!(
        out["value"]["forgeGithubApp"]["hosts"][0]["state"], "signedOut",
        "{out}"
    );

    // Mac B's CLIs, checked from Mac A: no thread, no folder.
    let providers = command(
        &mut ws,
        "fp-1",
        json!({"type": "forge_providers", "clientRequestId": "fp-k1", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(providers["ok"], true, "{providers}");
    assert_eq!(
        providers["value"]["forgeProviders"][0]["auth"]["account"], "mac-b-octocat",
        "{providers}"
    );
    let with_folder = command(&mut ws, "fp-2", json!({"type": "forge_providers", "clientRequestId": "fp-k2", "cwd": "/Users/a/repo", "machine": remote_machine()})).await;
    assert_eq!(with_folder["ok"], false, "{with_folder}");
    mesh.close().await;
}

#[tokio::test]
async fn source_control_denies_worker_voter_and_phone_peers() {
    let port = fake_github().await;
    let mesh = Mesh::with_b_forge(Some(b_forge(port))).await;
    let mut ws = mesh.connect().await;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        for (kind, frame) in [
            (
                "start",
                app(&format!("s-{label}"), "start", Some("github.com")),
            ),
            ("status", app(&format!("t-{label}"), "status", None)),
            (
                "fp",
                json!({"type": "forge_providers", "clientRequestId": format!("f-{label}"), "machine": remote_machine()}),
            ),
        ] {
            let res = command(&mut ws, &format!("{kind}-{label}"), frame).await;
            assert_eq!(res["ok"], false, "{label} {kind} must be denied: {res}");
        }
    }
    // A full peer whose thread control was taken away may still read the status, but never start,
    // cancel or end a sign-in there (the same trust as starting a thread there).
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    mesh.access.deny_capability_for_test(
        "node-a",
        goat2_host::ws::peer::PeerCapability::ControlThreads,
    );
    let read = command(&mut ws, "nc-status", app("nc-st", "status", None)).await;
    assert_eq!(read["ok"], true, "{read}");
    for action in ["start", "cancel", "signOut"] {
        let res = command(
            &mut ws,
            &format!("nc-{action}"),
            app(&format!("nc-k-{action}"), action, Some("github.com")),
        )
        .await;
        assert_eq!(res["ok"], false, "{action} without thread control: {res}");
    }
    // Nothing started on Mac B.
    let own = goat2_host::api::WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({"type": "forge_github_app", "reqId": "b", "clientRequestId": "b-own", "action": "status"})).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(own).unwrap()["forgeGithubApp"]["hosts"][0]["state"],
        "signedOut"
    );

    // A phone's own socket never pivots to another machine for these; a thread's forge check stays a panel read.
    for raw in [
        json!({"type": "forge_providers", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "forge_github_app", "reqId": "r", "clientRequestId": "c", "action": "status", "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    let thread_check: ClientFrame = serde_json::from_value(json!({
        "type": "forge_providers", "reqId": "r", "clientRequestId": "c", "threadId": "t1", "machine": remote_machine()
    }))
    .unwrap();
    assert_ne!(
        phone_frame_policy(&thread_check),
        PhoneFramePolicy::LocalUiOnly
    );
    mesh.close().await;
}

/// A target that does not advertise Source Control answers `remote_outdated` before the request
/// leaves this host (an older peer would refuse the whole frame).
#[tokio::test]
async fn source_control_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    for (req, frame) in [
        ("old-start", app("k1", "start", Some("github.com"))),
        (
            "old-fp",
            json!({"type": "forge_providers", "clientRequestId": "k2", "machine": remote_machine()}),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    }
    a.host.shutdown().await;
    server.abort();
}
