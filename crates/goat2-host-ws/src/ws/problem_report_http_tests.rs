use std::collections::HashSet;
use std::sync::Arc;

use axum::http::StatusCode;
use goat2_contracts::{ThreadCard, ThreadId, TurnItem};
use serde_json::json;
use tokio::sync::broadcast;

use crate::api::{
    BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
};
use crate::ws::router;

struct ProblemReportTestHost;

#[tokio::test]
async fn help_docs_negotiates_compression_and_conditional_requests() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(Arc::new(ProblemReportTestHost)))
            .await
            .unwrap();
    });
    let url = format!("http://127.0.0.1:{}/help/docs", addr.port());
    let client = reqwest::Client::new();
    let response = client
        .get(&url)
        .bearer_auth("test-ui-secret-token")
        .header("accept-encoding", "zstd")
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers().get("content-encoding").unwrap(), "zstd");
    let tag = response.headers().get("etag").unwrap().clone();
    let compressed = response.bytes().await.unwrap();
    let decoded = zstd::decode_all(compressed.as_ref()).unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&decoded).is_ok());
    let response = client
        .get(&url)
        .bearer_auth("test-ui-secret-token")
        .header("if-none-match", tag)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(response.bytes().await.unwrap().is_empty());
    server.abort();
}

#[async_trait::async_trait]
impl WsHost for ProblemReportTestHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }

    fn ui_token(&self) -> String {
        "test-ui-secret-token".into()
    }

    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        unreachable!("not called in problem report http tests")
    }

    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }

    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        broadcast::channel(1).1
    }

    fn watch_thread(
        &self,
        _thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        (broadcast::channel(1).1, Vec::new())
    }

    fn live_streams(&self, _thread_id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }

    fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<TurnItem>> {
        Vec::new()
    }

    fn item_is_running(&self, _thread_id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
        false
    }

    async fn command(&self, _command: Command) -> CommandReply {
        unreachable!("not used")
    }

    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        card
    }

    async fn build_problem_report(
        &self,
        request: crate::diagnostics::ProblemReportRequest,
    ) -> Option<crate::diagnostics::ProblemReportBundle> {
        Some(crate::diagnostics::build_problem_report(
            crate::diagnostics::ProblemReportInput {
                request,
                diagnostics: Some(json!({
                    "serverVersion": "0.1.0-test",
                    "api_token": "should-never-leak-123"
                })),
                thread_outline: None,
                transcript_turns: Vec::new(),
                private_literals: crate::diagnostics::PrivateLiterals {
                    paths: vec!["/Users/alice".into()],
                    identifiers: vec!["alices-macbook.local".into()],
                },
            },
        ))
    }
}

