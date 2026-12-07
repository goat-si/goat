//! GitHub App sign-in end to end through the host's WebSocket (forge lane L2): the Settings frame runs a
//! device flow against a loopback fake GitHub, the stored App token then serves pull request reads
//! through lane F's lookup step 1, and sign-out removes it. Never a real forge.

use super::*;
use goat2_host::forge::github_app::{GithubAppConfig, GithubAppOptions, GithubEndpoints};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const APP_TOKEN: &str = "ghu_app_token_for_octocat";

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
                            "device_code": "dc-secret", "user_code": "WDJB-MJHT",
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
                            "refresh_token": "ghr_refresh", "refresh_token_expires_in": 15897600,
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

fn app_options(port: u16, configured: bool) -> GithubAppOptions {
    GithubAppOptions {
        config: configured.then(|| {
            GithubAppConfig::new("Iv23liTest", Some("GOAT for GitHub"), None, None).unwrap()
        }),
        endpoints: Some(Arc::new(move |host: &str| {
            (host == "github.com").then(|| GithubEndpoints {
                web: url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
                api: url::Url::parse(&format!("http://127.0.0.1:{port}/api/v3/")).unwrap(),
            })
        })),
        refresher: false,
        poll_unit: Duration::from_millis(20),
        clock: None,
    }
}

fn app_host_config(backend: Arc<MockScopedBackend>, app: GithubAppOptions) -> ForgeHostConfig {
    ForgeHostConfig {
        service: Some(ForgeService::with_credentials(backend)),
        pr_driver: Some(MockPrDriver::new()),
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        github_app: Some(app),
        ..Default::default()
    }
}

fn app_frame(id: &str, action: &str, host: Option<&str>) -> Value {
    let mut frame =
        json!({"type": "forge_github_app", "reqId": id, "clientRequestId": id, "action": action});
    if let Some(host) = host {
        frame["host"] = host.into();
    }
    frame
}

fn pr_get(id: &str, cwd: &str) -> Value {
    json!({
        "type": "pull_request_get", "reqId": id, "clientRequestId": id, "cwd": cwd,
        "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
        "includeDetail": true, "refresh": true,
    })
}

#[tokio::test]
async fn github_app_sign_in_serves_reads_and_signs_out() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:owner/repo.git",
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let port = fake_github().await;
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: APP_TOKEN.into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(app_host_config(backend.clone(), app_options(port, true))),
    )
    .await;
    let _thread = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    send_json(&mut ws, app_frame("status", "status", None)).await;
    let status = recv_until(&mut ws, |v| v["reqId"] == "status").await;
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["value"]["forgeGithubApp"]["configured"], true);
    assert_eq!(
        status["value"]["forgeGithubApp"]["hosts"][0]["state"],
        "signedOut"
    );

    // Not signed in yet: no stored credential and no CLI login in this test host.
    send_json(&mut ws, pr_get("before", &cwd)).await;
    let before = recv_until(&mut ws, |v| v["reqId"] == "before").await;
    assert_eq!(before["ok"], false, "{before}");

    // A host outside the allowlist is refused before any network call.
    send_json(
        &mut ws,
        app_frame("other", "start", Some("ghe.example.com")),
    )
    .await;
    let other = recv_until(&mut ws, |v| v["reqId"] == "other").await;
    assert_eq!(other["error"]["reason"], "invalid_request", "{other}");

    send_json(&mut ws, app_frame("start", "start", Some("github.com"))).await;
    let started = recv_until(&mut ws, |v| v["reqId"] == "start").await;
    let pending = &started["value"]["forgeGithubApp"]["hosts"][0];
    assert_eq!(pending["state"], "pending", "{started}");
    assert_eq!(pending["prompt"]["userCode"], "WDJB-MJHT");
    assert!(!started.to_string().contains("dc-secret"));

    // Wait (bounded) for the host's poll to finish the sign-in.
    let mut signed_in = Value::Null;
    for i in 0..200 {
        let id = format!("poll-{i}");
        send_json(&mut ws, app_frame(&id, "status", None)).await;
        let reply = recv_until(&mut ws, |v| v["reqId"] == id.as_str()).await;
        if reply["value"]["forgeGithubApp"]["hosts"][0]["state"] == "signedIn" {
            signed_in = reply;
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll (200 x 50 ms) until the host-side flow reports signedIn.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let row = &signed_in["value"]["forgeGithubApp"]["hosts"][0];
    assert_eq!(row["account"], "octocat", "{signed_in}");
    assert!(!signed_in.to_string().contains(APP_TOKEN));

    // Lane F's lookup step 1 now serves the App token to the PR read.
    send_json(&mut ws, pr_get("after", &cwd)).await;
    let after = recv_until(&mut ws, |v| v["reqId"] == "after").await;
    assert_eq!(after["ok"], true, "{after}");
    assert_eq!(after["value"]["pullRequestDetail"]["headSha"], "deadbeef");
    assert!(backend.calls.load(Ordering::SeqCst) >= 1);

    send_json(&mut ws, app_frame("out", "signOut", Some("github.com"))).await;
    let out = recv_until(&mut ws, |v| v["reqId"] == "out").await;
    assert_eq!(
        out["value"]["forgeGithubApp"]["hosts"][0]["state"], "signedOut",
        "{out}"
    );
    let calls = backend.calls.load(Ordering::SeqCst);
    send_json(&mut ws, pr_get("signed-out", &cwd)).await;
    let refused = recv_until(&mut ws, |v| v["reqId"] == "signed-out").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), calls);

    // A machine this host cannot reach is refused (another machine of the mesh runs it there:
    // tests/remote_source_control.rs).
    let mut remote = app_frame("remote", "status", None);
    remote["machine"] = json!({"nodeId": "peer", "name": "Peer"});
    send_json(&mut ws, remote).await;
    let remote = recv_until(&mut ws, |v| v["reqId"] == "remote" || v["type"] == "error").await;
    assert_ne!(remote["ok"], true, "{remote}");
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn github_app_sign_in_without_an_app_is_hidden_with_a_reason() {
    let data = tempfile::tempdir().unwrap();
    let port = fake_github().await;
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: APP_TOKEN.into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(app_host_config(backend, app_options(port, false))),
    )
    .await;
    send_json(&mut ws, app_frame("status", "status", None)).await;
    let status = recv_until(&mut ws, |v| v["reqId"] == "status").await;
    assert_eq!(
        status["value"]["forgeGithubApp"]["configured"], false,
        "{status}"
    );
    assert!(
        status["value"]["forgeGithubApp"]["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("github-app.json")
    );
    send_json(&mut ws, app_frame("start", "start", Some("github.com"))).await;
    let start = recv_until(&mut ws, |v| v["reqId"] == "start").await;
    assert_eq!(start["error"]["reason"], "not_available", "{start}");
    host.shutdown().await;
    server.abort();
}
