use super::*;

/// A user thread in `store` whose engine runs in `cwd`, as the streaming, mint and blob-mode
/// tests (and cache_policy_tests) need it.
pub(super) fn create_test_thread(
    store: &dyn crate::store::ThreadStore,
    thread_id: &ThreadId,
    title: &str,
    cwd: &str,
) {
    let engine: goat2_contracts::EngineConfig = serde_json::from_value(serde_json::json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": cwd
    }))
    .unwrap();
    store
        .create(
            thread_id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: title.into(),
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
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
}

/// fuck-powershell case reserved-dos-device-names: an attachment id names a file
/// (`blobs/<id>.<ext>`), and on Windows `CON.png` or `nul` opens a device in every folder.
/// Thread folders move between hosts, so such an id is refused on every platform.
#[test]
fn attachment_ids_naming_a_dos_device_are_refused() {
    for bad in ["CON", "con", "Nul", "aux.png", "COM1", "lpt9.webp", "PRN."] {
        assert!(!valid_new_attachment_id(bad), "{bad}");
        // A blob already stored under such an id stays readable where it is a real file.
        assert_eq!(valid_attachment_id(bad), !cfg!(windows), "{bad}");
    }
    for ok in [
        "console",
        "COM10",
        "CON1",
        "nullable",
        "att-1",
        "bound-shot",
    ] {
        assert!(
            valid_new_attachment_id(ok) && valid_attachment_id(ok),
            "{ok}"
        );
    }
}

#[test]
fn parse_range_handles_rfc_9110_cases() {
    assert_eq!(parse_range(None, 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=0-9"), 100), RangeAsk::Bytes(0, 9));
    // Case-insensitive range unit.
    assert_eq!(parse_range(Some("Bytes=0-9"), 100), RangeAsk::Bytes(0, 9));
    assert_eq!(parse_range(Some("BYTES=10-"), 100), RangeAsk::Bytes(10, 99));
    assert_eq!(parse_range(Some("ByTeS=-5"), 100), RangeAsk::Bytes(95, 99));
    // Empty asset (total == 0): every valid byte range is unsatisfiable (416).
    assert_eq!(parse_range(Some("bytes=0-0"), 0), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=0-"), 0), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=-1"), 0), RangeAsk::Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=-0"), 0), RangeAsk::Unsatisfiable);
    // Out of bounds / zero suffix.
    assert_eq!(
        parse_range(Some("bytes=100-"), 100),
        RangeAsk::Unsatisfiable
    );
    assert_eq!(
        parse_range(Some("bytes=100-105"), 100),
        RangeAsk::Unsatisfiable
    );
    assert_eq!(parse_range(Some("bytes=-0"), 100), RangeAsk::Unsatisfiable);
    // Syntactically invalid ranges are ignored (200 Whole).
    assert_eq!(parse_range(Some("bytes=5-2"), 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=+0-5"), 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=0-+5"), 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=-+5"), 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes=0-1, 4-5"), 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("bytes =0-1"), 100), RangeAsk::Whole);
    assert_eq!(parse_range(Some("items=0-1"), 100), RangeAsk::Whole);
    // Saturation near u64::MAX does not overflow.
    assert_eq!(
        parse_range(Some(&format!("bytes={}-", u64::MAX - 5)), u64::MAX),
        RangeAsk::Bytes(u64::MAX - 5, u64::MAX - 1)
    );
}

#[test]
fn content_type_for_path_covers_media_and_images() {
    for (name, want) in [
        ("clip.mp4", "video/mp4"),
        ("clip.M4V", "video/mp4"),
        ("clip.webm", "video/webm"),
        ("clip.mov", "video/quicktime"),
        ("clip.ogv", "video/ogg"),
        ("clip.mkv", "video/x-matroska"),
        ("clip.avi", "video/x-msvideo"),
        ("song.mp3", "audio/mpeg"),
        ("song.wav", "audio/wav"),
        ("song.ogg", "audio/ogg"),
        ("song.oga", "audio/ogg"),
        ("song.opus", "audio/opus"),
        ("song.m4a", "audio/mp4"),
        ("song.aac", "audio/aac"),
        ("song.flac", "audio/flac"),
        ("song.weba", "audio/webm"),
        ("pic.png", "image/png"),
        ("pic.jpg", "image/jpeg"),
        ("pic.jpeg", "image/jpeg"),
        ("pic.jfif", "image/jpeg"),
        ("pic.gif", "image/gif"),
        ("pic.webp", "image/webp"),
        ("pic.avif", "image/avif"),
        ("pic.bmp", "image/bmp"),
        ("pic.ico", "image/x-icon"),
        ("pic.svg", "image/svg+xml"),
        ("pic.heic", "image/heic"),
        ("pic.heif", "image/heif"),
        ("pic.tif", "image/tiff"),
        ("pic.tiff", "image/tiff"),
        ("pic.apng", "image/apng"),
        ("doc.pdf", "application/pdf"),
        ("page.html", "text/html"),
        ("page.htm", "text/html"),
        ("unknown.xyz", "application/octet-stream"),
    ] {
        assert_eq!(content_type_for_path(Path::new(name)), want, "{name}");
    }
}

