use axum::http::Method;

use super::*;
use crate::chrome_bridge_http::tests::{send_json, spawn_test_server};

#[tokio::test]
async fn the_bundled_extension_is_saved_to_downloads_or_sent_and_the_store_one_installs_without_an_id()
 {
    let tmp = tempfile::tempdir().unwrap();
    let (base, env, server) = spawn_test_server(tmp.path()).await;
    let call = |method: Method, path: &str| {
        let (base, path) = (base.clone(), format!("/api/browser/chrome-bridge/{path}"));
        async move { send_json(&base, method, &path, Some("secret-ui-token"), None).await }
    };

    let (status, _, body) = call(Method::POST, "download-extension").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "extension_package_unavailable");

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("manifest.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    let manifest = br#"{"name":"GOAT Browser Bridge","version":"0.1.1"}"#;
    std::io::Write::write_all(&mut zip, manifest).unwrap();
    let zip = zip.finish().unwrap().into_inner();
    std::fs::write(tmp.path().join("goat-browser-bridge.zip"), &zip).unwrap();

    let (status, _, saved) = call(Method::POST, "download-extension").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        saved["displayPath"],
        "~/Downloads/goat-browser-bridge-extension"
    );
    let folder = env.home_dir.join("Downloads/goat-browser-bridge-extension");
    assert_eq!(saved["path"], folder.display().to_string());
    assert_eq!(
        std::fs::read(folder.join("manifest.json")).unwrap(),
        manifest
    );

    let url = format!("{base}/api/browser/chrome-bridge/extension.zip");
    let request = reqwest::Client::new()
        .get(url)
        .bearer_auth("secret-ui-token");
    let sent = request.send().await.unwrap();
    assert_eq!(sent.headers()[header::CONTENT_TYPE], "application/zip");
    assert_eq!(sent.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(sent.bytes().await.unwrap(), zip);

    let (status, _, installed) = call(Method::POST, "install").await;
    assert_eq!(status, StatusCode::OK);
    let published = installer::PUBLISHED_EXTENSION_ID;
    assert_eq!(installed["allowedExtensionIds"], json!([published]));
    let store = installed["chromeWebStoreUrl"].as_str().unwrap();
    assert!(store.ends_with(published));
    server.abort();
}
