//! Lane P3-F slice 3: a Files tab save through the real host (known-workspace gate, version guard,
//! dedupe of a save without its contents).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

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
        "clientRequestId":key,"cwd":cwd,"threadId":"missing-thread","relativePath":"notes/a.md","contents":contents});
    if let Some(v) = version {
        frame["expectedVersion"] = v.into();
    }
    serde_json::from_value(frame).unwrap()
}

fn thread_save(key: &str, cwd: &str, thread: &str, path: &str, contents: &str) -> ClientFrame {
    serde_json::from_value(
        serde_json::json!({"type":"workspace_write_file", "reqId":key,
        "clientRequestId":key, "cwd":cwd, "threadId":thread, "relativePath":path,
        "contents":contents}),
    )
    .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn thread_media_asset_urls_enforce_ownership_through_ws_and_http() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{
        EngineConfig, EngineDriver, EngineRef, FollowUpMode, ThreadCreated, ThreadId,
    };
    use sha2::{Digest, Sha256};
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let id = ThreadId::new("media-test");
    let uuid = "01234567-89ab-cdef-0123-456789abcdef";
    let (store, _) = LaneAStore::open(data.path()).unwrap();
    let engine: EngineConfig = serde_json::from_value(serde_json::json!({"providerInstanceId":"antigravity-test","modelSelection":{"instanceId":"antigravity-test","model":"test"},"runtimeMode":"full-access","cwd":cwd})).unwrap();
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "media".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: Some(EngineRef {
                    driver: EngineDriver::Antigravity,
                    id: uuid.into(),
                }),
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
            },
        )
        .unwrap();
    drop(store);
    let key = Sha256::digest(b"antigravity-test")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let brain = data
        .path()
        .join("providers/antigravity")
        .join(key)
        .join("antigravity-acp/brain")
        .join(uuid)
        .join(".system_generated/steps/24/media_0.png");
    let blob = data.path().join("threads/media-test/blobs/shot.png");
    let other = data.path().join("threads/other/blobs/shot.png");
    let fake = brain.with_file_name("fake.png");
    let png = b"\x89PNG\r\n\x1a\nfixture";
    for path in [&brain, &blob, &other, &fake] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            if path == &fake {
                b"<html>".as_slice()
            } else {
                png.as_slice()
            },
        )
        .unwrap();
    }
    let host = Arc::new(host(data.path()).await);
    let router = goat2_host::ws::router(host.clone() as Arc<dyn WsHost>)
        .merge(goat2_host::assets::router(host.assets().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    let mut ask = async |req: &str, path: &str, thread: Option<&str>| -> serde_json::Value {
        let mut frame = serde_json::json!({"type":"workspace_asset_url","reqId":req,"clientRequestId":req,"cwd":cwd,"relativePath":path});
        if let Some(thread) = thread {
            frame["threadId"] = thread.into();
        }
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
    for (req, path) in [("brain", &brain), ("blob", &blob)] {
        let response = ask(req, path.to_str().unwrap(), Some(id.as_str())).await;
        let relative = response["value"]["assetUrl"]["relativeUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("{response}"));
        let response = reqwest::get(format!("http://{addr}{relative}"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "image/png");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(&response.bytes().await.unwrap()[..], png);
        let ranged = reqwest::Client::new()
            .get(format!("http://{addr}{relative}"))
            .header("range", "bytes=0-3")
            .send()
            .await
            .unwrap();
        assert_eq!(ranged.status(), 206);
        assert_eq!(ranged.headers()["content-type"], "image/png");
        assert_eq!(ranged.headers()["x-content-type-options"], "nosniff");
        assert_eq!(&ranged.bytes().await.unwrap()[..], &png[..4]);
    }
    for (req, path, thread) in [
        ("no-thread", brain.to_str().unwrap(), None),
        ("passwd", "/etc/passwd", Some(id.as_str())),
        ("other", other.to_str().unwrap(), Some(id.as_str())),
        ("fake", fake.to_str().unwrap(), Some(id.as_str())),
    ] {
        let response = ask(req, path, thread).await;
        assert_eq!(
            response["error"]["reason"], "workspace_path_outside_root",
            "{response}"
        );
    }
    host.shutdown().await;
    server.abort();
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
    assert_eq!(refused.reason, "thread_not_found");
    assert!(!cwd.join("notes/a.md").exists());

    let started = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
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
            project_id: None,
        })
        .await
        .unwrap();
    let thread = started.thread_id.unwrap().to_string();

    let save_thread = |key: &str, contents: &str, version: Option<&str>| {
        let mut frame = serde_json::to_value(save(key, &cwd_str, contents, version)).unwrap();
        frame["threadId"] = thread.clone().into();
        serde_json::from_value(frame).unwrap()
    };

    let saved = host
        .command(save_thread("k1", "hello", None))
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
        .command(save_thread("k1", "hello", None))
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
        .command(save_thread("k1", "other", None))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    // A stale version is refused and leaves the file alone.
    std::fs::write(cwd.join("notes/a.md"), "edited elsewhere").unwrap();
    let stale = host
        .command(save_thread("k2", "mine", written.version.as_deref()))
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
    assert_eq!(served.headers()["accept-ranges"], "bytes");
    assert_eq!(
        &served.bytes().await.unwrap()[..],
        b"\x89PNG\r\n\x1a\nbytes"
    );
    // Pages of a large file (v1 LargeTextViewer fetches 16 KB with a Range header): 206 with only
    // those bytes, a suffix range, and 416 past the end.
    let http = reqwest::Client::new();
    let ranged = |range: &'static str| {
        http.get(format!("http://{addr}{relative}"))
            .header("range", range)
            .send()
    };
    let first = ranged("bytes=0-3").await.unwrap();
    assert_eq!(first.status(), 206);
    assert_eq!(first.headers()["content-range"], "bytes 0-3/13");
    assert_eq!(&first.bytes().await.unwrap()[..], b"\x89PNG");
    let tail = ranged("bytes=-5").await.unwrap();
    assert_eq!(tail.status(), 206);
    assert_eq!(tail.headers()["content-range"], "bytes 8-12/13");
    assert_eq!(&tail.bytes().await.unwrap()[..], b"bytes");
    let past = ranged("bytes=40-").await.unwrap();
    assert_eq!(past.status(), 416);
    assert_eq!(past.headers()["content-range"], "bytes */13");
    // S14: the app page comes from the desktop's own scheme, so the large-text viewer's Range fetch is
    // cross-origin: answers carry v1's non-credentialed wildcard CORS and expose Content-Range, and a
    // preflight for the Range header is allowed.
    let cross = http
        .get(format!("http://{addr}{relative}"))
        .header("origin", "goat2://app")
        .header("range", "bytes=0-3")
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status(), 206);
    assert_eq!(cross.headers()["access-control-allow-origin"], "*");
    assert!(
        cross.headers()["access-control-expose-headers"]
            .to_str()
            .unwrap()
            .contains("content-range")
    );
    assert!(
        !cross
            .headers()
            .contains_key("access-control-allow-credentials")
    );
    let preflight = http
        .request(reqwest::Method::OPTIONS, format!("http://{addr}{relative}"))
        .header("origin", "goat2://app")
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "range")
        .send()
        .await
        .unwrap();
    assert!(preflight.status().is_success(), "{}", preflight.status());
    assert_eq!(preflight.headers()["access-control-allow-origin"], "*");
    assert!(
        preflight.headers()["access-control-allow-headers"]
            .to_str()
            .unwrap()
            .contains("range")
    );
    let missing = http
        .get(format!("http://{addr}/api/assets/nope/x.png"))
        .header("origin", "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
    assert_eq!(missing.headers()["access-control-allow-origin"], "*");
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

/// The asset route's Range rules (RFC 9110 14.1.2, one range; anything else serves the whole file).
#[test]
fn asset_ranges_follow_http() {
    use goat2_host::assets::{MAX_WORKSPACE_FILE, RangeAsk, parse_range};
    assert_eq!(parse_range(None, 10), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=2-4"), 10), RangeAsk::Bytes(2, 4));
    assert_eq!(parse_range(Some("bytes=2-"), 10), RangeAsk::Bytes(2, 9));
    assert_eq!(parse_range(Some("bytes=5-99"), 10), RangeAsk::Bytes(5, 9));
    assert_eq!(parse_range(Some("bytes=-3"), 10), RangeAsk::Bytes(7, 9));
    assert_eq!(parse_range(Some("bytes=-30"), 10), RangeAsk::Bytes(0, 9));
    assert_eq!(parse_range(Some("bytes=10-"), 10), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=-0"), 10), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=0-1"), 0), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=0-1,4-5"), 10), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=4-2"), 10), RangeAsk::Whole);
    assert_eq!(parse_range(Some("items=0-1"), 10), RangeAsk::Whole);
    assert_eq!(
        parse_range(Some("bytes=0-"), u64::MAX),
        RangeAsk::Bytes(0, MAX_WORKSPACE_FILE - 1)
    );
}