#[test]
fn sniff_and_detect_safe_media_mime_preserve_security_invariants() {
    // Declared safe media types (including aliases and parameters) are normalized.
    assert_eq!(
        detect_safe_media_mime("video/mp4; codecs=avc1", None, None),
        "video/mp4"
    );
    assert_eq!(
        detect_safe_media_mime("audio/x-m4a", None, None),
        "audio/mp4"
    );
    assert_eq!(
        detect_safe_media_mime("audio/x-wav", None, None),
        "audio/wav"
    );
    assert_eq!(
        detect_safe_media_mime("audio/opus", None, None),
        "audio/opus"
    );
    assert_eq!(
        detect_safe_media_mime("image/avif", None, None),
        "image/avif"
    );
    assert_eq!(
        detect_safe_media_mime("image/heic", None, None),
        "image/heic"
    );

    // Security invariants: HTML, SVG, JS, XML, PDF never become inline types via upload detection.
    for bad in [
        "text/html",
        "text/html; charset=utf-8",
        "image/svg+xml",
        "application/xhtml+xml",
        "text/javascript",
        "application/pdf",
        "text/plain",
    ] {
        assert_eq!(
            detect_safe_media_mime(bad, Some("clip.mp4"), Some(b"\x00\x00\x00\x18ftypisom")),
            "application/octet-stream",
            "{bad}"
        );
    }
    // Generic MIME with .html or .svg filename never promotes even if bytes look like PNG.
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("evil.html"),
            Some(b"\x89PNG\r\n\x1a\n")
        ),
        "application/octet-stream"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("icon.svg"),
            Some(b"\x89PNG\r\n\x1a\n")
        ),
        "application/octet-stream"
    );

    // Generic/empty MIME falls back to safe media extension.
    assert_eq!(
        detect_safe_media_mime("application/octet-stream", Some("demo.mp4"), None),
        "video/mp4"
    );
    assert_eq!(
        detect_safe_media_mime("", Some("voice.flac"), None),
        "audio/flac"
    );
    assert_eq!(
        detect_safe_media_mime("binary/octet-stream", Some("shot.heic"), None),
        "image/heic"
    );

    // Generic MIME with unknown extension sniffs magic bytes accurately.
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00")
        ),
        "video/mp4"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00")
        ),
        "video/quicktime"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00")
        ),
        "audio/mp4"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"\x1a\x45\xdf\xa3\x93\x42\x82\x84webm")
        ),
        "video/webm"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"\x1a\x45\xdf\xa3\x93\x42\x82\x88matroska")
        ),
        "video/x-matroska"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"RIFF\x24\x00\x00\x00WAVEfmt ")
        ),
        "audio/wav"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"RIFF\x24\x00\x00\x00WEBPVP8 ")
        ),
        "image/webp"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"OggS\x00\x02\x00\x00")
        ),
        "audio/ogg"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"OggS\x00\x02\x80theora")
        ),
        "video/ogg"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"fLaC\x00\x00\x00\x22")
        ),
        "audio/flac"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"ID3\x04\x00\x00\x00")
        ),
        "audio/mpeg"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(&[0xFF, 0xFB, 0x90, 0x00])
        ),
        "audio/mpeg"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(&[0xFF, 0xF1, 0x50, 0x80])
        ),
        "audio/aac"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"\x89PNG\r\n\x1a\n")
        ),
        "image/png"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(&[0xFF, 0xD8, 0xFF, 0xE0])
        ),
        "image/jpeg"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"GIF89a\x01\x00")
        ),
        "image/gif"
    );
    assert_eq!(
        detect_safe_media_mime(
            "application/octet-stream",
            Some("blob.bin"),
            Some(b"plain text bytes")
        ),
        "application/octet-stream"
    );
}

