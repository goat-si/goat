//! Every surface keeps its own words for a refusal, and says no-store whatever it answers.

use std::sync::Arc;

use axum::Router;
use axum::http::Request;
use goat2_host_core::core::{Host, HostOptions};
use goat2_host_core::engine::fake::{FakeEngine, FakeScript};
use goat2_host_core::stall::StallRecorder;
use goat2_host_core::store::LaneAStore;
use goat2_host_kit::settings::SettingsStore;
use goat2_host_ports::agent_approvals::AgentApprovals;
use tower_service::Service;

use super::*;

#[macro_export]
macro_rules! empty_status_feeds {
    () => {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }
        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }
    };
}

#[macro_export]
macro_rules! empty_thread_feeds {
    () => {
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<$crate::api::CardUpdate> {
            tokio::sync::broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _: &goat2_contracts::ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<$crate::api::ThreadLive>,
            Vec<$crate::api::StreamingItem>,
        ) {
            (tokio::sync::broadcast::channel(1).1, Vec::new())
        }
    };
}

#[macro_export]
macro_rules! no_running_items {
    () => {
        fn live_streams(
            &self,
            _: &goat2_contracts::ThreadId,
            _: &[u64],
        ) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(
            &self,
            _: &goat2_contracts::ThreadId,
        ) -> Vec<std::sync::Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _: &goat2_contracts::ThreadId,
            _: &std::sync::Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
    };
}

const PORT: u16 = 4123;
const HERE: &str = "http://127.0.0.1:4123";
const ELSEWHERE: &str = "https://evil.example";

const HOST_TOKEN: &str = "Missing or invalid host UI bearer token.";
const AUTH_TOKEN: &str = "Invalid or missing authorization token.";

fn nested(message: &str) -> Value {
    json!({ "error": { "code": "unauthorized", "message": message } })
}

fn flat(message: &str) -> Value {
    json!({ "code": "unauthorized", "message": message })
}

/// One route of each surface with the body of its 401, and whether it reads a body that can be too large.
fn surfaces() -> Vec<(&'static str, &'static str, Value, bool)> {
    let empty = Value::Null;
    vec![
        (
            "POST",
            "/api/providers/aside/folder-grants/revoke",
            nested(HOST_TOKEN),
            true,
        ),
        (
            "POST",
            "/api/bots/avatars/from-media",
            nested(AUTH_TOKEN),
            true,
        ),
        (
            "POST",
            "/api/browser/chrome-bridge/install",
            nested(AUTH_TOKEN),
            true,
        ),
        (
            "POST",
            "/api/media-gen/generate-image",
            nested(AUTH_TOKEN),
            true,
        ),
        (
            "GET",
            "/api/appearance/themes/open-vsx/search",
            nested(AUTH_TOKEN),
            false,
        ),
        ("POST", "/api/connectors/install", flat(HOST_TOKEN), true),
        (
            "POST",
            "/api/connectors/google-disconnect-purge",
            flat(HOST_TOKEN),
            true,
        ),
        (
            "POST",
            "/api/fleet/remote-mcp/settings",
            flat(HOST_TOKEN),
            true,
        ),
        ("POST", "/api/mcp/oauth/login", flat(HOST_TOKEN), true),
        ("GET", "/api/control/approvals", flat("unauthorized"), false),
        ("POST", "/api/fleet/routing-settings", empty.clone(), true),
        ("POST", "/diagnostics/problem-report", empty.clone(), true),
        (
            "POST",
            "/diagnostics/support-share.zip",
            empty.clone(),
            true,
        ),
        (
            "GET",
            "/api/threads/t/computer-use/final-frame",
            empty.clone(),
            false,
        ),
        ("GET", "/help/docs", empty, false),
    ]
}

/// Behind the checks under test, so nothing here is ever called.
struct Unreached;

