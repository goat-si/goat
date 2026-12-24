use super::*;
use axum::{
    Json, Router,
    routing::{delete, get, post},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn generation_denies_tools_returns_json_and_deletes_session() {
    let deleted = Arc::new(AtomicUsize::new(0));
    let marker = deleted.clone();
    let app = Router::new()
        .route(
            "/global/health",
            get(|| async { Json(json!({"healthy":true,"version":"1.2.3"})) }),
        )
        .route(
            "/session",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["permission"][0]["action"], "deny");
                Json(json!({"id":"s1"}))
            }),
        )
        .route(
            "/session/s1/message",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["model"]["providerID"], "example");
                assert_eq!(body["tools"]["*"], false);
                assert_eq!(body["variant"], "high");
                Json(json!({"parts":[{"type":"text","text":"Here: {\"ok\":true}"}]}))
            }),
        )
        .route(
            "/session/s1",
            delete(move || {
                let marker = marker.clone();
                async move {
                    marker.fetch_add(1, Ordering::SeqCst);
                    Json(json!(true))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let params = TextParams {
        model: "example/model".into(),
        reasoning_effort: Some("high".into()),
        prompt: "test".into(),
        timeout: Duration::from_secs(10),
        launch: None,
        instance_id: "opencode".into(),
        external: Some(crate::seam::ExternalServer {
            url,
            password: String::new(),
        }),
    };
    assert_eq!(generate(params).await.unwrap(), json!({"ok":true}));
    assert_eq!(deleted.load(Ordering::SeqCst), 1);
}

#[test]
fn reply_rejects_tool_calls_and_invalid_json() {
    assert!(decode_reply(json!({"parts":[{"type":"tool"}]})).is_err());
    assert!(decode_reply(json!({"parts":[{"type":"text","text":"not json"}]})).is_err());
    let error = decode_reply(
        json!({"info":{"error":{"name":"ProviderAuthError","data":{"message":"secret"}}}}),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        EngineError::Refused {
            reason: RefusalReason::Auth,
            ..
        }
    ));
    assert!(!error.to_string().contains("secret"));
}

#[tokio::test]
async fn timeout_aborts_and_deletes_remote_session() {
    let finished = Arc::new(tokio::sync::Notify::new());
    let done = finished.clone();
    let app = Router::new()
        .route(
            "/global/health",
            get(|| async { Json(json!({"healthy":true,"version":"1.2.3"})) }),
        )
        .route("/session", post(|| async { Json(json!({"id":"s1"})) }))
        .route(
            "/session/s1/message",
            post(|| async { std::future::pending::<Json<Value>>().await }),
        )
        .route("/session/s1/abort", post(|| async { Json(json!(true)) }))
        .route(
            "/session/s1",
            delete(move || {
                let done = done.clone();
                async move {
                    done.notify_one();
                    Json(json!(true))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let params = TextParams {
        model: "example/model".into(),
        reasoning_effort: None,
        prompt: "test".into(),
        timeout: Duration::from_millis(100),
        launch: None,
        instance_id: "opencode".into(),
        external: Some(crate::seam::ExternalServer {
            url,
            password: String::new(),
        }),
    };
    assert!(
        generate(params)
            .await
            .unwrap_err()
            .to_string()
            .contains("timed out")
    );
    tokio::time::timeout(Duration::from_secs(5), finished.notified())
        .await
        .unwrap();
}

/// A server whose first `failures` answers end with a schema failure, and its counts of answers and
/// removed sessions.
async fn schema_server(
    failures: usize,
    reply: Value,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (asked, removed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (answers, deletes) = (asked.clone(), removed.clone());
    let app = Router::new()
        .route(
            "/global/health",
            get(|| async { Json(json!({"healthy":true,"version":"1.2.3"})) }),
        )
        .route("/session", post(|| async { Json(json!({"id":"s1"})) }))
        .route(
            "/session/s1/message",
            post(move || {
                let (answers, reply) = (answers.clone(), reply.clone());
                async move {
                    if answers.fetch_add(1, Ordering::SeqCst) < failures {
                        Json(reply)
                    } else {
                        Json(json!({"parts":[{"type":"text","text":"{\"ok\":true}"}]}))
                    }
                }
            }),
        )
        .route("/session/s1/abort", post(|| async { Json(json!(true)) }))
        .route(
            "/session/s1",
            delete(move || {
                let deletes = deletes.clone();
                async move {
                    deletes.fetch_add(1, Ordering::SeqCst);
                    Json(json!(true))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, asked, removed)
}

#[tokio::test]
async fn a_schema_failure_is_tried_again_at_most_three_times() {
    let as_error = json!({"info":{"error":{"name":"APIError","data":{"message":"SECRET (schema_enforcement_failed)"}}}});
    let as_step = json!({"parts":[{"type":"text","text":"{\"half\":"},{"type":"step-finish","reason":"schema_enforcement_failed"}]});
    for (failures, reply, runs) in [(2, as_error.clone(), 3), (9, as_error, 4), (9, as_step, 4)] {
        let (url, asked, removed) = schema_server(failures, reply).await;
        let result = generate(TextParams {
            model: "example/model".into(),
            reasoning_effort: None,
            prompt: "test".into(),
            timeout: Duration::from_secs(30),
            launch: None,
            instance_id: "opencode".into(),
            external: Some(crate::seam::ExternalServer {
                url,
                password: String::new(),
            }),
        })
        .await;
        if runs < 4 {
            assert_eq!(result.unwrap(), json!({"ok":true}));
        } else {
            let error = result.unwrap_err();
            assert!(
                matches!(error, EngineError::SchemaEnforcement { .. }),
                "{error:?}"
            );
            assert!(!error.to_string().contains("SECRET"));
        }
        assert_eq!(asked.load(Ordering::SeqCst), runs);
        assert_eq!(
            removed.load(Ordering::SeqCst),
            runs,
            "every attempt removes its session"
        );
    }
}