#[tokio::test]
async fn streaming_thread_blob_range_reads_seek_only_requested_slice_and_head_reads_zero_bytes() {
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let thread_id = ThreadId::new("thr-stream-range");
    create_test_thread(&*store, &thread_id, "stream", "/tmp");

    let threads_dir = dir.path().join("threads");
    let assets = Arc::new(AssetService::new(
        threads_dir.clone(),
        store,
        Some(dir.path().to_path_buf()),
    ));

    // Create a 2 MiB deterministic media blob in `<thread>/blobs/large.mp4` (32x chunk size).
    let total: usize = 2 * 1024 * 1024;
    let payload: Vec<u8> = (0..total).map(|i| ((i * 31 + 17) % 251) as u8).collect();
    let blobs_dir = threads_dir.join(thread_id.as_str()).join("blobs");
    std::fs::create_dir_all(&blobs_dir).unwrap();
    std::fs::write(blobs_dir.join("large.mp4"), &payload).unwrap();
    let digest = sha256_hex(&payload);
    let blob_ref = BlobRef {
        path: "blobs/large.mp4".into(),
        size_bytes: total as u64,
    };
    assets
        .adopt_thread_blob(&thread_id, "vid-large", "video/mp4", &blob_ref, &digest)
        .unwrap();
    let blob_url = assets
        .mint(AssetSource::ThreadBlob {
            thread_id: thread_id.clone(),
            attachment_id: "vid-large".into(),
        })
        .unwrap();

    // Also prepare a 256 KiB workspace file.
    let ws = tempfile::tempdir().unwrap();
    let ws_payload: Vec<u8> = (0..(256 * 1024))
        .map(|i| ((i * 13 + 7) % 251) as u8)
        .collect();
    std::fs::write(ws.path().join("clip.webm"), &ws_payload).unwrap();
    let ws_url = assets
        .mint(AssetSource::WorkspaceFile {
            cwd: ws.path().to_str().unwrap().to_owned(),
            relative_path: "clip.webm".into(),
        })
        .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let assets_for_router = assets.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(assets_for_router))
            .await
            .unwrap();
    });
    let client = reqwest::Client::new();
    let full_blob = format!("http://{addr}{}", blob_url.relative_url);
    let full_ws = format!("http://{addr}{}", ws_url.relative_url);

    // 1. HEAD without Range -> 200 OK with full Content-Length and ZERO bytes read from disk.
    assets.reset_test_body_bytes_read();
    let r = client.head(&full_blob).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "video/mp4");
    assert_eq!(r.headers()["accept-ranges"], "bytes");
    assert_eq!(r.headers()["content-length"], total.to_string());
    assert!(r.bytes().await.unwrap().is_empty());
    assert_eq!(
        assets.test_body_bytes_read(),
        0,
        "HEAD must read 0 payload bytes"
    );

    // 2. HEAD with Range -> 206 Partial Content with exact Content-Range/Length and 0 bytes read.
    assets.reset_test_body_bytes_read();
    let r = client
        .head(&full_blob)
        .header("range", "bytes=1048576-1048703")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(
        r.headers()["content-range"],
        format!("bytes 1048576-1048703/{total}")
    );
    assert_eq!(r.headers()["content-length"], "128");
    assert!(r.bytes().await.unwrap().is_empty());
    assert_eq!(assets.test_body_bytes_read(), 0);

    // 3. HEAD with out-of-bounds Range -> 416 with bytes */total and 0 bytes read.
    assets.reset_test_body_bytes_read();
    let r = client
        .head(&full_blob)
        .header("range", format!("bytes={total}-"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 416);
    assert_eq!(r.headers()["content-range"], format!("bytes */{total}"));
    assert!(r.bytes().await.unwrap().is_empty());
    assert_eq!(assets.test_body_bytes_read(), 0);

    // 4. GET mid-file 64-byte Range at 1 MiB offset -> seeks directly, reads ONLY 64 bytes!
    assets.reset_test_body_bytes_read();
    let r = client
        .get(&full_blob)
        .header("range", "bytes=1048576-1048639")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(
        r.headers()["content-range"],
        format!("bytes 1048576-1048639/{total}")
    );
    assert_eq!(r.headers()["content-length"], "64");
    assert_eq!(
        r.bytes().await.unwrap().as_ref(),
        &payload[1_048_576..=1_048_639]
    );
    assert_eq!(
        assets.test_body_bytes_read(),
        64,
        "Range GET must seek and read only the requested 64 bytes, not the 2 MiB blob"
    );

    // 5. GET multi-chunk Range (200,000 bytes > 3x STREAM_CHUNK_SIZE) -> streams cleanly.
    assets.reset_test_body_bytes_read();
    let r = client
        .get(&full_blob)
        .header("range", "bytes=500000-699999")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.headers()["content-length"], "200000");
    assert_eq!(
        r.bytes().await.unwrap().as_ref(),
        &payload[500_000..=699_999]
    );
    assert_eq!(assets.test_body_bytes_read(), 200_000);

    // 6. GET suffix Range (bytes=-256) -> seeks to tail and reads only 256 bytes.
    assets.reset_test_body_bytes_read();
    let r = client
        .get(&full_blob)
        .header("range", "bytes=-256")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(
        r.headers()["content-range"],
        format!("bytes {}-{}/{total}", total - 256, total - 1)
    );
    assert_eq!(r.headers()["content-length"], "256");
    assert_eq!(r.bytes().await.unwrap().as_ref(), &payload[total - 256..]);
    assert_eq!(assets.test_body_bytes_read(), 256);

    // 7. GET open-ended Range (bytes=2097000-) -> reads only remaining 152 bytes.
    assets.reset_test_body_bytes_read();
    let start = total - 152;
    let r = client
        .get(&full_blob)
        .header("range", format!("bytes={start}-"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(
        r.headers()["content-range"],
        format!("bytes {start}-{}/{total}", total - 1)
    );
    assert_eq!(r.headers()["content-length"], "152");
    assert_eq!(r.bytes().await.unwrap().as_ref(), &payload[start..]);
    assert_eq!(assets.test_body_bytes_read(), 152);

    // 8. GET out-of-bounds Range -> 416 with 0 bytes read.
    assets.reset_test_body_bytes_read();
    let r = client
        .get(&full_blob)
        .header("range", format!("bytes={total}-"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 416);
    assert_eq!(r.headers()["content-range"], format!("bytes */{total}"));
    assert_eq!(assets.test_body_bytes_read(), 0);

    // 9. WorkspaceFile HEAD (0 bytes read) and Range (exact slice read).
    assets.reset_test_body_bytes_read();
    let r = client.head(&full_ws).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "video/webm");
    assert_eq!(r.headers()["content-length"], ws_payload.len().to_string());
    assert!(r.bytes().await.unwrap().is_empty());
    assert_eq!(assets.test_body_bytes_read(), 0);

    assets.reset_test_body_bytes_read();
    let r = client
        .get(&full_ws)
        .header("range", "bytes=131072-131199")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    let ws_etag = r.headers()["etag"].to_str().unwrap().to_owned();
    assert!(ws_etag.starts_with('"') && ws_etag.ends_with('"'));
    assert_eq!(
        r.bytes().await.unwrap().as_ref(),
        &ws_payload[131_072..=131_199]
    );
    assert_eq!(assets.test_body_bytes_read(), 128);

    // 9b. If-Range matching strong ETag returns 206; weak ETag, date, or stale ETag after file mutation falls back to 200 OK full body.
    let r = client
        .get(&full_ws)
        .header("range", "bytes=10-19")
        .header("if-range", &ws_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.bytes().await.unwrap().as_ref(), &ws_payload[10..=19]);

    let r = client
        .get(&full_ws)
        .header("range", "bytes=10-19")
        .header("if-range", format!("W/{ws_etag}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.bytes().await.unwrap().len(), ws_payload.len());

    // Replace workspace file with a different payload of different length -> stale ETag falls back to 200 OK with new bytes.
    let ws_updated: Vec<u8> = vec![0xAB; 512];
    std::fs::write(ws.path().join("clip.webm"), &ws_updated).unwrap();
    let r = client
        .get(&full_ws)
        .header("range", "bytes=10-19")
        .header("if-range", &ws_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_ne!(r.headers()["etag"].to_str().unwrap(), ws_etag);
    assert_eq!(r.bytes().await.unwrap().as_ref(), ws_updated.as_slice());

    // 10. Symlinked blob is refused (404, never followed).
    #[cfg(unix)]
    {
        let secret = dir.path().join("outside-secret.txt");
        std::fs::write(&secret, b"do-not-read").unwrap();
        std::fs::remove_file(blobs_dir.join("large.mp4")).unwrap();
        std::os::unix::fs::symlink(&secret, blobs_dir.join("large.mp4")).unwrap();
        assert_eq!(client.get(&full_blob).send().await.unwrap().status(), 404);
        assert_eq!(client.head(&full_blob).send().await.unwrap().status(), 404);
    }

    server.abort();
}

#[tokio::test]
async fn native_app_icon_mints_reuses_claim_and_serves_png_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let apps_root = dir.path().join("Applications");
    let cache_dir = dir.path().join("cache").join("native-app-icons");
    let bundle = apps_root.join("Safari.app");
    let res = bundle.join("Contents").join("Resources");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(
        bundle.join("Contents").join("Info.plist"),
        br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#,
    )
    .unwrap();
    let png64 = app_icons::tests::make_test_png(64, 64);
    let icns = app_icons::tests::make_test_icns(&[(b"ic11", &png64)]);
    std::fs::write(res.join("AppIcon.icns"), &icns).unwrap();

    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let resolver =
        app_icons::NativeAppIconResolver::with_config(cache_dir, vec![apps_root], 64, 1024 * 1024);
    let assets = Arc::new(
        AssetService::new(
            dir.path().join("threads"),
            store,
            Some(dir.path().to_path_buf()),
        )
        .with_app_icons(resolver),
    );

    let url1 = assets
        .mint_native_app_icon_for_bundle(&bundle.to_string_lossy(), false)
        .expect("mint native app icon");
    assert!(url1.relative_url.ends_with("/native-app-icon.png"));

    // Second mint reuses the still-fresh capability token instead of churning claims.
    let url2 = assets
        .mint_cached_native_app_icon_for_bundle(&bundle.to_string_lossy())
        .expect("cached mint");
    assert_eq!(url1.relative_url, url2.relative_url);

    // Traversal is rejected with AssetError::Outside.
    assert_eq!(
        assets.mint_native_app_icon_for_bundle("/Applications/../etc/passwd.app", false),
        Err(AssetError::Outside)
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(assets)).await.unwrap();
    });

    let client = reqwest::Client::new();
    let full = format!("http://{addr}{}", url1.relative_url);
    let resp = client.get(&full).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "image/png");
    assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
    // Named by a hash of its source icon, not of its bytes: revalidated, never immutable (P14-2).
    assert_eq!(resp.headers()["cache-control"], "private, max-age=3600");
    assert_eq!(resp.bytes().await.unwrap().as_ref(), png64.as_slice());

    server.abort();
}

