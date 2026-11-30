//! Lane P3-F slice 3: a Files tab save through the real host (known-workspace gate, version guard,
//! dedupe of a save without its contents).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn host(data: &std::path::Path) -> Host {
    let (store, _) = LaneAStore::open(data).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_sample: Duration::from_secs(3600),
        auto_settle_sweep: Duration::from_secs(3600),
        ..HostOptions::new(data.to_path_buf(), 1, "ui-token".into(), "/tmp".into())
    };
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        })),
        StallRecorder::open(data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

fn save(key: &str, cwd: &str, contents: &str, version: Option<&str>) -> ClientFrame {
    let mut frame = serde_json::json!({"type":"workspace_write_file","reqId":format!("r-{key}"),
        "clientRequestId":key,"cwd":cwd,"relativePath":"notes/a.md","contents":contents});
    if let Some(v) = version {
        frame["expectedVersion"] = v.into();
    }
    serde_json::from_value(frame).unwrap()
}

#[tokio::test]
async fn a_save_lands_only_in_a_workspace_a_thread_uses_and_honours_its_version() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    let cwd_str = cwd.to_str().unwrap().to_owned();
    let host = host(data.path()).await;

    // No thread uses this folder yet: refused, nothing written.
    let refused = host
        .command(save("k0", &cwd_str, "x", None))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "workspace_path_outside_root");
    assert!(!cwd.join("notes/a.md").exists());

    host.command(ClientFrame::StartThread {
        req_id: "r-t".into(),
        client_request_id: "t".into(),
        kind: ThreadKind::User,
        title: Some("t".into()),
        bot_id: None,
        parent: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        }),
        runtime_mode: None,
        cwd: Some(cwd_str.clone()),
        text: None,
        mode: None,
        side_chat_of: None,
        workspace_strategy: None,
        machine: None,
    })
    .await
    .unwrap();

    let saved = host
        .command(save("k1", &cwd_str, "hello", None))
        .await
        .unwrap();
    let written = saved.workspace_file_written.unwrap();
    assert_eq!(written.relative_path, "notes/a.md");
    assert_eq!(
        std::fs::read_to_string(cwd.join("notes/a.md")).unwrap(),
        "hello"
    );
    // A retry is the same save: the cached answer, nothing written twice.
    let again = host
        .command(save("k1", &cwd_str, "hello", None))
        .await
        .unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(
        again.workspace_file_written.unwrap().relative_path,
        "notes/a.md",
        "rebuilt from the retry"
    );
    // The same key with other contents is a conflict.
    let conflict = host
        .command(save("k1", &cwd_str, "other", None))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    // A stale version is refused and leaves the file alone.
    std::fs::write(cwd.join("notes/a.md"), "edited elsewhere").unwrap();
    let stale = host
        .command(save("k2", &cwd_str, "mine", written.version.as_deref()))
        .await
        .unwrap_err();
    assert_eq!(stale.reason, "changed_on_disk");
    assert_eq!(
        std::fs::read_to_string(cwd.join("notes/a.md")).unwrap(),
        "edited elsewhere"
    );
    host.shutdown().await;
}

/// Lane C review on 2c8a37e: a read reserves its clientRequestId with its arguments; an identical
/// repeat runs again, other arguments or another command on the same key are a conflict, both ways.
#[tokio::test]
async fn a_read_key_is_reserved_both_ways() {
    let data = tempfile::tempdir().unwrap();
    let host = host(data.path()).await;
    let read = |path: &str| serde_json::json!({"type":"workspace_read_file","clientRequestId":"k","cwd":"/w","relativePath":path});
    host.reserve_read("k", read("a.txt")).await.unwrap();
    host.reserve_read("k", read("a.txt")).await.unwrap();
    let other = host.reserve_read("k", read("b.txt")).await.unwrap_err();
    assert_eq!(other.reason, "idempotency_conflict");
    // A save on the read's key.
    let saved = host.command(save("k", "/w", "x", None)).await.unwrap_err();
    assert_eq!(saved.reason, "idempotency_conflict");
    // A read on a key a save already used.
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    let _ = host
        .command(save("k2", cwd.to_str().unwrap(), "x", None))
        .await;
    let reused = host.reserve_read("k2", read("a.txt")).await.unwrap_err();
    assert_eq!(reused.reason, "idempotency_conflict");
    host.shutdown().await;
}