/// Lane P3-F git colours: \`workspace_git_status\` through the real host reserves its key like the
/// other workspace reads: an identical repeat asks git again, the same key with another \`cwd\` is a
/// conflict.
#[tokio::test]
async fn a_git_status_key_is_reserved_and_rerun() {
    use futures_util::{SinkExt, StreamExt};
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    std::fs::write(cwd.join("a.txt"), "a").unwrap();
    let init = goat2_host_testkit::git()
        .args(["init", "-q"])
        .current_dir(&cwd)
        .status()
        .unwrap();
    assert!(init.success());
    // Hermetic: the machine's global excludes must not hide a.txt (lane G 2026-11-30).
    std::fs::write(cwd.join(".git/no-global-excludes"), b"").unwrap();
    let config = goat2_host_testkit::git()
        .args(["config", "core.excludesFile"])
        .arg(cwd.join(".git/no-global-excludes"))
        .current_dir(&cwd)
        .status()
        .unwrap();
    assert!(config.success());
    let cwd = cwd.to_str().unwrap().to_owned();
    let host = Arc::new(host(data.path()).await);
    let router = goat2_host::ws::router(host.clone() as Arc<dyn WsHost>);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    let mut ask = async |req: &str, cwd: &str| -> serde_json::Value {
        let frame = serde_json::json!({"type":"workspace_git_status","reqId":req,
            "clientRequestId":"kg","cwd":cwd});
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
    let first = ask("g1", &cwd).await;
    assert_eq!(
        first["value"]["workspaceGitStatus"]["entries"],
        serde_json::json!([{"path": "a.txt", "status": "untracked"}]),
        "{first}"
    );
    std::fs::write(std::path::Path::new(&cwd).join("b.txt"), "b").unwrap();
    let again = ask("g2", &cwd).await;
    assert_eq!(
        again["value"]["workspaceGitStatus"]["entries"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "{again}"
    );
    let other = ask("g3", "/elsewhere").await;
    assert_eq!(other["error"]["reason"], "idempotency_conflict", "{other}");
    host.shutdown().await;
}

/// Lane P3-F search frames through the real host: names from the kept index, lines read afresh
/// for a repeated key, and the key reserved with its arguments like every Files read.
#[tokio::test]
async fn workspace_search_frames_answer_and_reserve_their_key() {
    use futures_util::{SinkExt, StreamExt};
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let host = Arc::new(host(data.path()).await);
    let router = goat2_host::ws::router(host.clone() as Arc<dyn WsHost>);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    let mut ask = async |frame: serde_json::Value| -> serde_json::Value {
        let req = frame["reqId"].clone();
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
    let names = ask(
        serde_json::json!({"type":"workspace_search_entries","reqId":"s1",
        "clientRequestId":"ks","input":{"cwd":cwd,"query":"main","limit":10}}),
    )
    .await;
    assert_eq!(
        names["value"]["workspaceSearchEntries"],
        serde_json::json!({"entries":[{"path":"src/main.rs","kind":"file"}],"truncated":false}),
        "{names}"
    );
    let lines = |req: &str| {
        serde_json::json!({"type":"workspace_search_contents","reqId":req,
            "clientRequestId":"kc","input":{"cwd":cwd,"query":"fn","limit":10,
            "caseSensitive":true,"wholeWord":true,"useRegex":false}})
    };
    let first = ask(lines("c1")).await;
    let found = &first["value"]["workspaceSearchContents"]["matches"];
    assert_eq!(found.as_array().map(Vec::len), Some(1), "{first}");
    assert_eq!(found[0]["lineContent"], "fn main() {}", "{first}");
    std::fs::write(root.join("src/lib.rs"), "fn lib() {}\n").unwrap();
    let again = ask(lines("c2")).await;
    assert_eq!(
        again["value"]["workspaceSearchContents"]["matches"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "{again}"
    );
    let other = ask(
        serde_json::json!({"type":"workspace_search_entries","reqId":"s2",
        "clientRequestId":"ks","input":{"cwd":cwd,"query":"lib","limit":10}}),
    )
    .await;
    assert_eq!(other["error"]["reason"], "idempotency_conflict", "{other}");
    let missing = ask(
        serde_json::json!({"type":"workspace_search_entries","reqId":"s3",
        "clientRequestId":"km","input":{"cwd":"/no/such/workspace","query":"a","limit":10}}),
    )
    .await;
    assert_eq!(
        missing["error"]["reason"], "workspace_root_not_found",
        "{missing}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn worktree_thread_authorizes_saves_only_in_its_worktree_not_main_checkout() {
    let data = tempfile::tempdir().unwrap();
    let main_repo = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let main_path = std::fs::canonicalize(main_repo.path()).unwrap();
    let wt_path = std::fs::canonicalize(worktree.path()).unwrap();
    let main_str = main_path.to_str().unwrap().to_owned();
    let wt_str = wt_path.to_str().unwrap().to_owned();

    let (store, _) = LaneAStore::open(data.path()).unwrap();
    let store = Arc::new(store);
    let make_bot_wt = |id: &str, path: &str, preparation: Option<&str>| {
        let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.engine.cwd = main_str.clone();
        let workspace: goat2_contracts::ThreadWorkspace =
            serde_json::from_value(serde_json::json!({
                "mode": "worktree",
                "root": main_str,
                "worktreePath": path,
                "branch": "goat2/bot-wt",
                "baseRef": "main",
                "managed": true,
                "preparation": preparation
            }))
            .unwrap();
        store
            .create(
                &goat2_contracts::ThreadId::new(id),
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::Bot,
                    title: "bot-wt".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: Some(workspace),
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();
    };
    make_bot_wt("thr-bot-wt", &wt_str, None);
    make_bot_wt("thr-preparing", &wt_str, Some("preparing"));
    make_bot_wt("thr-failed", &wt_str, Some("failed"));
    let missing_path = wt_path
        .join("missing-worktree")
        .to_string_lossy()
        .into_owned();
    make_bot_wt("thr-missing-wt", &missing_path, Some("ready"));
    let mut root_card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    root_card.engine.cwd = main_str.clone();
    store
        .create(
            &goat2_contracts::ThreadId::new("thr-root"),
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "root".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: root_card.engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
            },
        )
        .unwrap();

    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_sample: Duration::from_secs(3600),
        auto_settle_sweep: Duration::from_secs(3600),
        ..HostOptions::new(
            data.path().to_path_buf(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        )
    };
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(data.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // The supplied root cannot redirect a worktree thread's write.
    host.command(thread_save(
        "k-main",
        &main_str,
        "thr-bot-wt",
        "notes/a.md",
        "worktree",
    ))
    .await
    .unwrap();
    assert!(!main_path.join("notes/a.md").exists());
    assert_eq!(
        std::fs::read_to_string(wt_path.join("notes/a.md")).unwrap(),
        "worktree"
    );
    host.command(thread_save(
        "k-root",
        &wt_str,
        "thr-root",
        "root-only",
        "root",
    ))
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(main_path.join("root-only")).unwrap(),
        "root"
    );
    assert!(!wt_path.join("root-only").exists());

    // The thread's worktree IS authorized.
    let ok = host
        .command(thread_save(
            "k-wt",
            &wt_str,
            "thr-bot-wt",
            "notes/a.md",
            "in worktree",
        ))
        .await
        .unwrap();
    assert_eq!(
        ok.workspace_file_written.unwrap().relative_path,
        "notes/a.md"
    );
    let escaped = host
        .command(thread_save(
            "k-escape",
            &main_str,
            "thr-bot-wt",
            "escape-parent/../../outside",
            "x",
        ))
        .await
        .unwrap_err();
    assert_eq!(escaped.reason, "workspace_path_outside_root");
    assert!(!wt_path.join("escape-parent").exists());
    let missing = host
        .command(thread_save(
            "k-missing",
            &main_str,
            "not-a-thread",
            "missing-parent/a",
            "x",
        ))
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "thread_not_found");
    assert!(!main_path.join("missing-parent").exists());
    for thread in ["thr-preparing", "thr-failed", "thr-missing-wt"] {
        let refused = host
            .command(thread_save(
                thread,
                &main_str,
                thread,
                "blocked-parent/no-write",
                "x",
            ))
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "not_available");
    }
    let mut remote = serde_json::to_value(thread_save(
        "k-remote", &main_str, "thr-root", "remote", "x",
    ))
    .unwrap();
    remote["machine"] = serde_json::json!({"nodeId":"other-machine", "name":"Other"});
    let refused = host
        .command(serde_json::from_value(remote).unwrap())
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "thread_not_found");
    assert!(!main_path.join("remote").exists());
    assert!(!main_path.join("blocked-parent").exists());
    assert!(!wt_path.join("blocked-parent").exists());
    assert_eq!(
        std::fs::read_to_string(wt_path.join("notes/a.md")).unwrap(),
        "in worktree"
    );
    host.shutdown().await;
}
