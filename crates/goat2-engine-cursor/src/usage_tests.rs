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
fn snapshot(value: serde_json::Value) -> ProviderUsageSnapshot {
    match map_usage(&value, &target(PRODUCTION), "now") {
        ProbeUsageUpdate::Snapshot(snapshot) => snapshot,
        other => panic!("no snapshot: {other:?}"),
    }
}

/// `GetCurrentPeriodUsage.spendLimitUsage`: amounts in cents, int64 fields as JSON text, and zero
/// left out.
#[test]
fn on_demand_spend_becomes_credits() {
    let credits = |spend: serde_json::Value| {
        snapshot(serde_json::json!({
            "planUsage": {"totalPercentUsed": 100}, "spendLimitUsage": spend
        }))
        .credits
        .map(|c| (c.has_credits, c.unlimited, c.balance))
    };
    let some = |has, balance: &str| Some((has, false, Some(balance.to_owned())));
    assert_eq!(
        credits(serde_json::json!({
            "individualLimit": 5000, "individualUsed": 1266, "individualRemaining": 3734,
            "limitType": "user"
        })),
        some(true, "37.34")
    );
    // Used up: the zero remaining amount is not sent.
    assert_eq!(
        credits(serde_json::json!({"individualLimit": 5000, "individualUsed": 5000})),
        some(false, "0.00")
    );
    // On-demand use is switched off.
    assert_eq!(
        credits(serde_json::json!({"individualLimit": 0})),
        some(false, "0.00")
    );
    // The smallest remaining budget is the one that stops the account.
    assert_eq!(
        credits(serde_json::json!({
            "individualLimit": 5000, "individualRemaining": 5000,
            "pooledLimit": "100000", "pooledUsed": 99_000, "pooledRemaining": "1000",
            "limitType": "team"
        })),
        some(true, "10.00")
    );
    // No limit named: how much is left is unknown, so nothing is claimed.
    assert_eq!(credits(serde_json::json!({"individualUsed": 12})), None);
    assert_eq!(
        credits(serde_json::json!({"individualLimit": "many"})),
        None
    );
    assert_eq!(credits(serde_json::Value::Null), None);
}

#[test]
fn the_billing_cycle_length_names_the_window_kind() {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let start = 1_700_000_000_000_i64;
    for (days, kind) in [
        (1, UsageWindowKind::Session),
        (7, UsageWindowKind::Weekly),
        (14, UsageWindowKind::Other),
        (28, UsageWindowKind::Monthly),
        (31, UsageWindowKind::Monthly),
    ] {
        let window = snapshot(serde_json::json!({
            "billingCycleStart": start.to_string(),
            "billingCycleEnd": (start + days * DAY).to_string(),
            "planUsage": {"totalPercentUsed": 10}
        }))
        .windows
        .remove(0);
        assert_eq!(window.kind, kind, "{days} days");
        assert_eq!(window.window_duration_mins, Some(days as u64 * 24 * 60));
    }
    // Without both ends the plan's own period is monthly, as before.
    let unknown = snapshot(serde_json::json!({"planUsage": {"totalPercentUsed": 10}}));
    assert_eq!(unknown.windows[0].kind, UsageWindowKind::Monthly);
    assert_eq!(unknown.windows[0].window_duration_mins, None);
}

/// A person signed in with Cursor's own browser login: GOAT holds no credential, so usage stays
/// as it was, every time, without a request and without reading Cursor's token files.
#[tokio::test]
async fn a_cli_browser_login_never_reads_usage() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let home = tempfile::tempdir().unwrap();
    let auth = serde_json::json!({"accessToken": "cli-token", "refreshToken": "cli-refresh"});
    for folder in ["cursor", ".cursor", ".config/cursor"] {
        std::fs::create_dir_all(home.path().join(folder)).unwrap();
        std::fs::write(home.path().join(folder).join("auth.json"), auth.to_string()).unwrap();
    }
    let mut instance = target(&endpoint);
    instance.home = Some(home.path().to_path_buf());
    let env = &mut instance.launch.as_mut().unwrap().env;
    env.insert("CURSOR_API_KEY".into(), String::new());
    env.insert("CURSOR_AUTH_TOKEN".into(), String::new());
    env.insert("HOME".into(), home.path().to_string_lossy().into_owned());
    for _ in 0..3 {
        assert_eq!(
            read_usage_limits_with(&instance, Some(home.path()), "now", Duration::from_secs(5))
                .await,
            ProbeUsageUpdate::Unchanged
        );
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "nothing was sent"
    );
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
