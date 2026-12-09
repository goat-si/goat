//! Latest-version feeds: parsing, platform mapping, and the live backend against loopback feeds.

use std::sync::Arc;

use super::*;
use crate::service::fleet_updater::LiveFleetBackend;

const AGY_MANIFEST: &str = r#"{"version":"1.5.24","url":"https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-1/linux-x64/cli_linux_x64.tar.gz","sha512":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;

#[test]
fn opencodex_latest_reads_the_release_version_and_ignores_previews() {
    let body =
        br#"{"version":"2.100.14","notes":"x","pub_date":"2026-12-04T09:13:01Z","platforms":{}}"#;
    assert_eq!(parse_opencodex_latest(body).as_deref(), Some("2.100.14"));
    assert_eq!(
        parse_opencodex_latest(br#"{"version":"v2.100.14"}"#).as_deref(),
        Some("2.100.14")
    );
    assert_eq!(
        parse_opencodex_latest(br#"{"version":"2.101.0-preview.3"}"#),
        None
    );
    assert_eq!(parse_opencodex_latest(b"<html>rate limited</html>"), None);
}

#[test]
fn agy_manifest_names_follow_google_cli_targets() {
    let mac = platform_from_uname("Darwin", "arm64", false).unwrap();
    let linux = platform_from_uname("Linux", "x86_64", false).unwrap();
    let alpine = platform_from_uname("Linux", "aarch64", true).unwrap();
    let win = platform_from_uname("MINGW64_NT-10.0", "x86_64", false).unwrap();
    assert_eq!(agy_manifest_target(mac), "darwin_arm64");
    assert_eq!(agy_manifest_target(linux), "linux_amd64");
    assert_eq!(agy_manifest_target(alpine), "linux_arm64_musl");
    assert_eq!(agy_manifest_target(win), "windows_amd64");
    assert!(!platform_from_uname("Darwin", "arm64", true).unwrap().musl);
    assert_eq!(platform_from_uname("SunOS", "sparc", false), None);
    let manifest = AGY_MANIFEST.as_bytes();
    assert_eq!(
        parse_agy_manifest(br#"{"version":"1.5.24","url":"https://example.com/x","sha512":"ab"}"#),
        None
    );
    assert_eq!(parse_agy_manifest(manifest).as_deref(), Some("1.5.24"));
}

#[test]
fn the_remote_probe_reports_its_platform_line() {
    let out = "RUNTIME\tagy\t1.5.22\nPLATFORM\tLinux\tx86_64\t0\n";
    assert_eq!(
        parse_remote_platform(out),
        platform_from_uname("Linux", "x86_64", false)
    );
    assert_eq!(parse_remote_platform("RUNTIME\tagy\t1.5.22\n"), None);
    assert!(REMOTE_PLATFORM_PROBE.contains("uname -s"));
}

#[test]
fn every_runtime_names_a_feed_or_says_it_has_none() {
    for runtime in [
        "codex",
        "claude",
        "opencode",
        "pi",
        "opencodex",
        "agy",
        "cursor",
    ] {
        assert_ne!(
            latest_version_source(runtime),
            LatestVersionSource::None,
            "{runtime}"
        );
    }
    assert_eq!(latest_version_source("grok"), LatestVersionSource::None);
    assert_eq!(LatestVersionMiss::NoFeed.reason(), "latest_version_no_feed");
}

/// A loopback HTTP server answering `GET <path>` with the body mapped to it (404 otherwise).
async fn feed_server(routes: Vec<(&'static str, &'static str)>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
                let (status, body) = routes
                    .iter()
                    .find(|(p, _)| *p == path)
                    .map_or(("404 Not Found", ""), |(_, b)| ("200 OK", *b));
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn backend(base: &str) -> LiveFleetBackend {
    LiveFleetBackend::new("This Mac", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_npm_registry_base_url(format!("{base}/npm"))
        .with_opencodex_latest_url(format!("{base}/ocx/latest.json"))
        .with_agy_manifest_base_url(format!("{base}/agy"))
        .with_cursor_install_url(format!("{base}/cursor/install"))
}

#[tokio::test]
async fn the_backend_reads_opencodex_and_agy_latest_versions_from_their_feeds() {
    let base = feed_server(vec![
        (
            "/ocx/latest.json",
            r#"{"version":"2.100.14","platforms":{}}"#,
        ),
        ("/agy/linux_amd64.json", AGY_MANIFEST),
        ("/npm/@openai%2fcodex/latest", r#"{"version":"0.174.0"}"#),
        ("/cursor/install", CURSOR_INSTALL),
    ])
    .await;
    let live = backend(&base);
    let linux = platform_from_uname("Linux", "x86_64", false);
    assert_eq!(
        live.fetch_latest_runtime_version("opencodex", linux).await,
        Ok("2.100.14".into())
    );
    assert_eq!(
        live.fetch_latest_runtime_version("agy", linux).await,
        Ok("1.5.24".into())
    );
    assert_eq!(
        live.fetch_latest_runtime_version("codex", None).await,
        Ok("0.174.0".into())
    );
    assert_eq!(
        live.fetch_latest_runtime_version("cursor", None).await,
        Ok("2026.12.04-3564be9".into())
    );
}

/// The lines of https://cursor.com/install that name its release (2026-12-09).
const CURSOR_INSTALL: &str = r#"TEMP_EXTRACT_DIR="$HOME/.local/share/cursor-agent/versions/.tmp-2026.12.04-3564be9-$(date +%s)"
DOWNLOAD_URL="https://downloads.cursor.com/lab/2026.12.04-3564be9/${OS}/${ARCH}/agent-cli-package.tar.gz"
"#;

#[test]
fn cursors_release_is_read_from_its_installer_script() {
    assert_eq!(
        parse_cursor_install_script(CURSOR_INSTALL.as_bytes()).as_deref(),
        Some("2026.12.04-3564be9")
    );
    // Two different releases, a malformed one, or none: no version.
    assert_eq!(
        parse_cursor_install_script(
            b"downloads.cursor.com/lab/2026.12.04-3564be9/a downloads.cursor.com/lab/2026.12.05-aaaaaaa/b"
        ),
        None
    );
    assert_eq!(
        parse_cursor_install_script(b"downloads.cursor.com/lab/latest/x"),
        None
    );
    assert_eq!(parse_cursor_install_script(b"echo hi"), None);
}

#[tokio::test]
async fn the_backend_says_why_a_latest_version_is_missing() {
    let base = feed_server(vec![]).await;
    let live = backend(&base);
    let mac = platform_from_uname("Darwin", "arm64", false);
    assert_eq!(
        live.fetch_latest_runtime_version("grok", mac).await,
        Err(LatestVersionMiss::NoFeed)
    );
    assert_eq!(
        live.fetch_latest_runtime_version("cursor", mac).await,
        Err(LatestVersionMiss::FeedUnreachable)
    );
    assert_eq!(
        live.fetch_latest_runtime_version("agy", None).await,
        Err(LatestVersionMiss::PlatformUnknown)
    );
    assert_eq!(
        live.fetch_latest_runtime_version("agy", mac).await,
        Err(LatestVersionMiss::FeedUnreachable)
    );
    assert_eq!(
        live.fetch_latest_runtime_version("opencodex", mac).await,
        Err(LatestVersionMiss::FeedUnreachable)
    );
}

#[test]
fn a_runtime_ahead_of_the_feed_is_never_offered_an_update() {
    // terra review P1: a newer OpenCodex preview against the stable feed.
    assert!(!runtime_update_available(
        Some("2.101.0-preview.3"),
        Some("2.100.14")
    ));
    assert!(runtime_update_available(Some("2.100.12"), Some("2.100.14")));
    assert!(runtime_update_available(
        Some("2.100.14-preview.1"),
        Some("2.100.14")
    ));
    assert!(!runtime_update_available(
        Some("2.100.14"),
        Some("2.100.14")
    ));
    assert!(!runtime_update_available(Some("0.175.0"), Some("0.174.0")));
    assert!(runtime_update_available(Some("v1.5.22"), Some("1.5.24")));
    assert!(!runtime_update_available(Some("1.5.24"), None));
    assert!(runtime_update_available(None, Some("1.5.24")));
    assert!(runtime_update_available(Some("nightly-abc"), Some("1.0.0")));
}

/// #4769: versions are ordered (any number of numeric parts, semver prereleases); a downgrade is
/// never offered, and a latest version GOAT cannot order is not offered over a known one.
#[test]
fn runtime_versions_are_ordered_and_unordered_ones_are_not_offered() {
    assert!(!runtime_update_available(Some("10"), Some("9")));
    assert!(runtime_update_available(Some("9"), Some("10")));
    assert!(!runtime_update_available(Some("1.5.24"), Some("1.5.24.0")));
    assert!(runtime_update_available(
        Some("2.1.0-beta.2"),
        Some("2.1.0-beta.11")
    ));
    assert!(!runtime_update_available(
        Some("2.1.0-beta.11"),
        Some("2.1.0-beta.2")
    ));
    assert!(!runtime_update_available(Some("1.0.0"), Some("latest!")));
}

/// #4769: the npm feed is the registry this machine's npm config names (a mirror in ~/.npmrc).
#[tokio::test]
async fn the_npm_feed_follows_the_users_npmrc() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = if request.starts_with("GET /mirror/@openai%2fcodex/latest ") {
                r#"{"version":"0.174.0"}"#
            } else {
                ""
            };
            let status = if body.is_empty() {
                "404 Not Found"
            } else {
                "200 OK"
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".npmrc"),
        format!("registry=http://{addr}/mirror/\n"),
    )
    .unwrap();
    let live = LiveFleetBackend::new("m", "0.0.0", None, Arc::new(Vec::new))
        .with_runtime_home(home.path().to_path_buf());
    assert_eq!(
        live.fetch_latest_runtime_version("codex", None)
            .await
            .as_deref(),
        Ok("0.174.0")
    );
}
