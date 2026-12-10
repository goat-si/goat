use super::*;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use serde_json::json;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn external_health_uses_target_password_and_encoded_directory() {
    let url = serve(Router::new().route(
        "/global/health",
        get(|headers: HeaderMap| async move {
            assert_eq!(
                headers["authorization"],
                crate::runtime::http::basic_auth_header("pw")
            );
            assert_eq!(
                headers["x-opencode-directory"],
                "%2Ftmp%2Fa%20b%2F%ED%95%9C"
            );
            Json(json!({"healthy":true,"version":"1.15.13"}))
        }),
    ))
    .await;
    let server = open(
        "/tmp/a b/한".into(),
        None,
        Some(ExternalServer {
            url,
            password: "pw".into(),
        }),
        &[],
        MemoryLimit::None,
    )
    .await
    .unwrap();
    assert_eq!(server.version, "1.15.13");
    assert!(server.server.is_external());
    server.server.close().await;
}

#[tokio::test]
async fn health_rejects_authentication_and_wrong_generation() {
    let denied =
        serve(Router::new().route("/global/health", get(|| async { StatusCode::UNAUTHORIZED })))
            .await;
    let error = open(
        PathBuf::from("/tmp"),
        None,
        Some(ExternalServer {
            url: denied,
            password: String::new(),
        }),
        &[],
        MemoryLimit::None,
    )
    .await
    .err()
    .unwrap();
    assert!(
        error
            .to_string()
            .contains("OpenCode server rejected authentication")
    );
    let wrong = serve(Router::new().route(
        "/global/health",
        get(|| async { Json(json!({"healthy":true,"version":"2.0.0"})) }),
    ))
    .await;
    let error = open(
        PathBuf::from("/tmp"),
        None,
        Some(ExternalServer {
            url: wrong,
            password: String::new(),
        }),
        &[],
        MemoryLimit::None,
    )
    .await
    .err()
    .unwrap();
    assert!(
        error
            .to_string()
            .contains("OpenCode 1.x server version could not be verified")
    );
}
