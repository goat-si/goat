//! P3-R asset service: thread files kept for frames, workspace files, minted URLs served over
//! HTTP with v1's headers, and the create_asset_url command (crates/goat2-host/src/assets).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::assets::{AssetError, AssetService, AssetSource, HTML_CSP, XML_CSP};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

struct Fixture {
    host: Host,
    thread: ThreadId,
    dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let thread = host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "start".into(),
                client_request_id: "start".into(),
                kind: ThreadKind::User,
                title: Some("assets".into()),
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
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        Self { host, thread, dir }
    }
    fn assets(&self) -> Arc<AssetService> {
        self.host.assets().unwrap()
    }
}

const PAGE: &[u8] = b"<!doctype html><p>hello</p>";

#[tokio::test]
async fn thread_files_are_kept_once_per_attachment_and_read_back_with_their_type() {
    let f = Fixture::new().await;
    let a = f.assets();
    let first = a
        .put_thread_blob(&f.thread, "page-1", "text/html; charset=utf-8", PAGE)
        .unwrap();
    // The same bytes again: the same blob, nothing new written.
    assert_eq!(
        a.put_thread_blob(&f.thread, "page-1", "text/html", PAGE)
            .unwrap(),
        first
    );
    assert_eq!(
        a.put_thread_blob(&f.thread, "page-1", "text/html", b"other"),
        Err(AssetError::Conflict)
    );
    assert_eq!(
        a.read_thread_blob(&f.thread, "page-1").unwrap(),
        (PAGE.to_vec(), "text/html".to_string())
    );
    assert_eq!(
        a.put_thread_blob(&f.thread, "x", "application/pdf", PAGE),
        Err(AssetError::UnsupportedType)
    );
    assert_eq!(
        a.put_thread_blob(
            &f.thread,
            "big",
            "image/png",
            &vec![0u8; 2 * 1024 * 1024 + 1]
        ),
        Err(AssetError::TooLarge)
    );
    assert_eq!(
        a.put_thread_blob(&f.thread, "../up", "image/png", b"x"),
        Err(AssetError::InvalidId)
    );
    assert_eq!(
        a.put_thread_blob(&ThreadId::from("missing"), "p", "image/png", b"x"),
        Err(AssetError::NotFound)
    );
    assert_eq!(
        a.read_thread_blob(&f.thread, "nope"),
        Err(AssetError::NotFound)
    );
}

#[tokio::test]
async fn minted_urls_serve_over_http_with_v1_headers_and_nothing_else_does() {
    let f = Fixture::new().await;
    let a = f.assets();
    a.put_thread_blob(&f.thread, "page-1", "text/html", PAGE)
        .unwrap();
    let url = a
        .mint(AssetSource::ThreadBlob {
            thread_id: f.thread.clone(),
            attachment_id: "page-1".into(),
        })
        .unwrap();
    assert!(
        url.relative_url.starts_with("/api/assets/") && url.relative_url.ends_with("/page-1.html"),
        "{}",
        url.relative_url
    );
    // The URL names no thread and no path.
    assert!(!url.relative_url.contains(f.thread.as_str()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, goat2_host::assets::router(a))
            .await
            .unwrap()
    });
    let get =
        |path: String| async move { reqwest::get(format!("http://{addr}{path}")).await.unwrap() };
    let page = get(url.relative_url.clone()).await;
    assert_eq!(page.status(), 200);
    assert_eq!(page.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(page.headers()["content-security-policy"], HTML_CSP);
    assert_eq!(page.headers()["x-content-type-options"], "nosniff");
    // A thread blob never changes under its URL (P14-2): kept a year, private, never asked for again.
    assert_eq!(
        page.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(page.bytes().await.unwrap().as_ref(), PAGE);
    let forged = url
        .relative_url
        .replacen("/api/assets/", "/api/assets/0", 1);
    assert_eq!(get(forged).await.status(), 404);
    assert_eq!(get("/api/assets/zz/page-1.html".into()).await.status(), 404);
}

#[tokio::test]
async fn workspace_files_stay_inside_their_workspace_and_never_the_data_folder() {
    let f = Fixture::new().await;
    let a = f.assets();
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("shot.png"), b"\x89PNG").unwrap();
    let cwd = ws.path().to_str().unwrap().to_string();
    let file = |p: &str| AssetSource::WorkspaceFile {
        cwd: cwd.clone(),
        relative_path: p.into(),
    };
    let url = a.mint(file("shot.png")).unwrap();
    let token = url.relative_url.split('/').nth(3).unwrap().to_string();
    let served = a.serve(&token).unwrap();
    assert_eq!(
        (served.bytes.as_slice(), served.content_type.as_str()),
        (b"\x89PNG".as_slice(), "image/png")
    );
    assert_eq!(a.mint(file("../escape.png")), Err(AssetError::Outside));
    // The host's data folder is never served, even named absolutely.
    let host_json = f.dir.path().join("generation");
    std::fs::write(&host_json, "1").unwrap();
    assert_eq!(
        a.mint(file(host_json.to_str().unwrap())),
        Err(AssetError::Outside)
    );
    // Checked again when served: a file gone since the mint is not found.
    std::fs::remove_file(ws.path().join("shot.png")).unwrap();
    assert_eq!(a.serve(&token), Err(AssetError::Outside));
}