#[tokio::test]
async fn surface_icon_mint_and_serve_private_capability_url() {
    use base64::Engine as _;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let assets = Arc::new(AssetService::new(
        dir.path().join("threads"),
        Arc::new(store),
        Some(dir.path().to_path_buf()),
    ));

    let png32 = app_icons::tests::make_test_png(32, 32);
    let data_url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&png32)
    );
    let hash = assets
        .store_surface_icon_data_url(&data_url)
        .expect("store surface icon data url");

    let url1 = assets
        .mint_surface_icon(&hash)
        .expect("mint surface icon capability url");
    assert!(url1.relative_url.starts_with("/api/assets/"));
    assert!(url1.relative_url.ends_with("/surface-icon.png"));

    // Second mint reuses the still-fresh capability token instead of churning claims.
    let url2 = assets
        .mint_surface_icon(&hash)
        .expect("reuse surface icon capability url");
    assert_eq!(url1.relative_url, url2.relative_url);

    // Invalid hashes (traversal, uppercase, short) are rejected before touching disk.
    assert_eq!(
        assets.mint_surface_icon("../etc/passwd"),
        Err(AssetError::InvalidId)
    );
    assert_eq!(
        assets.mint_surface_icon(&hash.to_uppercase()),
        Err(AssetError::InvalidId)
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(assets)).await.unwrap();
    });

    let client = reqwest::Client::new();
    let full = format!("http://{addr}{}", url1.relative_url);
    let resp = client.get(&full).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "image/png");
    assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
    // Named by the SHA-256 of its PNG (P14-2).
    assert_eq!(
        resp.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(resp.bytes().await.unwrap().as_ref(), png32.as_slice());

    server.abort();
}