/// Lane P3-F viewer prerequisite: `workspace_asset_url` through the real host mints a URL from the
/// shared asset service (P3-R) that serves the file over HTTP, and refuses with the read rules' v1
/// reasons.
#[tokio::test]
async fn a_workspace_asset_url_is_minted_and_served() {
    use futures_util::{SinkExt, StreamExt};
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    std::fs::write(cwd.join("logo.png"), b"\x89PNG\r\n\x1a\nbytes").unwrap();
    let cwd = cwd.to_str().unwrap().to_owned();
    let host = Arc::new(host(data.path()).await);
    let router = goat2_host::ws::router(host.clone() as Arc<dyn WsHost>)
        .merge(goat2_host::assets::router(host.assets().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    let mut ask = async |req: &str, rel: &str| -> serde_json::Value {
        let frame = serde_json::json!({"type":"workspace_asset_url","reqId":req,
            "clientRequestId":req,"cwd":cwd,"relativePath":rel});
        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            frame.to_string().into(),
        ))
        .await
        .unwrap();
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "command_result" && value["reqId"] == req {
                    return value;
                }
            }
        }
    };
    let minted = ask("u1", "logo.png").await;
    let relative = minted["value"]["assetUrl"]["relativeUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("{minted}"))
        .to_owned();
    assert!(
        relative.starts_with("/api/assets/") && relative.ends_with("/logo.png"),
        "{relative}"
    );
    let served = reqwest::get(format!("http://{addr}{relative}"))
        .await
        .unwrap();
    assert_eq!(served.status(), 200);
    assert_eq!(
        &served.bytes().await.unwrap()[..],
        b"\x89PNG\r\n\x1a\nbytes"
    );
    // Review on fcb161bd0: an asset URL needs no token once minted, so it never reaches a host file
    // outside the workspace (v1 workspaceAssetFile.ts inspectCanonicalWorkspaceFile): absolute and ~
    // paths, links leading out, .git and the host's data folder are refused at mint.
    let outside = tempfile::tempdir().unwrap();
    let secret = std::fs::canonicalize(outside.path())
        .unwrap()
        .join("secret.txt");
    std::fs::write(&secret, "secret").unwrap();
    let root = std::path::Path::new(&cwd);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, root.join("out.png")).unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/config"), "[core]").unwrap();
    let absolute = secret.to_str().unwrap().to_owned();
    let mut cases = vec![
        ("u2", "../x.png", "workspace_path_outside_root"),
        ("u3", "none.png", "operation_failed"),
        ("u4", absolute.as_str(), "workspace_path_outside_root"),
        ("u5", "~/.ssh/id_ed25519", "workspace_path_outside_root"),
        ("u6", ".git/config", "resolved_path_outside_root"),
    ];
    if cfg!(unix) {
        cases.push(("u7", "out.png", "resolved_path_outside_root"));
    }
    for (req, rel, reason) in cases {
        let refused = ask(req, rel).await;
        assert_eq!(refused["error"]["reason"], reason, "{rel}: {refused}");
    }
    // Checked again on every serve: the minted file swapped for a link out is not served.
    #[cfg(unix)]
    {
        std::fs::remove_file(root.join("logo.png")).unwrap();
        std::os::unix::fs::symlink(&secret, root.join("logo.png")).unwrap();
        let again = reqwest::get(format!("http://{addr}{relative}"))
            .await
            .unwrap();
        assert_eq!(again.status(), 404);
    }
}