#[tokio::test]
async fn create_asset_url_answers_a_url_or_a_refusal() {
    let f = Fixture::new().await;
    f.assets()
        .put_thread_blob(&f.thread, "app-1", "text/html", PAGE)
        .unwrap();
    let ask = |thread: ThreadId, attachment: &str, key: &str| {
        f.host.command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: thread,
            attachment_id: attachment.into(),
        })
    };
    let url = ask(f.thread.clone(), "app-1", "k1")
        .await
        .unwrap()
        .asset_url
        .unwrap();
    assert!(url.relative_url.starts_with("/api/assets/"));
    assert!(url.expires_at > 0);
    assert_eq!(
        ask(f.thread.clone(), "gone", "k2")
            .await
            .unwrap_err()
            .reason,
        "attachment_not_found"
    );
    assert_eq!(
        ask(ThreadId::from("missing"), "app-1", "k3")
            .await
            .unwrap_err()
            .reason,
        "thread_not_found"
    );
}

#[tokio::test]
async fn range_requests_and_head_work_on_both_workspace_files_and_thread_blobs() {
    let f = Fixture::new().await;
    let a = f.assets();
    let payload: Vec<u8> = b"0123456789abcdef".to_vec(); // 16 bytes
    let total = payload.len();

    // Prepare a WorkspaceFile video, an empty WorkspaceFile, a ThreadBlob video, a ThreadBlob audio,
    // and an empty ThreadBlob.
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("clip.mp4"), &payload).unwrap();
    std::fs::write(ws.path().join("empty.mp4"), b"").unwrap();
    let cwd = ws.path().to_str().unwrap().to_string();

    let ws_url = a
        .mint(AssetSource::WorkspaceFile {
            cwd: cwd.clone(),
            relative_path: "clip.mp4".into(),
        })
        .unwrap();
    let ws_empty_url = a
        .mint(AssetSource::WorkspaceFile {
            cwd,
            relative_path: "empty.mp4".into(),
        })
        .unwrap();

    a.put_thread_blob(&f.thread, "vid-1", "video/mp4", &payload)
        .unwrap();
    a.put_thread_blob(&f.thread, "aud-1", "audio/mpeg", &payload)
        .unwrap();
    a.put_thread_blob(&f.thread, "empty-vid", "video/mp4", b"")
        .unwrap();

    let blob_vid_url = a
        .mint(AssetSource::ThreadBlob {
            thread_id: f.thread.clone(),
            attachment_id: "vid-1".into(),
        })
        .unwrap();
    assert!(
        blob_vid_url.relative_url.ends_with("/vid-1.mp4"),
        "{}",
        blob_vid_url.relative_url
    );
    let blob_aud_url = a
        .mint(AssetSource::ThreadBlob {
            thread_id: f.thread.clone(),
            attachment_id: "aud-1".into(),
        })
        .unwrap();
    assert!(
        blob_aud_url.relative_url.ends_with("/aud-1.mp3"),
        "{}",
        blob_aud_url.relative_url
    );
    let blob_empty_url = a
        .mint(AssetSource::ThreadBlob {
            thread_id: f.thread.clone(),
            attachment_id: "empty-vid".into(),
        })
        .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, goat2_host::assets::router(a))
            .await
            .unwrap()
    });
    let client = reqwest::Client::new();

    for (label, url, want_mime) in [
        ("workspace mp4", ws_url.relative_url.as_str(), "video/mp4"),
        (
            "thread blob mp4",
            blob_vid_url.relative_url.as_str(),
            "video/mp4",
        ),
        (
            "thread blob mp3",
            blob_aud_url.relative_url.as_str(),
            "audio/mpeg",
        ),
    ] {
        let full_url = format!("http://{addr}{url}");

        // 200 OK full GET.
        let r = client.get(&full_url).send().await.unwrap();
        assert_eq!(r.status(), 200, "{label}");
        assert_eq!(r.headers()["content-type"], want_mime, "{label}");
        assert_eq!(r.headers()["accept-ranges"], "bytes", "{label}");
        assert_eq!(r.headers()["content-length"], total.to_string(), "{label}");
        assert_eq!(r.bytes().await.unwrap().as_ref(), payload.as_slice());

        // 206 Partial Content: explicit start-end.
        let r = client
            .get(&full_url)
            .header("range", "bytes=2-5")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206, "{label}");
        assert_eq!(r.headers()["content-type"], want_mime, "{label}");
        assert_eq!(r.headers()["accept-ranges"], "bytes", "{label}");
        assert_eq!(r.headers()["content-range"], "bytes 2-5/16", "{label}");
        assert_eq!(r.headers()["content-length"], "4", "{label}");
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"2345");

        // 206 Partial Content: suffix range bytes=-4.
        let r = client
            .get(&full_url)
            .header("range", "bytes=-4")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206, "{label}");
        assert_eq!(r.headers()["content-range"], "bytes 12-15/16", "{label}");
        assert_eq!(r.headers()["content-length"], "4", "{label}");
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"cdef");

        // 206 Partial Content: open-ended range bytes=10-.
        let r = client
            .get(&full_url)
            .header("range", "bytes=10-")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206, "{label}");
        assert_eq!(r.headers()["content-range"], "bytes 10-15/16", "{label}");
        assert_eq!(r.headers()["content-length"], "6", "{label}");
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"abcdef");

        // 206 Partial Content: case-insensitive unit "Bytes=0-3".
        let r = client
            .get(&full_url)
            .header("range", "Bytes=0-3")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206, "{label}");
        assert_eq!(r.headers()["content-range"], "bytes 0-3/16", "{label}");
        assert_eq!(r.headers()["content-length"], "4", "{label}");
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"0123");

        // 416 Range Not Satisfiable: start >= total and suffix 0.
        for bad in ["bytes=16-", "bytes=20-30", "bytes=-0"] {
            let r = client
                .get(&full_url)
                .header("range", bad)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 416, "{label} {bad}");
            assert_eq!(r.headers()["content-range"], "bytes */16", "{label} {bad}");
        }

        // HEAD without Range -> 200 with accurate Content-Length and empty body.
        let r = client.head(&full_url).send().await.unwrap();
        assert_eq!(r.status(), 200, "{label} HEAD");
        assert_eq!(r.headers()["content-type"], want_mime, "{label} HEAD");
        assert_eq!(r.headers()["accept-ranges"], "bytes", "{label} HEAD");
        assert_eq!(
            r.headers()["content-length"],
            total.to_string(),
            "{label} HEAD"
        );
        assert!(r.bytes().await.unwrap().is_empty(), "{label} HEAD body");

        // HEAD with Range -> 206 with Content-Range, accurate Content-Length, empty body.
        let r = client
            .head(&full_url)
            .header("range", "bytes=1-4")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206, "{label} HEAD range");
        assert_eq!(
            r.headers()["content-range"],
            "bytes 1-4/16",
            "{label} HEAD range"
        );
        assert_eq!(r.headers()["content-length"], "4", "{label} HEAD range");
        assert!(
            r.bytes().await.unwrap().is_empty(),
            "{label} HEAD range body"
        );
    }

    // Empty (0-byte) assets: every byte range returns 416 with Content-Range: bytes */0.
    for (label, url) in [
        ("empty workspace", ws_empty_url.relative_url.as_str()),
        ("empty blob", blob_empty_url.relative_url.as_str()),
    ] {
        let full_url = format!("http://{addr}{url}");
        for spec in ["bytes=0-0", "bytes=0-", "bytes=-1"] {
            let r = client
                .get(&full_url)
                .header("range", spec)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 416, "{label} {spec}");
            assert_eq!(r.headers()["content-range"], "bytes */0", "{label} {spec}");
        }
    }
}

