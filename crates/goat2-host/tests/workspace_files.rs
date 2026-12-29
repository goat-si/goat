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
    // The second thread is the owner's too; its images show in the first one.
    let neighbour = ThreadId::new("media-neighbour");
    for id in [&id, &neighbour] {
        store
            .create(
                id,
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
                    engine: engine.clone(),
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }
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
    let theirs = data.path().join("threads/media-neighbour/blobs/shot.png");
    let their_card = data.path().join("threads/media-neighbour/card.png");
    let fake = brain.with_file_name("fake.png");
    let png = b"\x89PNG\r\n\x1a\nfixture";
    for path in [&brain, &blob, &other, &theirs, &their_card, &fake] {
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
    for (req, path) in [("brain", &brain), ("blob", &blob), ("theirs", &theirs)] {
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
    // The thread's own folder with bytes that are not a PNG is refused as such (#6025); a path the
    // thread may not read keeps the outside refusal.
    for (req, path, thread, reason) in [
        (
            "no-thread",
            brain.to_str().unwrap(),
            None,
            "workspace_path_outside_root",
        ),
        (
            "passwd",
            "/etc/passwd",
            Some(id.as_str()),
            "workspace_path_outside_root",
        ),
        // A folder no live thread owns.
        (
            "other",
            other.to_str().unwrap(),
            Some(id.as_str()),
            "workspace_path_outside_root",
        ),
        (
            "their-card",
            their_card.to_str().unwrap(),
            Some(id.as_str()),
            "workspace_path_outside_root",
        ),
        (
            "theirs-no-thread",
            theirs.to_str().unwrap(),
            None,
            "workspace_path_outside_root",
        ),
        (
            "fake",
            fake.to_str().unwrap(),
            Some(id.as_str()),
            "unsupported_media",
        ),
    ] {
        let response = ask(req, path, thread).await;
        assert_eq!(response["error"]["reason"], reason, "{response}");
    }
    // Video, audio and PDF open as images do; text under such a name does not.
    let folder = data.path().join("threads/media-neighbour");
    std::fs::create_dir_all(folder.join("artifacts")).unwrap();
    for (name, content_type, bytes) in [
        (
            "report.pdf",
            "application/pdf",
            b"%PDF-1.7\n%ok\n".as_slice(),
        ),
        (
            "clip.mp4",
            "video/mp4",
            b"\0\0\0\x18ftypisom\0\0\0\0isomiso2",
        ),
        ("song.mp3", "audio/mpeg", b"ID3\x04\0\0\0\0\0\0"),
    ] {
        for area in ["blobs", "artifacts"] {
            let path = folder.join(area).join(name);
            std::fs::write(&path, bytes).unwrap();
            let req = format!("{area}-{name}");
            let answer = ask(&req, path.to_str().unwrap(), Some(id.as_str())).await;
            let relative = answer["value"]["assetUrl"]["relativeUrl"]
                .as_str()
                .unwrap_or_else(|| panic!("{answer}"));
            let url = format!("http://{addr}{relative}");
            let response = reqwest::get(&url).await.unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers()["content-type"], content_type);
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            assert_eq!(&response.bytes().await.unwrap()[..], bytes);
            let part = reqwest::Client::new()
                .get(&url)
                .header("range", "bytes=0-3")
                .send()
                .await
                .unwrap();
            assert_eq!(part.status(), 206);
            assert_eq!(&part.bytes().await.unwrap()[..], &bytes[..4]);

            let fake = folder.join(area).join(format!("fake-{name}"));
            std::fs::write(&fake, b"API_TOKEN=abc\n").unwrap();
            let req = format!("fake-{area}-{name}");
            let answer = ask(&req, fake.to_str().unwrap(), Some(id.as_str())).await;
            assert_eq!(
                answer["error"]["reason"], "workspace_path_outside_root",
                "{answer}"
            );
        }
    }
    // Only media shows: the Files viewer still may not read another thread's folder as text.
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({"type":"workspace_read_file","reqId":"read-theirs","clientRequestId":"read-theirs",
            "cwd":cwd,"relativePath":theirs.to_str().unwrap(),"threadId":id.as_str()})
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let refused = loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if value["reqId"] == "read-theirs" {
                break value;
            }
        }
    };
    assert_eq!(
        refused["error"]["reason"], "workspace_path_outside_root",
        "{refused}"
    );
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
        ("u5", "~/.ssh/id_ed25519", "sensitive_path_blocked"),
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