#[tokio::test]
async fn stream_file_range_aborts_if_file_is_modified_in_place_before_final_chunk() {
    use futures_util::StreamExt;
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mutable.mp4");
    let total = STREAM_CHUNK_SIZE * 2;
    std::fs::write(&path, vec![0x11u8; total]).unwrap();

    let std_file = std::fs::File::open(&path).unwrap();
    let initial_etag = strong_etag_from_metadata(&std_file.metadata().unwrap()).unwrap();
    let mut stream = stream_file_range(
        StreamedFile::new(std_file, None),
        total as u64,
        Some(initial_etag),
        Arc::new(std::sync::atomic::AtomicU64::new(0)),
    )
    .into_data_stream();

    // First 64 KiB chunk streams immediately.
    let first = stream
        .next()
        .await
        .expect("first chunk")
        .expect("first chunk ok");
    assert_eq!(first.len(), STREAM_CHUNK_SIZE);

    // Mutate the file in place (same inode) before the final chunk is emitted.
    let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    writer.write_all(&vec![0x22u8; total + 17]).unwrap();
    writer.flush().unwrap();
    drop(writer);

    // Final chunk must fail with an I/O error instead of completing Content-Length with mixed bytes.
    let mut saw_error = false;
    while let Some(item) = stream.next().await {
        if item.is_err() {
            saw_error = true;
            break;
        }
    }
    assert!(
        saw_error,
        "expected stream_file_range to abort when underlying file changed in place mid-transfer"
    );
}

