//! The pinned SDK's answer rules (`make6` `request` / `json` / `declared`) against a mock.

use std::time::Duration;

use axum::{
    Router,
    http::{StatusCode, Uri, header},
    routing::get,
};
use serde_json::json;

use super::{CallError, INFO, PERMISSION_REPLY, Route, call, located, segment};
use crate::runtime::http::{Http, Request};

async fn mock() -> (Http, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route("/ok", get(|| async { axum::Json(json!({"data": [1]})) }))
        .route(
            "/created",
            get(|| async { (StatusCode::CREATED, axum::Json(json!({}))) }),
        )
        .route(
            "/declared",
            get(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    axum::Json(json!({"_tag": "Unauthorized", "message": "secret"})),
                )
            }),
        )
        .route(
            "/declared-text",
            get(|| async { (StatusCode::UNAUTHORIZED, "nope") }),
        )
        .route(
            "/teapot",
            get(|| async { (StatusCode::IM_A_TEAPOT, axum::Json(json!({}))) }),
        )
        .route("/text", get(|| async { "plain" }))
        .route(
            "/empty",
            get(|| async { ([(header::CONTENT_TYPE, "application/json")], "") }),
        )
        .route(
            "/problem",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/problem+json")],
                    r#"{"ok":true}"#,
                )
            }),
        )
        .route("/no-content", get(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/slow",
            get(|| async {
                // discipline-allow: test-fixed-sleep a mock route that never answers in time is the case under test
                tokio::time::sleep(Duration::from_secs(30)).await;
                axum::Json(json!({}))
            }),
        )
        .route(
            "/query",
            get(|uri: Uri| async move { axum::Json(json!({"q": uri.query()})) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (Http::new(&url, None).unwrap(), task)
}

#[tokio::test]
async fn answers_follow_the_route_rules() {
    let (http, task) = mock().await;
    let get = |path: &'static str| Request::get(path);
    assert_eq!(
        call(&http, get("/ok"), INFO).await.unwrap(),
        json!({"data": [1]})
    );
    assert!(matches!(
        call(&http, get("/created"), INFO).await,
        Err(CallError::Failed)
    ));
    let declared = call(&http, get("/declared"), INFO).await.unwrap_err();
    assert_eq!(declared.declared().unwrap()["_tag"], "Unauthorized");
    assert_eq!(format!("{declared:?}"), "Declared", "bodies never print");
    assert!(matches!(
        call(&http, get("/declared-text"), INFO).await,
        Err(CallError::Failed)
    ));
    assert!(matches!(
        call(&http, get("/teapot"), INFO).await,
        Err(CallError::Failed)
    ));
    assert!(matches!(
        call(&http, get("/text"), INFO).await,
        Err(CallError::Failed)
    ));
    assert!(matches!(
        call(&http, get("/empty"), INFO).await,
        Err(CallError::Failed)
    ));
    assert_eq!(
        call(&http, get("/problem"), INFO).await.unwrap(),
        json!({"ok": true})
    );
    assert!(
        call(&http, get("/no-content"), PERMISSION_REPLY)
            .await
            .unwrap()
            .is_null()
    );
    assert!(matches!(
        call(&http, get("/ok"), Route::no_content(&[])).await,
        Err(CallError::Failed)
    ));
    assert!(matches!(
        call(
            &http,
            get("/slow").timeout(Duration::from_millis(200)),
            INFO
        )
        .await,
        Err(CallError::Timeout)
    ));
    let query = call(&http, located(get("/query"), Some("/a b")), INFO)
        .await
        .unwrap();
    assert_eq!(query["q"], "location%5Bdirectory%5D=%2Fa+b");
    let none = call(&http, located(get("/query"), None), INFO)
        .await
        .unwrap();
    assert!(none["q"].is_null());
    task.abort();
}

#[test]
fn segments_are_encoded_like_encode_uri_component() {
    assert_eq!(segment("ses_1-a.b~c"), "ses_1-a.b~c");
    assert_eq!(segment("a/b c?d#é"), "a%2Fb%20c%3Fd%23%C3%A9");
    assert_eq!(segment("!*'()"), "!*'()");
}
