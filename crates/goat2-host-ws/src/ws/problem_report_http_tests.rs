use std::collections::HashSet;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use goat2_contracts::{ThreadCard, ThreadId, TurnItem};
use serde_json::json;
use tokio::sync::broadcast;

use crate::api::{
    BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
};
use crate::http_guard::{HttpGuard, HttpGuardConfig};
use crate::ws::router;

const TOKEN: &str = "test-ui-secret-token";
const PORT: u16 = 3873;
const REPORT: &str = "/diagnostics/problem-report";
const DOCS: &str = "/help/docs";
/// The packaged renderer.
const RENDERER: &str = "goat2://app";
const STRANGER: &str = "https://evil.example";

/// `builds` is false for a host that has no report to give.
struct ProblemReportTestHost {
    builds: bool,
}

/// The UI routes of the host as goat2-host's server merges them, without its guard middleware.
fn ui_routes(builds: bool, guard: HttpGuard) -> axum::Router {
    let host: Arc<dyn WsHost> = Arc::new(ProblemReportTestHost { builds });
    let dir = tempfile::tempdir().unwrap();
    let settings = Arc::new(goat2_host_kit::settings::SettingsStore::open(dir.path()));
    router(host.clone()).merge(crate::auth_routing_router(
        (host, settings),
        (dir.path().to_path_buf(), TOKEN.into(), guard),
    ))
}

fn guard(port: u16) -> HttpGuard {
    HttpGuard::new(HttpGuardConfig::base(Some(port), true))
}

/// [ui_routes] behind the guard middleware, as the host serves them.
fn guarded_ui(builds: bool, port: u16) -> axum::Router {
    ui_routes(builds, guard(port)).layer(axum::middleware::from_fn_with_state(
        guard(port),
        crate::http_guard::middleware,
    ))
}

async fn answer(app: &axum::Router, request: Request<Body>) -> Response {
    use tower_service::Service as _;
    app.clone().call(request).await.unwrap()
}

fn request(method: Method, path: &str, origin: Option<&str>) -> axum::http::request::Builder {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"));
    if let Some(origin) = origin {
        request = request
            .header(header::ORIGIN, origin)
            .header("sec-fetch-site", "cross-site");
    }
    request
}

fn allowed_origin(response: &Response) -> Option<&str> {
    response
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .map(|value| value.to_str().unwrap())
}

fn vary(response: &Response) -> Vec<String> {
    response
        .headers()
        .get_all(header::VARY)
        .iter()
        .flat_map(|value| value.to_str().unwrap().split(','))
        .map(|value| value.trim().to_ascii_lowercase())
        .collect()
}

#[tokio::test]
async fn problem_report_and_help_docs_preflights_admit_only_allowed_origins() {
    let guarded = guarded_ui(true, PORT);
    let routes_alone = ui_routes(true, guard(PORT));
    for (path, method, methods) in [
        (REPORT, "POST", "POST, OPTIONS"),
        (DOCS, "GET", "GET, OPTIONS"),
    ] {
        let preflight = |origin| {
            request(Method::OPTIONS, path, Some(origin))
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, method)
                .header(
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    "authorization, content-type",
                )
                .body(Body::empty())
                .unwrap()
        };
        for origin in [
            RENDERER,
            "goat2-dev://app",
            "goat2-nightly://app",
            "http://localhost:5733",
        ] {
            let res = answer(&guarded, preflight(origin)).await;
            assert_eq!(res.status(), StatusCode::NO_CONTENT, "{path} {origin}");
            assert_eq!(allowed_origin(&res), Some(origin), "{path}");
            assert_eq!(vary(&res), ["origin"], "{path} {origin}");
            let headers = res.headers();
            assert_eq!(headers["access-control-allow-methods"], methods, "{path}");
            assert_eq!(
                headers["access-control-allow-headers"], "authorization, content-type",
                "{path}"
            );
        }
        // The middleware refuses another origin, and so does the route on its own.
        for app in [&guarded, &routes_alone] {
            for origin in [STRANGER, "null", "goat2://app.evil.example"] {
                let res = answer(app, preflight(origin)).await;
                assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path} {origin}");
                assert_eq!(allowed_origin(&res), None, "{path} {origin}");
            }
        }
    }
}