#[tokio::test]
async fn media_mime_types_are_served_accurately_for_workspace_and_thread_blobs() {
    let f = Fixture::new().await;
    let a = f.assets();
    let ws = tempfile::tempdir().unwrap();
    let cwd = ws.path().to_str().unwrap().to_string();

    let media_cases = [
        ("v.mp4", "video/mp4"),
        ("v.webm", "video/webm"),
        ("v.mov", "video/quicktime"),
        ("v.ogv", "video/ogg"),
        ("a.mp3", "audio/mpeg"),
        ("a.wav", "audio/wav"),
        ("a.ogg", "audio/ogg"),
        ("a.m4a", "audio/mp4"),
        ("a.flac", "audio/flac"),
        ("a.aac", "audio/aac"),
        ("a.opus", "audio/opus"),
        ("i.png", "image/png"),
        ("i.jpg", "image/jpeg"),
        ("i.webp", "image/webp"),
        ("i.avif", "image/avif"),
        ("i.gif", "image/gif"),
        ("i.heic", "image/heic"),
    ];

    let mut urls = Vec::new();
    for (idx, (filename, expected_mime)) in media_cases.iter().enumerate() {
        std::fs::write(ws.path().join(filename), b"media-bytes").unwrap();
        let ws_url = a
            .mint(AssetSource::WorkspaceFile {
                cwd: cwd.clone(),
                relative_path: (*filename).into(),
            })
            .unwrap();
        urls.push((
            format!("ws:{filename}"),
            ws_url.relative_url,
            *expected_mime,
        ));

        let att_id = format!("media-{idx}");
        a.put_thread_blob(&f.thread, &att_id, expected_mime, b"media-bytes")
            .unwrap();
        let blob_url = a
            .mint(AssetSource::ThreadBlob {
                thread_id: f.thread.clone(),
                attachment_id: att_id,
            })
            .unwrap();
        urls.push((
            format!("blob:{filename}"),
            blob_url.relative_url,
            *expected_mime,
        ));
    }

    // Security invariants: workspace SVG keeps XML_CSP; put_thread_blob rejects SVG and PDF.
    std::fs::write(ws.path().join("vector.svg"), b"<svg/>").unwrap();
    let svg_url = a
        .mint(AssetSource::WorkspaceFile {
            cwd,
            relative_path: "vector.svg".into(),
        })
        .unwrap();
    assert_eq!(
        a.put_thread_blob(&f.thread, "bad-svg", "image/svg+xml", b"<svg/>"),
        Err(AssetError::UnsupportedType)
    );
    assert_eq!(
        a.put_thread_blob(&f.thread, "bad-pdf", "application/pdf", b"%PDF-1.4"),
        Err(AssetError::UnsupportedType)
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, goat2_host::assets::router(a))
            .await
            .unwrap()
    });
    let client = reqwest::Client::new();

    for (label, url, want_mime) in urls {
        let r = client
            .get(format!("http://{addr}{url}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{label}");
        assert_eq!(r.headers()["content-type"], want_mime, "{label}");
        assert_eq!(r.headers()["x-content-type-options"], "nosniff", "{label}");
    }

    let svg = client
        .get(format!("http://{addr}{}", svg_url.relative_url))
        .send()
        .await
        .unwrap();
    assert_eq!(svg.status(), 200);
    assert_eq!(svg.headers()["content-type"], "image/svg+xml");
    assert_eq!(svg.headers()["content-security-policy"], XML_CSP);
}