#[test]
fn mint_populates_image_dimensions_and_file_revision_and_updates_on_edit() {
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let thread_id = ThreadId::new("thr-s3-meta");
    let ws = tempfile::tempdir().unwrap();
    let cwd = ws.path().to_str().unwrap().to_owned();
    create_test_thread(&*store, &thread_id, "s3", &cwd);

    let assets = AssetService::new(
        dir.path().join("threads"),
        store,
        Some(dir.path().to_path_buf()),
    );

    let make_png = |w: u32, h: u32| -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    };

    // Workspace image gets dimensions + revision; editing updates both.
    let shot = ws.path().join("shot.png");
    std::fs::write(&shot, make_png(640, 360)).unwrap();
    let first = assets
        .mint(AssetSource::WorkspaceFile {
            cwd: cwd.clone(),
            relative_path: "shot.png".into(),
        })
        .unwrap();
    assert_eq!(
        first.image_dimensions,
        Some(ImageDimensions {
            width: 640,
            height: 360
        })
    );
    assert!(
        first
            .file_revision
            .as_deref()
            .is_some_and(|r| !r.is_empty())
    );

    std::fs::write(&shot, [make_png(1280, 720), vec![0u8; 32]].concat()).unwrap();
    let edited = assets
        .mint(AssetSource::WorkspaceFile {
            cwd: cwd.clone(),
            relative_path: "shot.png".into(),
        })
        .unwrap();
    assert_eq!(
        edited.image_dimensions,
        Some(ImageDimensions {
            width: 1280,
            height: 720
        })
    );
    assert_ne!(edited.file_revision, first.file_revision);

    // Non-image workspace file omits image_dimensions but still carries file_revision.
    std::fs::write(ws.path().join("clip.mp4"), b"0123456789").unwrap();
    let video = assets
        .mint(AssetSource::WorkspaceFile {
            cwd: cwd.clone(),
            relative_path: "clip.mp4".into(),
        })
        .unwrap();
    assert_eq!(video.image_dimensions, None);
    assert!(video.file_revision.is_some());

    // ThreadBlob image also carries sniffed dimensions + file_revision.
    assets
        .put_thread_blob(&thread_id, "att-img", "image/png", &make_png(300, 200))
        .unwrap();
    let blob = assets
        .mint(AssetSource::ThreadBlob {
            thread_id: thread_id.clone(),
            attachment_id: "att-img".into(),
        })
        .unwrap();
    assert_eq!(
        blob.image_dimensions,
        Some(ImageDimensions {
            width: 300,
            height: 200
        })
    );
    assert!(blob.file_revision.is_some());

    // mint_remote preserves image_dimensions and file_revision from the owner AssetUrl.
    let relayed = assets.mint_remote("peer-node-1", &blob).unwrap();
    assert_eq!(relayed.image_dimensions, blob.image_dimensions);
    assert_eq!(relayed.file_revision, blob.file_revision);
}