/// Owner bug 2026-12-11: a bot's link to a folder outside its workspace (`[📁 GEHI084](/…/GEHI084)`)
/// opens in the Files viewer, and a non-media file inside it (`.hwp`) downloads. Reads and listings of
/// absolute host paths keep their v1 rules; a tokenless asset URL for a non-media file outside the
/// workspace needs the thread's own assistant or tool output to name the file or its folder, and
/// secrets, links leading out, unnamed paths and saves outside the workspace stay refused.
#[cfg(unix)]
#[tokio::test]
async fn thread_referenced_host_paths_open_read_only_and_secrets_stay_refused() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{
        AssistantMessagePhase, EngineConfig, FollowUpMode, ItemCompleted, ItemId, LogEvent,
        MessageId, RunId, ThreadCreated, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
    };
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let outside = std::fs::canonicalize(outside.path()).unwrap();
    let folder = outside.join("Docs/GEHI084");
    let unnamed = outside.join("Docs/other");
    let user_named = outside.join("Docs/user");
    for dir in [&folder, &unnamed, &user_named] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let hwp = folder.join("1강 필기.hwp");
    let hwp_bytes = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1hwp-bytes";
    std::fs::write(&hwp, hwp_bytes).unwrap();
    std::fs::write(folder.join("INDEX.md"), "# Index\n").unwrap();
    std::fs::write(folder.join(".env"), "TOKEN=secret").unwrap();
    std::fs::write(outside.join("Docs/secret.hwp"), b"secret").unwrap();
    std::os::unix::fs::symlink(outside.join("Docs/secret.hwp"), folder.join("escape.hwp")).unwrap();
    std::fs::write(unnamed.join("x.hwp"), b"unnamed").unwrap();
    std::fs::write(user_named.join("x.hwp"), b"user").unwrap();

    let id = ThreadId::new("referenced-paths");
    let (store, _) = LaneAStore::open(data.path()).unwrap();
    let engine: EngineConfig = serde_json::from_value(serde_json::json!({"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"test"},"runtimeMode":"full-access","cwd":cwd})).unwrap();
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "refs".into(),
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
                engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let item = |n: u32, body: TurnItemBody| {
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new("run"),
            item: TurnItem {
                id: ItemId::new(format!("item-{n}")),
                thread_id: id.clone(),
                run_id: Some(RunId::new("run")),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: n,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: None,
                completed_at: None,
                updated_at: "2026-12-11T00:00:00Z".into(),
                body,
            },
            engine_locator: None,
            blob: None,
            full_item: None,
        }))
    };
    let folder_str = folder.to_str().unwrap().to_owned();
    store
        .append(
            &id,
            vec![
                item(
                    0,
                    TurnItemBody::UserMessage {
                        created_by: goat2_contracts::Actor::User,
                        creation_source: goat2_contracts::CreationSource::Web,
                        message_id: MessageId::new("ask"),
                        sender_thread_id: None,
                        input_intent: goat2_contracts::UserMessageInputIntent::TurnStart,
                        text: format!("look at {}", user_named.join("x.hwp").display()),
                        attachments: vec![],
                    },
                ),
                item(
                    1,
                    TurnItemBody::AssistantMessage {
                        phase: Some(AssistantMessagePhase::FinalAnswer),
                        delivery: None,
                        message_id: MessageId::new("reply"),
                        text: format!(
                            "Notes are in [📁 GEHI084]({}) and [M↓ INDEX.md]({}/INDEX.md).",
                            folder_str.replace(' ', "%20"),
                            folder_str
                        ),
                        attachments: None,
                        streaming: false,
                    },
                ),
            ],
        )
        .unwrap();
    drop(store);

    let host = Arc::new(host(data.path()).await);
    let router = goat2_host::ws::router(host.clone() as Arc<dyn WsHost>)
        .merge(goat2_host::assets::router(host.assets().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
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
    let asset = |req: &str, path: &str| {
        serde_json::json!({"type":"workspace_asset_url","reqId":req,"clientRequestId":req,
            "cwd":cwd,"relativePath":path,"threadId":id.as_str()})
    };

    // The named folder lists and its Markdown reads, read-only, through the thread.
    let listed = ask(
        serde_json::json!({"type":"workspace_list_entries","reqId":"list","clientRequestId":"list",
        "cwd":cwd,"directoryPath":folder_str,"threadId":id.as_str()}),
    )
    .await;
    let names: Vec<String> = listed["value"]["workspaceListing"]["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("{listed}"))
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.iter().any(|n| n.ends_with("INDEX.md")), "{names:?}");
    let read = ask(
        serde_json::json!({"type":"workspace_read_file","reqId":"read",
        "clientRequestId":"read","cwd":cwd,"relativePath":format!("{folder_str}/INDEX.md"),
        "threadId":id.as_str()}),
    )
    .await;
    assert_eq!(
        read["value"]["workspaceFile"]["contents"], "# Index\n",
        "{read}"
    );

    // A non-media file inside the named folder downloads as bytes, never as a page.
    let minted = ask(asset("hwp", hwp.to_str().unwrap())).await;
    let relative = minted["value"]["assetUrl"]["relativeUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("{minted}"))
        .to_owned();
    let served = reqwest::get(format!("http://{addr}{relative}"))
        .await
        .unwrap();
    assert_eq!(served.status(), 200);
    assert_eq!(served.headers()["content-type"], "application/octet-stream");
    assert_eq!(served.headers()["x-content-type-options"], "nosniff");
    assert_eq!(&served.bytes().await.unwrap()[..], hwp_bytes);

    // Refused: secrets in the named folder, a link leading out of it, a path nothing names, a
    // path only the person's own message names, system and credential files, and no thread.
    let secret_env = folder.join(".env");
    let cases = [
        (
            "env",
            secret_env.to_str().unwrap().to_owned(),
            "sensitive_path_blocked",
        ),
        ("ssh", "~/.ssh/id_rsa".to_owned(), "sensitive_path_blocked"),
        (
            "escape",
            folder.join("escape.hwp").to_str().unwrap().to_owned(),
            "workspace_path_outside_root",
        ),
        (
            "unnamed",
            unnamed.join("x.hwp").to_str().unwrap().to_owned(),
            "workspace_path_outside_root",
        ),
        (
            "user",
            user_named.join("x.hwp").to_str().unwrap().to_owned(),
            "workspace_path_outside_root",
        ),
        (
            "dotdot",
            format!("{folder_str}/../other/x.hwp"),
            "workspace_path_outside_root",
        ),
    ];
    for (req, path, reason) in cases {
        let refused = ask(asset(req, &path)).await;
        assert_eq!(refused["error"]["reason"], reason, "{path}: {refused}");
    }
    let passwd = ask(asset("passwd", "/etc/passwd")).await;
    assert!(passwd["error"]["reason"].is_string(), "{passwd}");
    let mut no_thread = asset("nothread", hwp.to_str().unwrap());
    no_thread.as_object_mut().unwrap().remove("threadId");
    let refused = ask(no_thread).await;
    assert_eq!(
        refused["error"]["reason"], "workspace_path_outside_root",
        "{refused}"
    );

    // Saves stay inside the thread's own workspace: the named folder is read-only.
    let write = ask(
        serde_json::json!({"type":"workspace_write_file","reqId":"w",
        "clientRequestId":"w","cwd":cwd,"threadId":id.as_str(),
        "relativePath":format!("{folder_str}/INDEX.md"),"contents":"overwritten"}),
    )
    .await;
    assert!(write["error"].is_object(), "{write}");
    assert_eq!(
        std::fs::read_to_string(folder.join("INDEX.md")).unwrap(),
        "# Index\n"
    );
    host.shutdown().await;
    server.abort();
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
                    google_workspace_connectors: None,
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
                google_workspace_connectors: None,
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

fn new_folder_in(key: &str, cwd: &str, thread: &str, path: &str) -> ClientFrame {
    serde_json::from_value(
        serde_json::json!({"type":"workspace_create_directory","reqId":key,
        "clientRequestId":key,"cwd":cwd,"threadId":thread,"relativePath":path}),
    )
    .unwrap()
}

fn new_folder_under(key: &str, parent: &str, name: &str) -> ClientFrame {
    serde_json::from_value(serde_json::json!({"type":"create_directory","reqId":key,
        "clientRequestId":key,"parentPath":parent,"name":name}))
    .unwrap()
}

/// The two New folder commands through the real host: the Files tree's lands only in a workspace a thread
/// uses, a repeat replays the first answer (also after a restart, from the durable receipt, so a folder
/// moved away is never made again), a taken or bad name is refused, and Add project's stays out of the
/// host's data folder.
#[tokio::test]
async fn new_folders_are_made_once_and_a_late_repeat_never_makes_them_again() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    let cwd_str = cwd.to_str().unwrap().to_owned();
    let host = host(data.path()).await;

    let refused = host
        .command(new_folder_in("k0", &cwd_str, "missing-thread", "notes"))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "thread_not_found");
    assert!(!cwd.join("notes").exists());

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

    let made = host
        .command(new_folder_in("k1", &cwd_str, &thread, "notes/drafts"))
        .await
        .unwrap();
    assert_eq!(
        made.workspace_directory_created.unwrap().relative_path,
        "notes/drafts"
    );
    assert!(cwd.join("notes/drafts").is_dir());
    let again = host
        .command(new_folder_in("k1", &cwd_str, &thread, "notes/drafts"))
        .await
        .expect("a repeat replays the first answer");
    assert_eq!(
        again.workspace_directory_created.unwrap().relative_path,
        "notes/drafts"
    );
    let conflict = host
        .command(new_folder_in("k1", &cwd_str, &thread, "other"))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    let taken = host
        .command(new_folder_in("k2", &cwd_str, &thread, "notes/drafts"))
        .await
        .unwrap_err();
    assert_eq!(taken.reason, "already_exists");
    let escape = host
        .command(new_folder_in("k3", &cwd_str, &thread, "../escape"))
        .await
        .unwrap_err();
    assert_eq!(escape.reason, "invalid_name");
    assert!(!work.path().join("../escape").exists());

    let browsed = host
        .command(new_folder_under("b1", &cwd_str, "fresh"))
        .await
        .unwrap()
        .directory_created
        .unwrap();
    assert_eq!(browsed.full_path, cwd.join("fresh").to_str().unwrap());
    assert!(cwd.join("fresh").is_dir());
    let protected = host
        .command(new_folder_under("b2", data.path().to_str().unwrap(), "x"))
        .await
        .unwrap_err();
    assert_eq!(protected.reason, "protected_location");
    assert!(!data.path().join("x").exists());

    // A restart keeps both receipts: the folders moved away meanwhile are not made again.
    host.shutdown().await;
    drop(host);
    std::fs::remove_dir(cwd.join("notes/drafts")).unwrap();
    std::fs::remove_dir(cwd.join("fresh")).unwrap();
    let host = self::host(data.path()).await;
    let replayed = host
        .command(new_folder_in("k1", &cwd_str, &thread, "notes/drafts"))
        .await
        .expect("replayed from the receipt");
    assert_eq!(
        replayed.workspace_directory_created.unwrap().relative_path,
        "notes/drafts"
    );
    assert!(!cwd.join("notes/drafts").exists());
    host.command(new_folder_under("b1", &cwd_str, "fresh"))
        .await
        .expect("replayed from the receipt");
    assert!(!cwd.join("fresh").exists());
    host.shutdown().await;
}
