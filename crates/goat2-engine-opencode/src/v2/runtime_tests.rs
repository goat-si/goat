use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use super::{Options, connect};
use crate::seam::ExternalServer;
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use serde_json::json;

fn classify(version: &str) -> Option<(bool, String)> {
    (version == "2.0.28" || version == "1.15.13")
        .then(|| (version.starts_with('2'), version.to_owned()))
}

async fn info(headers: HeaderMap) -> impl IntoResponse {
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        != Some("Basic b3BlbmNvZGU6cHc=")
    {
        return (StatusCode::UNAUTHORIZED, axum::Json(json!({}))).into_response();
    }
    axum::Json(json!({"version":"2.0.28"})).into_response()
}

async fn event(State(count): State<Arc<AtomicUsize>>, headers: HeaderMap) -> impl IntoResponse {
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        != Some("Basic b3BlbmNvZGU6cHc=")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    count.fetch_add(1, Ordering::SeqCst);
    (
        [(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")],
        "data: {\"type\":\"test\"}\n\n",
    )
        .into_response()
}

async fn setup() -> (Options, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let count = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/api/info", get(info))
        .route("/api/event", get(event))
        .with_state(count.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (
        Options {
            cwd: PathBuf::from("."),
            launch: None,
            external: Some(ExternalServer {
                url: format!("http://{address}"),
                password: "pw".into(),
            }),
            skill_dirs: vec![],
            session: true,
        },
        count,
        task,
    )
}

#[tokio::test]
async fn authenticates_opens_one_stream_and_reconnects_only_after_failure() {
    let (options, count, task) = setup().await;
    let mut runtime = connect(options, classify).await.ok().unwrap();
    assert_eq!(runtime.version, "2.0.28");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(runtime.reconnect().await.is_err());
    assert_eq!(
        runtime.next().await.unwrap().json(),
        Some(json!({"type":"test"}))
    );
    assert!(runtime.next().await.is_err());
    runtime.reconnect().await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2);
    runtime.close().await;
    assert!(runtime.reconnect().await.is_err());
    task.abort();
}

#[tokio::test]
async fn rejects_an_unverified_version_and_bad_credentials() {
    let (mut options, _, task) = setup().await;
    assert!(
        connect(
            Options {
                cwd: options.cwd.clone(),
                launch: None,
                external: options.external.clone(),
                skill_dirs: vec![],
                session: false
            },
            |_| None
        )
        .await
        .is_err()
    );
    options.external.as_mut().unwrap().password = "wrong".into();
    assert!(connect(options, classify).await.is_err());
    task.abort();
}

#[tokio::test]
async fn rejects_an_event_response_without_the_sse_media_type() {
    let app = Router::new()
        .route("/api/info", get(info))
        .route("/api/event", get(|| async { axum::Json(json!({})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let options = Options {
        cwd: PathBuf::from("."),
        launch: None,
        external: Some(ExternalServer {
            url: format!("http://{address}"),
            password: "pw".into(),
        }),
        skill_dirs: vec![],
        session: false,
    };
    assert!(connect(options, classify).await.is_err());
    task.abort();
}

#[tokio::test]
async fn rejects_info_with_an_unexpected_status() {
    let app = Router::new().route(
        "/api/info",
        get(|| async { (StatusCode::CREATED, axum::Json(json!({"version":"2.0.28"}))) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let options = Options {
        cwd: PathBuf::from("."),
        launch: None,
        external: Some(ExternalServer {
            url: format!("http://{address}"),
            password: String::new(),
        }),
        skill_dirs: vec![],
        session: false,
    };
    assert!(connect(options, classify).await.is_err());
    task.abort();
}