#[cfg(unix)]
#[test]
fn thread_blobs_and_blobs_dir_enforce_owner_only_unix_modes() {
    use std::os::unix::fs::PermissionsExt;

    let mode_of = |p: &Path| {
        std::fs::symlink_metadata(p)
            .unwrap_or_else(|e| panic!("metadata for {}: {e}", p.display()))
            .permissions()
            .mode()
            & 0o777
    };

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
    let thread_id = ThreadId::new("thr-blob-perms");
    create_test_thread(&*store, &thread_id, "blob perms", "/tmp");

    let threads_dir = dir.path().join("threads");
    let assets = AssetService::new(threads_dir.clone(), store, Some(dir.path().to_path_buf()));
    let blob_ref = assets
        .put_thread_blob(&thread_id, "att-perm", "text/html", b"<h1>hi</h1>")
        .unwrap();

    let thread_dir = threads_dir.join(thread_id.as_str());
    let blobs_dir = thread_dir.join("blobs");
    let blob_path = thread_dir.join(&blob_ref.path);
    let index_path = thread_dir.join(INDEX_FILE);
    assert_eq!(mode_of(&blobs_dir), 0o700, "blobs/ dir must be 0700");
    assert_eq!(mode_of(&blob_path), 0o600, "written blob file must be 0600");
    assert_eq!(mode_of(&index_path), 0o600, "assets.json must be 0600");

    // Legacy 0o755 / 0o644 blobs dir and file are tightened on open.
    std::fs::set_permissions(&blobs_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&blob_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _ = assets
        .mint(AssetSource::ThreadBlob {
            thread_id: thread_id.clone(),
            attachment_id: "att-perm".into(),
        })
        .unwrap();
    assert_eq!(
        mode_of(&blobs_dir),
        0o700,
        "existing blobs/ dir must be tightened to 0700 on open"
    );
    assert_eq!(
        mode_of(&blob_path),
        0o600,
        "existing blob file must be tightened to 0600 on open"
    );
}

#[test]
fn poisoned_asset_claims_can_mint_and_open() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let assets = AssetService::new(dir.path().join("threads"), Arc::new(store), None);
    let hash = assets
        .store_surface_icon_png(&app_icons::tests::make_test_png(32, 32))
        .unwrap();
    std::thread::scope(|scope| {
        let claims = &assets.claims;
        assert!(
            scope
                .spawn(move || {
                    let _guard = claims.lock().unwrap();
                    panic!("poison asset claims");
                })
                .join()
                .is_err()
        );
    });
    let minted = assets.mint_surface_icon(&hash).unwrap();
    let token = minted.relative_url.split('/').nth(3).unwrap();
    assert!(assets.open_for_http(token, None, None).is_ok());
}

#[test]
fn poisoned_asset_index_returns_storage_error() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let thread = ThreadId::new("thr-poison-index");
    create_test_thread(&store, &thread, "index", "/tmp");
    let assets = AssetService::new(dir.path().join("threads"), Arc::new(store), None);
    std::thread::scope(|scope| {
        let index = &assets.index_lock;
        assert!(
            scope
                .spawn(move || {
                    let _guard = index.lock().unwrap();
                    panic!("poison index lock");
                })
                .join()
                .is_err()
        );
    });
    assert!(matches!(
        assets.list_html(&thread, None, 10),
        Err(AssetError::Storage)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn http_if_none_match_returns_304_with_zero_body_reads_and_svg_gets_xml_csp() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let repo = base.join("repo");
    let external = base.join(".gestalt");
    let data_dir = base.join("goat2-data");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    let svg_path = external.join("diagram.svg");
    std::fs::write(
        &svg_path,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"></svg>",
    )
    .unwrap();

    let (store, _) = crate::store::LaneAStore::open(&data_dir).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
    let thread = ThreadId::new("thr-304-svg");
    create_test_thread(&*store, &thread, "svg", repo.to_str().unwrap());
    let assets = Arc::new(AssetService::new(
        data_dir.join("threads"),
        store,
        Some(data_dir.clone()),
    ));
    let url = assets
        .mint_workspace_asset(
            repo.to_str().unwrap(),
            svg_path.to_str().unwrap(),
            Some(&thread),
        )
        .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let assets_for_router = assets.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(assets_for_router))
            .await
            .unwrap();
    });
    let client = reqwest::Client::new();
    let full_url = format!("http://{addr}{}", url.relative_url);

    let res = client.get(&full_url).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "image/svg+xml");
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    assert_eq!(res.headers()["content-security-policy"], XML_CSP);
    let etag = res.headers()["etag"].to_str().unwrap().to_owned();
    let _ = res.bytes().await.unwrap();

    // Conditional GET with matching If-None-Match returns 304 without reading file body.
    assets.reset_test_body_bytes_read();
    let cached = client
        .get(&full_url)
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(cached.status(), 304);
    assert_eq!(cached.headers()["etag"], etag.as_str());
    assert_eq!(cached.headers()["access-control-allow-origin"], "*");
    assert_eq!(assets.test_body_bytes_read(), 0);
    server.abort();
}

