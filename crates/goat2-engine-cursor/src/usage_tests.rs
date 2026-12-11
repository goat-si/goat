use super::*;
use goat2_engine_api::LaunchSpec;
use std::collections::BTreeMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn target(endpoint: &str) -> ProviderTarget {
    ProviderTarget {
        instance_id: "cursor-test".into(),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![],
            env: BTreeMap::from([
                ("CURSOR_API_KEY".into(), "test-key".into()),
                ("CURSOR_BACKEND_URL".into(), endpoint.into()),
            ]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}
#[test]
fn maps_windows_and_rejects_unsafe_backends() {
    let value = serde_json::json!({"billingCycleStart":"1700000000000", "billingCycleEnd":"1700003600000", "planUsage":{"totalPercentUsed":110, "autoPercentUsed":-5, "apiPercentUsed":42}});
    let ProbeUsageUpdate::Snapshot(result) = map_usage(&value, &target(PRODUCTION), "now") else {
        panic!("missing snapshot")
    };
    assert_eq!(result.windows.len(), 3);
    assert_eq!(result.windows[0].used_percent, 100.0);
    assert_eq!(result.windows[1].used_percent, 0.0);
    assert_eq!(result.windows[0].window_duration_mins, Some(60));
    assert_eq!(
        result.windows[0].resets_at.as_deref(),
        Some("2023-11-14T23:13:20.000Z")
    );
    assert!(matches!(
        map_usage(&serde_json::json!({}), &target(PRODUCTION), "now"),
        ProbeUsageUpdate::Clear
    ));
    for url in [
        "http://example.com",
        "https://user:pass@example.com",
        "https://example.com/?x=1",
        "https://example.com/#x",
    ] {
        assert!(backend(Some(url)).is_none());
    }
}
#[tokio::test]
async fn exchanges_key_and_reads_dashboard() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for (path, token, response) in [
            (
                "/auth/exchange_user_api_key",
                "test-key",
                r#"{"accessToken":"access"}"#,
            ),
            (
                "/aiserver.v1.DashboardService/GetCurrentPeriodUsage",
                "access",
                r#"{"planUsage":{"totalPercentUsed":25}}"#,
            ),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = vec![0; 8192];
            let n = stream.read(&mut data).await.unwrap();
            let request = String::from_utf8_lossy(&data[..n]).to_ascii_lowercase();
            assert!(request.starts_with(&format!("post {} ", path.to_ascii_lowercase())));
            assert!(request.contains(&format!("authorization: bearer {token}")));
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    assert!(matches!(
        read_usage_limits(&target(&endpoint), "now", Duration::from_secs(5)).await,
        ProbeUsageUpdate::Snapshot(_)
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn auth_failure_clears_but_unreachable_preserves_usage() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 8192];
        let _ = stream.read(&mut request).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
    });
    assert!(matches!(
        read_usage_limits(&target(&endpoint), "now", Duration::from_secs(5)).await,
        ProbeUsageUpdate::Clear
    ));
    server.await.unwrap();
    assert!(matches!(
        read_usage_limits(&target(&endpoint), "now", Duration::from_secs(5)).await,
        ProbeUsageUpdate::Unchanged
    ));
}

#[test]
fn the_key_follows_the_backend_the_cli_uses() {
    let mut instance = target("https://instance.example.test");
    assert_eq!(
        effective_backend(&instance, Some("https://host.example.test")),
        Some("https://instance.example.test")
    );
    if let Some(launch) = instance.launch.as_mut() {
        launch.env.remove("CURSOR_BACKEND_URL");
    }
    assert_eq!(
        effective_backend(&instance, Some(" https://host.example.test ")),
        Some("https://host.example.test"),
        "a host backend the child inherits wins over production"
    );
    assert_eq!(effective_backend(&instance, Some("  ")), None);
    assert_eq!(effective_backend(&instance, None), None);
}

/// GOAT's stored browser sign-in (crate::stored_sign_in) reads usage like an API key, as the engine
/// helper did, and only for the backend it was made for.
#[tokio::test]
async fn a_stored_sign_in_reads_usage_for_its_backend() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("provider-auth/cursor-test/cursor.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        serde_json::json!({"version":1, "backendUrl":endpoint, "apiKey":"stored-key", "createdAtMs":1})
            .to_string(),
    )
    .unwrap();
    let server = tokio::spawn(async move {
        for (path, token, response) in [
            (
                "/auth/exchange_user_api_key",
                "stored-key",
                r#"{"accessToken":"access"}"#,
            ),
            (
                "/aiserver.v1.DashboardService/GetCurrentPeriodUsage",
                "access",
                r#"{"planUsage":{"totalPercentUsed":25}}"#,
            ),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = vec![0; 8192];
            let n = stream.read(&mut data).await.unwrap();
            let request = String::from_utf8_lossy(&data[..n]).to_ascii_lowercase();
            assert!(request.starts_with(&format!("post {} ", path.to_ascii_lowercase())));
            assert!(request.contains(&format!("authorization: bearer {token}")));
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK
Content-Length: {}
Connection: close

{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let mut instance = target(&endpoint);
    instance
        .launch
        .as_mut()
        .unwrap()
        .env
        .remove("CURSOR_API_KEY");
    assert!(matches!(
        read_usage_limits_with(&instance, Some(data.path()), "now", Duration::from_secs(5)).await,
        ProbeUsageUpdate::Snapshot(_)
    ));
    server.await.unwrap();
    // Without the data dir there is no credential: the last observation stays.
    assert!(matches!(
        read_usage_limits_with(&instance, None, "now", Duration::from_secs(5)).await,
        ProbeUsageUpdate::Unchanged
    ));
    // A sign-in made for another backend is never sent to this one.
    instance
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("CURSOR_BACKEND_URL".into(), "http://127.0.0.1:9".into());
    assert!(matches!(
        read_usage_limits_with(&instance, Some(data.path()), "now", Duration::from_secs(5)).await,
        ProbeUsageUpdate::Unchanged
    ));
}
