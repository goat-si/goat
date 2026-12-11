use super::*;
use tokio::net::TcpListener;

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

async fn spawn_test_server(data_dir: PathBuf) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(
        data_dir,
        "test-token".into(),
        HttpGuard::for_server(addr.port()),
    );
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn upload_and_get_bot_avatar_enforces_auth_and_magic_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let (base, handle) = spawn_test_server(dir.path().to_path_buf()).await;
    let client = reqwest::Client::new();

    // Unauthenticated POST is rejected.
    let unauth = client
        .post(format!("{base}/api/bots/avatars"))
        .header("content-type", "image/png")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // SVG upload is rejected even with valid token.
    let svg = client
        .post(format!("{base}/api/bots/avatars"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/svg+xml")
        .body("<svg></svg>")
        .send()
        .await
        .unwrap();
    assert_eq!(svg.status(), StatusCode::BAD_REQUEST);

    // Mismatched magic bytes are rejected.
    let mismatch = client
        .post(format!("{base}/api/bots/avatars"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/jpeg")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);

    // Valid PNG upload persists and serves back with strict security headers.
    let ok = client
        .post(format!("{base}/api/bots/avatars"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/png")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let val: serde_json::Value = ok.json().await.unwrap();
    let avatar_path = val["avatarPath"].as_str().unwrap();
    assert!(goat2_contracts::bot::is_valid_bot_avatar_path(avatar_path));

    let fetched = client
        .get(format!("{base}{avatar_path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    assert_eq!(
        fetched.headers().get("content-type").unwrap(),
        "image/png"
    );
    assert_eq!(
        fetched.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(
        fetched.headers().get("content-security-policy").unwrap(),
        "default-src 'none'; sandbox"
    );
    let fetched_bytes = fetched.bytes().await.unwrap();
    assert_eq!(&fetched_bytes[..], TINY_PNG);

    // Invalid filename is 404.
    let bad = client
        .get(format!("{base}/api/bots/avatars/not-valid.png"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::NOT_FOUND);

    // Unauthenticated from-media is rejected.
    let unauth_media = client
        .post(format!("{base}/api/bots/avatars/from-media"))
        .header("content-type", "application/json")
        .body(r#"{"libraryItemId":"item-1"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_media.status(), StatusCode::UNAUTHORIZED);

    // Missing media item returns 404.
    let missing_media = client
        .post(format!("{base}/api/bots/avatars/from-media"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "application/json")
        .body(r#"{"libraryItemId":"nonexistent-item"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_media.status(), StatusCode::NOT_FOUND);

    // Path traversal id returns 400.
    let bad_id = client
        .post(format!("{base}/api/bots/avatars/from-media"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "application/json")
        .body(r#"{"libraryItemId":"../secret"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_id.status(), StatusCode::BAD_REQUEST);

    handle.abort();
}