#[tokio::test]
async fn problem_report_and_help_docs_enforce_bearer_auth_validation_and_redaction() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(Arc::new(ProblemReportTestHost));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://127.0.0.1:{}", addr.port());
    let client = reqwest::Client::new();

    // 1. Missing Authorization header -> 401.
    let res = client
        .post(format!("{base}/diagnostics/problem-report"))
        .json(&json!({ "category": "broken", "summary": "help" }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. ?token= query param without Bearer header -> 401.
    let res = client
        .post(format!(
            "{base}/diagnostics/problem-report?token=test-ui-secret-token"
        ))
        .json(&json!({ "category": "broken", "summary": "help" }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 3. Unknown client-supplied transcript field -> rejected (422).
    let res = client
        .post(format!("{base}/diagnostics/problem-report"))
        .bearer_auth("test-ui-secret-token")
        .json(&json!({
            "category": "broken",
            "summary": "help",
            "clientTranscript": "injected"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // 4. Oversized summary (> 8 KiB) -> rejected (400).
    let res = client
        .post(format!("{base}/diagnostics/problem-report"))
        .bearer_auth("test-ui-secret-token")
        .json(&json!({
            "category": "broken",
            "summary": "x".repeat(crate::diagnostics::MAX_SUMMARY_BYTES + 1),
            "includeDiagnostics": false,
            "includeThreadOutline": false,
            "includeRedactedTranscript": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 5. Valid authorized POST returns 200 with scrubbed bundle.
    let res = client
        .post(format!("{base}/diagnostics/problem-report"))
        .bearer_auth("test-ui-secret-token")
        .json(&json!({
            "category": "broken",
            "summary": "Failed at /Users/alice on alices-macbook.local",
            "includeDiagnostics": true,
            "includeThreadOutline": false,
            "includeRedactedTranscript": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let text = res.text().await.unwrap();
    assert!(!text.contains("should-never-leak-123"));
    assert!(!text.contains("/Users/alice"));
    assert!(!text.contains("alices-macbook.local"));
    assert!(text.contains("\"schemaVersion\":1"));

    // 6. GET /help/docs rejects unauthenticated requests and serves all 4 bundled guides.
    let unauth = client
        .get(format!("{base}/help/docs"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let ok_docs = client
        .get(format!("{base}/help/docs"))
        .bearer_auth("test-ui-secret-token")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_docs.status(), StatusCode::OK);
    let docs_json: serde_json::Value = ok_docs.json().await.unwrap();
    let paths: Vec<&str> = docs_json["docs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert!(paths.contains(&"bundled/connecting-computers.md"));
    assert!(paths.contains(&"bundled/bots-and-threads.md"));
    assert!(paths.contains(&"bundled/global-instructions.md"));
    assert!(paths.contains(&"bundled/reporting-problems.md"));

    server.abort();
}

#[tokio::test]
async fn problem_report_zip_is_the_redacted_bundle_as_an_attachment() {
    use std::io::Read as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let guard = crate::http_guard::HttpGuard::new(crate::http_guard::HttpGuardConfig::for_server(
        Some(addr.port()),
    ));
    let app = crate::problem_report_zip_http::router(
        Arc::new(ProblemReportTestHost),
        "test-ui-secret-token".into(),
        guard.clone(),
    )
    .layer(axum::middleware::from_fn_with_state(
        guard,
        crate::http_guard::middleware,
    ));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let url = format!(
        "http://127.0.0.1:{}/diagnostics/problem-report.zip",
        addr.port()
    );
    let client = reqwest::Client::new();
    let request = json!({
        "category": "other",
        "summary": "Exported at /Users/alice on alices-macbook.local",
        "includeDiagnostics": true,
        "includeThreadOutline": false,
        "includeRedactedTranscript": false
    });

    let res = client.post(&url).json(&request).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // The packaged renderer (goat2://app) calls cross-origin: the preflight and every answer carry
    // its origin; another origin is refused.
    let renderer = "goat2://app";
    let preflight = client
        .request(reqwest::Method::OPTIONS, &url)
        .header("origin", renderer)
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "authorization, content-type",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(preflight.headers()["access-control-allow-origin"], renderer);
    let refused = client
        .post(&url)
        .header("origin", renderer)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(refused.headers()["access-control-allow-origin"], renderer);
    let stranger = client
        .request(reqwest::Method::OPTIONS, &url)
        .header("origin", "https://evil.example")
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(stranger.status(), StatusCode::FORBIDDEN);
    let malformed = client
        .post(&url)
        .header("origin", renderer)
        .bearer_auth("test-ui-secret-token")
        .json(&json!({ "category": "other", "summary": "x", "clientTranscript": "injected" }))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(malformed.headers()["access-control-allow-origin"], renderer);

    let res = client
        .post(&url)
        .bearer_auth("test-ui-secret-token")
        .json(&json!({ "category": "other", "summary": "x".repeat(crate::diagnostics::MAX_SUMMARY_BYTES + 1) }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    let res = client
        .post(&url)
        .header("origin", renderer)
        .bearer_auth("test-ui-secret-token")
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["access-control-allow-origin"], renderer);
    assert_eq!(
        res.headers()["access-control-expose-headers"],
        "content-disposition"
    );
    assert_eq!(res.headers()["content-type"], "application/zip");
    assert_eq!(res.headers()["cache-control"], "no-store");
    let disposition = res.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        disposition.starts_with("attachment; filename=\"goat-diagnostics-")
            && disposition.ends_with(".zip\""),
        "{disposition}"
    );
    let bytes = res.bytes().await.unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        for leaked in [
            "should-never-leak-123",
            "/Users/alice",
            "alices-macbook.local",
        ] {
            assert!(!text.contains(leaked), "{leaked} in {:?}", file.name());
        }
        names.push(file.name().unwrap().into_owned());
    }
    assert_eq!(names, ["README.md", "report.json", "diagnostics.json"]);
    server.abort();
}