#[test]
fn put_thread_blob_persists_real_extension_and_reads_legacy_txt_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
    let thread_id = ThreadId::new("thr-real-ext");
    create_test_thread(&*store, &thread_id, "real ext", "/tmp");

    let threads_dir = dir.path().join("threads");
    let assets = AssetService::new(threads_dir.clone(), store, Some(dir.path().to_path_buf()));

    let png = app_icons::tests::make_test_png(16, 16);
    let png_ref = assets
        .put_thread_blob(&thread_id, "cell_1.0", "image/png", &png)
        .unwrap();
    assert!(
        png_ref.path.ends_with(".png"),
        "PNG blob must use .png extension, got {}",
        png_ref.path
    );
    assert!(!png_ref.path.ends_with(".txt"));

    let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
    let jpg_ref = assets
        .put_thread_blob(&thread_id, "cell_1.1", "image/jpeg", &jpeg)
        .unwrap();
    assert!(jpg_ref.path.ends_with(".jpg"), "got {}", jpg_ref.path);

    let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 \x18\x00\x00\x00";
    let webp_ref = assets
        .put_thread_blob(&thread_id, "cell_1.2", "image/webp", webp)
        .unwrap();
    assert!(webp_ref.path.ends_with(".webp"), "got {}", webp_ref.path);

    // Real PNG bytes passed with mismatched image/jpeg still persist as .png via magic sniffing.
    let sniffed_ref = assets
        .put_thread_blob(&thread_id, "cell_1.3", "image/jpeg", &png)
        .unwrap();
    assert!(
        sniffed_ref.path.ends_with(".png"),
        "magic-sniffed PNG should use .png, got {}",
        sniffed_ref.path
    );

    // text/html MUST never be misnamed by media magic sniffing (e.g. HTML starting with ID3/GIF89a).
    let html_bytes = b"ID3<div>hello</div>";
    let html_ref = assets
        .put_thread_blob(&thread_id, "html-1", "text/html", html_bytes)
        .unwrap();
    assert!(
        html_ref.path.ends_with(".html"),
        "text/html must stay .html, got {}",
        html_ref.path
    );

    // Backward compatibility: a legacy asset-png-*.txt file indexed in assets.json remains readable & servable.
    let thread_dir = threads_dir.join(thread_id.as_str());
    let legacy_rel = "blobs/asset-png-deadbeef.txt";
    std::fs::write(thread_dir.join(legacy_rel), &png).unwrap();
    let index_path = thread_dir.join(INDEX_FILE);
    let mut index = AssetService::read_index(&index_path).unwrap();
    index.attachments.insert(
        "legacy-cell.0".to_string(),
        IndexEntry {
            blob: BlobRef {
                path: legacy_rel.to_string(),
                size_bytes: png.len() as u64,
            },
            mime: "image/png".to_string(),
            sha256: sha256_hex(&png),
        },
    );
    AssetService::write_index(&index_path, &index).unwrap();

    let (read_bytes, read_mime) = assets
        .read_thread_blob(&thread_id, "legacy-cell.0")
        .unwrap();
    assert_eq!(read_bytes, png);
    assert_eq!(read_mime, "image/png");

    let url = assets
        .mint(AssetSource::ThreadBlob {
            thread_id: thread_id.clone(),
            attachment_id: "legacy-cell.0".to_string(),
        })
        .unwrap();
    let claim_id = url
        .relative_url
        .strip_prefix("/api/assets/")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let served = assets.serve(claim_id).unwrap();
    assert_eq!(served.bytes, png);
    assert_eq!(served.content_type, "image/png");
}
