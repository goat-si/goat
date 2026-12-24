//! The desktop stage and last-picture routes: bearer token first, nothing cached, bounded input.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_host::config::{EngineChoice, HostConfig};
use reqwest::{Method, StatusCode};

const TOKEN: &str = "stage-routes-ui-token-7316";

#[tokio::test]
async fn stage_routes_need_the_token_and_are_never_cached() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some(TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    })
    .await
    .unwrap();
    let base = format!("http://127.0.0.1:{}", running.ready.port);
    let client = reqwest::Client::new();
    // A host without computer use has no stage and no picture.
    for (method, path, with_token) in [
        (
            Method::GET,
            "/api/computer-use/stage/foreground",
            StatusCode::NOT_FOUND,
        ),
        (
            Method::POST,
            "/api/computer-use/stage/place",
            StatusCode::NOT_FOUND,
        ),
        (
            Method::POST,
            "/api/computer-use/stage/restore",
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "/api/threads/t-1/computer-use/final-frame",
            StatusCode::NO_CONTENT,
        ),
    ] {
        let url = format!("{base}{path}");
        let refused = client.request(method.clone(), &url).send().await.unwrap();
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{path}");
        let answer = client
            .request(method, &url)
            .header("Authorization", format!("Bearer {TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), with_token, "{path}");
        assert_eq!(answer.headers()["cache-control"], "no-store", "{path}");
    }
    running.shutdown().await;
}
