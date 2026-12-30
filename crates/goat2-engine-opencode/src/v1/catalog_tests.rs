use super::*;
use serde_json::json;

#[tokio::test]
async fn failed_skills_are_empty_for_machine_and_error_for_folder() {
    use axum::{Router, http::StatusCode, routing::get};
    let app = Router::new()
        .route("/skill", get(|| async { StatusCode::SERVICE_UNAVAILABLE }))
        .route("/command", get(|| async { axum::Json(json!([])) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = Http::new(&url, None).unwrap();
    assert!(
        matches!(read(&http, None).await, ProbeCatalogUpdate::Listed(catalog) if catalog.skills.is_empty() && catalog.slash_commands.len() == 1)
    );
    assert!(matches!(
        read(&http, Some(Path::new("/workspace"))).await,
        ProbeCatalogUpdate::Failed(_)
    ));
}