/// The renderer can read a refusal only when it carries the allowed origin, so every answer does.
#[tokio::test]
async fn every_problem_report_answer_is_no_store_and_readable_by_the_renderer_only() {
    let limit = crate::diagnostics::MAX_PROBLEM_REPORT_BODY_BYTES;
    let valid = json!({ "category": "broken", "summary": "help" }).to_string();
    let unknown_field =
        json!({ "category": "broken", "summary": "help", "clientTranscript": "x" }).to_string();
    let long_summary = json!({
        "category": "broken",
        "summary": "x".repeat(crate::diagnostics::MAX_SUMMARY_BYTES + 1),
    })
    .to_string();
    let oversized = "x".repeat(limit + 1);
    let token = Some(TOKEN);
    // (what, the host has a report, bearer, body, the body's length is declared, status)
    let cases = [
        ("report", true, token, &valid, true, 200),
        ("no token", true, None, &valid, true, 401),
        ("wrong token", true, Some("nope"), &valid, true, 401),
        ("no token, bad body", true, None, &oversized, true, 401),
        ("unknown field", true, token, &unknown_field, true, 422),
        ("not JSON", true, token, &"{oops".to_owned(), true, 422),
        ("long summary", true, token, &long_summary, true, 400),
        ("oversized", true, token, &oversized, true, 413),
        ("oversized stream", true, token, &oversized, false, 413),
        ("no report", false, token, &valid, true, 503),
    ];
    for (what, builds, bearer, body, declared, status) in cases {
        let post = |origin| {
            let mut post = request(Method::POST, REPORT, origin)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(bearer) = bearer {
                post = post.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
            }
            if declared {
                return post
                    .header(header::CONTENT_LENGTH, body.len())
                    .body(Body::from(body.clone()))
                    .unwrap();
            }
            let chunks: Vec<_> = body
                .as_bytes()
                .chunks(4096)
                .map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec()))
                .collect();
            post.body(Body::from_stream(futures_util::stream::iter(chunks)))
                .unwrap()
        };
        let guarded = guarded_ui(builds, PORT);
        for origin in [Some(RENDERER), Some("http://localhost:5733"), None] {
            let res = answer(&guarded, post(origin)).await;
            assert_eq!(res.status().as_u16(), status, "{what} {origin:?}");
            assert_eq!(allowed_origin(&res), origin, "{what}");
            assert_eq!(vary(&res).contains(&"origin".into()), origin.is_some());
            assert_eq!(res.headers()["cache-control"], "no-store", "{what}");
        }

        let refused = answer(&guarded, post(Some(STRANGER))).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{what}");
        assert_eq!(allowed_origin(&refused), None, "{what}");
        assert_eq!(refused.headers()["cache-control"], "no-store", "{what}");
        // Without the middleware the route still never names a stranger's origin.
        let alone = answer(&ui_routes(builds, guard(PORT)), post(Some(STRANGER))).await;
        assert_eq!(allowed_origin(&alone), None, "{what}");
        assert_eq!(alone.headers()["cache-control"], "no-store", "{what}");
    }
}

#[tokio::test]
async fn an_unauthorized_problem_report_is_refused_before_its_body_is_read() {
    let unread = futures_util::stream::poll_fn(
        |_| -> std::task::Poll<Option<Result<Vec<u8>, std::io::Error>>> {
            panic!("the body was read")
        },
    );
    let post = request(Method::POST, REPORT, Some(RENDERER))
        .body(Body::from_stream(unread))
        .unwrap();
    let res = answer(&guarded_ui(true, PORT), post).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(allowed_origin(&res), Some(RENDERER));
}

#[tokio::test]
async fn help_docs_answers_are_readable_by_the_renderer_only() {
    let guarded = guarded_ui(true, PORT);
    let get = |origin, bearer: &str, tag: Option<&header::HeaderValue>| {
        let mut get = request(Method::GET, DOCS, origin)
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        if let Some(tag) = tag {
            get = get.header(header::IF_NONE_MATCH, tag);
        }
        get.body(Body::empty()).unwrap()
    };
    let docs = answer(&guarded, get(Some(RENDERER), TOKEN, None)).await;
    assert_eq!(docs.status(), StatusCode::OK);
    assert_eq!(allowed_origin(&docs), Some(RENDERER));
    assert_eq!(vary(&docs), ["origin", "accept-encoding"]);
    let tag = &docs.headers()[header::ETAG];
    let unchanged = answer(&guarded, get(Some(RENDERER), TOKEN, Some(tag))).await;
    assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(allowed_origin(&unchanged), Some(RENDERER));
    let unauthorized = answer(&guarded, get(Some(RENDERER), "nope", None)).await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(allowed_origin(&unauthorized), Some(RENDERER));

    let local = answer(&guarded, get(None, TOKEN, None)).await;
    assert_eq!(local.status(), StatusCode::OK);
    assert_eq!(allowed_origin(&local), None);
    assert_eq!(vary(&local), ["origin", "accept-encoding"]);
    let stranger = answer(&guarded, get(Some(STRANGER), TOKEN, None)).await;
    assert_eq!(stranger.status(), StatusCode::FORBIDDEN);
    assert_eq!(allowed_origin(&stranger), None);
    let alone = answer(
        &ui_routes(true, guard(PORT)),
        get(Some(STRANGER), TOKEN, None),
    )
    .await;
    assert_eq!(allowed_origin(&alone), None);
}

#[tokio::test]
async fn help_docs_negotiates_compression_and_conditional_requests() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, guarded_ui(true, addr.port()))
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
        self.builds.then(|| {
            crate::diagnostics::build_problem_report(crate::diagnostics::ProblemReportInput {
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
            })
        })
    }
}

#[tokio::test]
async fn problem_report_and_help_docs_enforce_bearer_auth_validation_and_redaction() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = guarded_ui(true, addr.port());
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
    let app = crate::problem_report_http::router(
        Arc::new(ProblemReportTestHost { builds: true }),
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