#[async_trait::async_trait]
impl AgentApprovals for Unreached {
    async fn control_approvals(
        &self,
    ) -> Result<goat2_contracts::ControlApprovalsSnapshot, crate::api::SurfaceError> {
        unreachable!()
    }
    async fn revoke_control_lease(&self, _: String) -> Result<(), crate::api::SurfaceError> {
        unreachable!()
    }
    async fn undo_control_run(&self, _: String) -> Result<(), crate::api::SurfaceError> {
        unreachable!()
    }
}

/// The local UI's routes of a scratch host, with the two surfaces its server mounts beside them.
fn local_ui(dir: &std::path::Path) -> Router {
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "tok".into(), "/tmp".into()),
        Arc::new(LaneAStore::open(dir).unwrap().0),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    let settings = Arc::new(SettingsStore::open(dir));
    let (token, guard) = ("tok".to_owned(), HttpGuard::for_server(PORT));
    crate::auth_routing_router(
        (Arc::new(host), settings),
        (dir.to_path_buf(), token.clone(), guard.clone()),
    )
    .merge(crate::agent_approvals_http::router(
        Arc::new(Unreached),
        token.clone(),
        guard.clone(),
    ))
    .merge(crate::stage_http::router(None, token, guard))
}

async fn call(app: &Router, method: &str, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    app.clone()
        .call(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn body(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    }
}

fn origin(response: &Response) -> Option<&str> {
    let origin = response.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    origin.map(|origin| origin.to_str().unwrap())
}

#[track_caller]
fn assert_no_store(response: &Response, at: &str) {
    let cache = response.headers().get(header::CACHE_CONTROL);
    assert_eq!(cache.map(|v| v.as_bytes()), Some(&b"no-store"[..]), "{at}");
}

#[tokio::test]
async fn every_surface_refuses_in_its_own_words_and_never_lets_a_refusal_be_stored() {
    let dir = tempfile::tempdir().unwrap();
    let app = local_ui(dir.path());
    for (method, path, unauthorized, reads_body) in surfaces() {
        for token in [None, Some("Bearer nope"), Some("bearer tok"), Some("tok")] {
            let mut headers = vec![("origin", HERE)];
            headers.extend(token.map(|token| ("authorization", token)));
            let refused = call(&app, method, path, &headers).await;
            assert_eq!(
                refused.status(),
                StatusCode::UNAUTHORIZED,
                "{path} {token:?}"
            );
            assert_no_store(&refused, path);
            assert_eq!(origin(&refused), Some(HERE), "{path}");
            assert_eq!(body(refused).await, unauthorized, "{path}");
        }
        let refused = call(&app, method, path, &[("origin", ELSEWHERE)]).await;
        assert_eq!(origin(&refused), None, "{path}");

        let allowed = call(&app, "OPTIONS", path, &[("origin", HERE)]).await;
        assert_eq!(allowed.status(), StatusCode::NO_CONTENT, "{path}");
        assert_eq!(origin(&allowed), Some(HERE), "{path}");
        assert_no_store(&allowed, path);
        let refused = call(&app, "OPTIONS", path, &[("origin", ELSEWHERE)]).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{path}");
        assert_eq!(origin(&refused), None, "{path}");
        assert_no_store(&refused, path);

        if reads_body {
            let too_large = [
                ("origin", HERE),
                ("authorization", "Bearer tok"),
                ("content-length", "99999999"),
            ];
            let refused = call(&app, method, path, &too_large).await;
            assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE, "{path}");
            assert_eq!(origin(&refused), Some(HERE), "{path}");
            assert_no_store(&refused, path);
        }
    }
}

struct Surface {
    token: Option<&'static str>,
    guard: Option<HttpGuard>,
}

impl HttpSurfaceGuard for Surface {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Flat;
    fn http_guard(&self) -> Option<&HttpGuard> {
        self.guard.as_ref()
    }
    fn ui_token(&self) -> Option<&str> {
        self.token
    }
}

const GATED_BEFORE: Surface = Surface {
    token: None,
    guard: None,
};

