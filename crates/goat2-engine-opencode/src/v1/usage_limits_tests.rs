use super::*;
use serde_json::json;

#[test]
fn requires_all_windows_and_clamps_percentages() {
    let body = json!({"usage":{"rolling":{"percent":120,"resetsAt":"2026-12-11T00:00:00Z"},"weekly":{"percent":-1,"resetsAt":"2026-12-12T00:00:00Z"},"monthly":{"percent":50,"resetsAt":"2026-12-13T00:00:00Z"}}});
    let usage = parse_usage("opencode", "2026-12-11T00:00:00Z", &body).unwrap();
    assert_eq!(usage.windows.len(), 3);
    assert_eq!(usage.windows[0].used_percent, 100.0);
    assert_eq!(usage.windows[1].used_percent, 0.0);
    assert!(parse_usage("opencode", "now", &json!({"usage":{}})).is_none());
}

#[tokio::test]
async fn retries_stored_credentials_and_clears_on_forbidden() {
    use axum::{
        Router,
        http::{HeaderMap, StatusCode},
        routing::get,
    };
    use std::{
        collections::BTreeMap,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("opencode")).unwrap();
    let db = rusqlite::Connection::open(folder.path().join("opencode/opencode.db")).unwrap();
    db.execute_batch("CREATE TABLE credential(integration_id TEXT, active INTEGER, time_created INTEGER, id INTEGER, value TEXT);").unwrap();
    db.execute(
        "INSERT INTO credential VALUES (?1, 1, 1, 1, ?2)",
        ("opencode", r#"{"type":"key","key":"first"}"#),
    )
    .unwrap();
    db.execute(
        "INSERT INTO credential VALUES (?1, 1, 1, 2, ?2)",
        ("opencode-go", r#"{"type":"key","key":"second"}"#),
    )
    .unwrap();
    drop(db);
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let app = Router::new().route(
        "/usage",
        get(move |headers: HeaderMap| {
            let seen = seen.clone();
            async move {
                let attempt = seen.fetch_add(1, Ordering::SeqCst);
                assert_eq!(
                    headers["authorization"],
                    if attempt == 0 {
                        "Bearer first"
                    } else {
                        "Bearer second"
                    }
                );
                if attempt == 0 {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::FORBIDDEN
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/usage", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let launch = LaunchSpec {
        binary: None,
        args: vec![],
        env: BTreeMap::from([
            (
                "XDG_DATA_HOME".into(),
                folder.path().to_string_lossy().into_owned(),
            ),
            ("OPENCODE_SERVER_URL".into(), String::new()),
            ("OPENCODE_AUTH_CONTENT".into(), String::new()),
            ("OPENCODE_DB".into(), "opencode.db".into()),
            ("OPENCODE_API_KEY".into(), String::new()),
        ]),
    };
    assert_eq!(
        read_at("opencode", "2026-12-11T00:00:00Z", Some(&launch), &url).await,
        UsageReport::Clear
    );
    assert_eq!(count.load(Ordering::SeqCst), 2);
}
