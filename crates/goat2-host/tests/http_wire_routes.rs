//! The read routes the host layers with `goat2_host_ws::http_wire::snapshot` (Perf-R3): a fleet
//! read gets a weak `ETag` and `304`, and a `Cache-Control: no-store` answer (code cell scripts)
//! leaves untouched, with no encoding, no validator and no `304`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_host::config::{EngineChoice, HostConfig};

const TOKEN: &str = "http-wire-routes-ui-token-4821";

#[tokio::test]
async fn fleet_reads_get_validators_and_no_store_scripts_pass_through() {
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
    let bearer = format!("Bearer {TOKEN}");
    let client = reqwest::Client::new();
    let drain = format!("{base}/api/fleet/drain-state");

    let first = client
        .get(&drain)
        .header("Authorization", &bearer)
        .header("Accept-Encoding", "zstd")
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), reqwest::StatusCode::OK);
    let etag = first
        .headers()
        .get("etag")
        .expect("fleet read ETag")
        .clone();
    assert!(etag.to_str().unwrap().starts_with("W/\""), "{etag:?}");
    let vary = first.headers().get_all("vary").iter();
    assert!(
        vary.map(|v| v.to_str().unwrap())
            .any(|v| v.contains("Accept-Encoding"))
    );
    let json: serde_json::Value = serde_json::from_slice(&first.bytes().await.unwrap()).unwrap();
    assert!(json.get("drainStates").is_some(), "{json}");

    let again = client
        .get(&drain)
        .header("Authorization", &bearer)
        .header("If-None-Match", etag.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), reqwest::StatusCode::NOT_MODIFIED);
    assert!(again.bytes().await.unwrap().is_empty());

    // A refused read is not buffered or tagged.
    let refused = client
        .get(&drain)
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(refused.headers().get("etag").is_none());

    // Code cell scripts answer `no-store`: never compressed, tagged or answered with 304.
    let script = "const step = 'redacted';\n".repeat(200);
    let blob = running
        .host
        .ephemeral_script_store()
        .insert("t_wire", "req_wire", script.clone());
    let url = format!("{base}/api/threads/t_wire/code-cell-scripts/{blob}");
    for validator in [None, Some("*")] {
        let mut req = client
            .get(&url)
            .header("Authorization", &bearer)
            .header("Accept-Encoding", "zstd");
        if let Some(value) = validator {
            req = req.header("If-None-Match", value);
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert_eq!(res.headers().get("cache-control").unwrap(), "no-store");
        assert!(res.headers().get("content-encoding").is_none());
        assert!(res.headers().get("etag").is_none());
        let json: serde_json::Value = res.json().await.unwrap();
        assert_eq!(json["script"], script.as_str());
    }
    running.shutdown().await;
}
