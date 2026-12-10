use super::{EntryError, GoatEntry};
use crate::runtime::http::Http;
use axum::{
    Router,
    extract::{OriginalUri, State},
    http::StatusCode,
    routing::put,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

type RecordedWrites = Arc<Mutex<Vec<(String, Value)>>>;

#[tokio::test]
async fn replaces_the_goat_entry_and_encodes_session_ids() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/{*path}",
            put(
                |State(seen): State<RecordedWrites>,
                 OriginalUri(uri): OriginalUri,
                 axum::Json(body): axum::Json<Value>| async move {
                    seen.lock().await.push((uri.path().to_owned(), body));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = Http::new(&format!("http://{address}"), None).unwrap();
    let entry = GoatEntry::new(http, "a/b").unwrap();
    entry.replace("new instructions").await.unwrap();
    let writes = seen.lock().await;
    assert_eq!(
        writes.as_slice(),
        &[(
            "/api/experimental/session/a%2Fb/instructions/entries/goat".into(),
            json!({"value":"new instructions"})
        )]
    );
    task.abort();
}

#[tokio::test]
async fn tagged_missing_session_is_a_server_error() {
    let app = Router::new().route(
        "/{*path}",
        put(|| async { (StatusCode::NOT_FOUND, axum::Json(json!({"_tag":null}))) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let entry =
        GoatEntry::new(Http::new(&format!("http://{address}"), None).unwrap(), "s").unwrap();
    assert_eq!(entry.write("").await, Err(EntryError::Transport));
    task.abort();
}

#[tokio::test]
async fn untagged_not_found_is_a_missing_endpoint() {
    let app = Router::new().route(
        "/{*path}",
        put(|| async { (StatusCode::NOT_FOUND, "not found") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let entry =
        GoatEntry::new(Http::new(&format!("http://{address}"), None).unwrap(), "s").unwrap();
    assert_eq!(entry.write("").await, Err(EntryError::MissingEndpoint));
    task.abort();
}

#[tokio::test]
async fn abandoned_write_causes_a_second_withdrawal_write() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;
    let count = Arc::new(AtomicUsize::new(0));
    let ready = Arc::new(Notify::new());
    let state = (count.clone(), ready.clone());
    let app = Router::new()
        .route(
            "/{*path}",
            put(
                |State((count, ready)): State<(Arc<AtomicUsize>, Arc<Notify>)>| async move {
                    if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        ready.notify_one();
                        std::future::pending::<()>().await;
                    }
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let entry = Arc::new(
        GoatEntry::new(Http::new(&format!("http://{address}"), None).unwrap(), "s").unwrap(),
    );
    let writing = tokio::spawn({
        let entry = entry.clone();
        async move { entry.write("old").await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), ready.notified())
        .await
        .unwrap();
    writing.abort();
    assert!(writing.await.is_err());
    tokio::time::timeout(std::time::Duration::from_secs(5), entry.replace("new"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 3);
    server.abort();
}

#[tokio::test]
async fn withdrawal_times_out_when_server_never_answers() {
    use tokio::sync::Notify;
    let ready = Arc::new(Notify::new());
    let app = Router::new()
        .route(
            "/{*path}",
            put(|State(ready): State<Arc<Notify>>| async move {
                ready.notify_one();
                std::future::pending::<StatusCode>().await
            }),
        )
        .with_state(ready.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let entry = Arc::new(
        GoatEntry::new(Http::new(&format!("http://{address}"), None).unwrap(), "s").unwrap(),
    );
    let replace = tokio::spawn({
        let entry = entry.clone();
        async move { entry.replace("new").await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), ready.notified())
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(11)).await;
    assert_eq!(replace.await.unwrap(), Err(EntryError::Timeout));
    server.abort();
}