#[test]
fn a_guard_without_a_token_lets_nobody_in() {
    let mut headers = HeaderMap::new();
    let guard = || Some(HttpGuard::for_server(PORT));
    let forgotten = Surface {
        token: None,
        guard: guard(),
    };
    let local = Surface {
        token: Some("tok"),
        guard: guard(),
    };
    assert!(is_authorized(&GATED_BEFORE, &headers));
    assert!(!is_authorized(&forgotten, &headers));
    assert!(!is_authorized(&local, &headers));
    headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
    assert!(is_authorized(&local, &headers));
    let refused = check_bearer_auth(&forgotten, &headers).unwrap_err();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn a_surface_without_a_guard_never_names_an_origin() {
    let mut headers = HeaderMap::new();
    headers.insert(header::ORIGIN, HERE.parse().unwrap());
    let answers = [
        preflight(&GATED_BEFORE, &headers, "GET, OPTIONS", "authorization"),
        ok_json(&GATED_BEFORE, &headers, json!({})),
    ];
    for answer in answers {
        assert_eq!(origin(&answer), None);
        assert!(
            !answer
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_METHODS)
        );
        assert_no_store(&answer, "no guard");
    }
}

/// What a surface makes of a peer's answer: the status, and the code when it is this machine's own error.
async fn passed_on(policy: PeerPolicy<'_>, peer: (u16, Option<&str>, &str)) -> (u16, String) {
    let (status, content_type, sent) = peer;
    let resp = PeerHttpResponse {
        status: StatusCode::from_u16(status).unwrap(),
        content_type: content_type.map(str::to_owned),
        body: sent.as_bytes().to_vec(),
    };
    let answer = finish_peer_json(&GATED_BEFORE, &HeaderMap::new(), resp, &policy);
    assert_no_store(&answer, sent);
    let status = answer.status().as_u16();
    let bytes = axum::body::to_bytes(answer.into_body(), 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let own = serde_json::from_str::<Value>(&text).ok();
    let own = own.and_then(|v| v["code"].as_str().map(str::to_owned));
    (status, own.unwrap_or(text))
}

#[tokio::test]
async fn each_policy_reads_a_peers_answer_its_own_way() {
    const JSON: Option<&str> = Some("Application/JSON; charset=utf-8");
    const CODED: &str = r#"{"error":{"code":"not_found"}}"#;
    let json = PeerPolicy::pass_json("old");
    let strict = PeerPolicy {
        forbidden: Some("no"),
        outdated: Outdated::MissingRoute,
        outdated_message: "old",
        body: PeerBody::Json("bad"),
    };
    let raw = PeerPolicy {
        outdated: Outdated::MissingRouteWithoutCode,
        body: PeerBody::AsSent,
        ..strict
    };
    let cases = [
        // A peer's 403: passed on, or this machine's own words.
        (
            (403, JSON, "{}"),
            [
                (403, "{}"),
                (403, "remote_forbidden"),
                (403, "remote_forbidden"),
            ],
        ),
        // A handler's 404 and a router's 404.
        (
            (404, JSON, CODED),
            [(404, CODED), (501, "remote_outdated"), (404, CODED)],
        ),
        ((404, None, ""), [(501, "remote_outdated"); 3]),
        (
            (405, None, ""),
            [
                (502, "remote_error"),
                (501, "remote_outdated"),
                (501, "remote_outdated"),
            ],
        ),
        // A body that is not JSON.
        (
            (200, Some("text/html"), "<p>"),
            [(502, "remote_error"), (502, "remote_error"), (200, "<p>")],
        ),
        ((200, None, "[1]"), [(200, "[1]"); 3]),
        // A content type that cannot be sent on.
        (
            (200, Some("a\nb"), "[1]"),
            [(200, "[1]"), (200, "[1]"), (502, "remote_error")],
        ),
    ];
    for (peer, expected) in cases {
        for (policy, (status, text)) in [json, strict, raw].into_iter().zip(expected) {
            let answer = passed_on(policy, peer).await;
            assert_eq!(answer, (status, text.to_owned()), "{peer:?} {policy:?}");
        }
    }
}
