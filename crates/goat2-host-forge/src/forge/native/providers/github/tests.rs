//! Foundation tests: replay through the transport, API origins, pinning and the request policy.

use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::json;

use super::api::{ApiUrls, bind, normalize_destination, verify_pr_url};
use super::policy::{
    Answer, AnswerTag, LimitKind, Policy, RequestKey, Resource, rest_route_template,
};
use super::testkit::{self, FIXED_NOW, TOKEN};
use crate::forge::ForgeError;
use crate::secrets::SecretValue;

#[tokio::test]
async fn routing_identity_replays_every_helper_recording() {
    for fixture in testkit::fixtures("identity") {
        testkit::replay(&fixture).await;
    }
}

#[tokio::test]
async fn a_rate_limit_pauses_the_credential_without_sending_again() {
    let fixture =
        crate::forge::native::replay::ContractFixture::load("github/identity/rate-limited.json");
    let server =
        crate::forge::native::replay::ReplayServer::start(fixture.exchanges.clone(), TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let identity = testkit::identity("github.com", "octocat");
    let token = SecretValue::new(TOKEN);
    let params =
        json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web", "number": 7});
    for _ in 0..2 {
        let cx = backend
            .test_context(&identity, &token, "github.com")
            .unwrap();
        let error = super::backend::GitHubBackend::call(cx, "pr.routing_identity", params.clone())
            .await
            .unwrap_err();
        // x-ratelimit-reset in the recording: 1796950800 s.
        assert_eq!(
            error,
            ForgeError::RateLimited {
                retry_at: Some(1_796_950_800_000)
            }
        );
    }
    server.finish().unwrap();
    assert_eq!(
        server.received().len(),
        1,
        "the paused second call must not reach GitHub"
    );
    let report = crate::forge::ScopedForgeBackend::quota_report(&backend);
    assert_eq!(report.len(), 1);
    assert_eq!(
        report[0].pauses,
        vec![
            ("primary-core", 1_796_950_800_000),
            ("reserve-core", 1_796_950_800_000)
        ]
    );
    assert_eq!(report[0].refusals.len(), 1);
    assert_eq!(report[0].refusals[0].kind, "primary");
}

#[test]
fn api_origins_cover_github_dotcom_ghe_com_and_enterprise_server() {
    let dotcom = ApiUrls::for_host("GitHub.com");
    assert_eq!(
        (
            dotcom.origin.as_str(),
            dotcom.rest_path("repos/a/b"),
            dotcom.graphql_path
        ),
        ("https://api.github.com", "/repos/a/b".into(), "/graphql")
    );
    let cloud = ApiUrls::for_host("acme.ghe.com");
    assert_eq!(
        (
            cloud.origin.as_str(),
            cloud.rest_path("/user"),
            cloud.graphql_path
        ),
        ("https://api.acme.ghe.com", "/user".into(), "/graphql")
    );
    let server = ApiUrls::for_host("git.example.com:8443");
    assert_eq!(
        (
            server.origin.as_str(),
            server.rest_path("user"),
            server.graphql_path
        ),
        (
            "https://git.example.com:8443",
            "/api/v3/user".into(),
            "/api/graphql"
        )
    );
    assert_eq!(
        normalize_destination("https://GitHub.com/"),
        Some("github.com".into())
    );
    assert_eq!(normalize_destination("https://u:p@github.com"), None);
    assert_eq!(normalize_destination("github.com/acme"), None);
}

#[test]
fn bind_pins_only_a_github_https_credential_for_the_same_host() {
    let value = SecretValue::new(TOKEN);
    let identity = testkit::identity("github.com", "octocat");
    let pinned = bind(&identity, &value, "GITHUB.COM").unwrap();
    assert_eq!(pinned.host, "github.com");
    assert_eq!(pinned.fingerprint.len(), 64);
    assert!(!format!("{pinned:?}").contains(TOKEN));
    assert_eq!(
        bind(&identity, &value, "ghe.example.com").unwrap_err(),
        ForgeError::Transport
    );
    assert_eq!(
        bind(&identity, &SecretValue::new("  "), "github.com").unwrap_err(),
        ForgeError::Transport
    );
    let other = SecretValue::new("another-token-value");
    assert_ne!(
        bind(&identity, &other, "github.com").unwrap().fingerprint,
        pinned.fingerprint
    );
}

#[test]
fn pull_request_urls_must_name_the_requested_pull_request() {
    assert!(
        verify_pr_url(
            "github.com",
            "acme/web",
            7,
            "https://github.com/Acme/Web/pull/7"
        )
        .is_ok()
    );
    for url in [
        "http://github.com/acme/web/pull/7",
        "https://github.com/acme/web/pull/8",
        "https://github.com/acme/other/pull/7",
        "https://evil.example/acme/web/pull/7",
        "https://u@github.com/acme/web/pull/7",
        "https://github.com/acme/web/issues/7",
    ] {
        assert!(
            verify_pr_url("github.com", "acme/web", 7, url).is_err(),
            "{url}"
        );
    }
}

fn key(resource: Resource) -> RequestKey {
    RequestKey {
        host: "github.com".into(),
        scope: "scope".into(),
        operation: "op".into(),
        resource,
        allow_reserve: false,
        route: None,
    }
}

fn quota_headers(remaining: u64) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-resource", HeaderValue::from_static("core"));
    headers.insert("x-ratelimit-limit", HeaderValue::from_static("5000"));
    headers.insert(
        "x-ratelimit-remaining",
        HeaderValue::from_str(&remaining.to_string()).unwrap(),
    );
    headers.insert("x-ratelimit-reset", HeaderValue::from_static("1796950800"));
    headers
}

#[test]
fn the_ten_percent_reserve_holds_unless_a_call_may_use_it() {
    let policy = Policy::default();
    let leases = policy.admit(&key(Resource::Core), FIXED_NOW).unwrap();
    policy
        .settle(
            &key(Resource::Core),
            leases,
            Answer {
                tag: AnswerTag::Ok,
                status: 200,
                headers: &quota_headers(499),
                graphql_cost: None,
            },
            FIXED_NOW,
        )
        .unwrap();
    assert_eq!(
        policy
            .admit(&key(Resource::Core), FIXED_NOW)
            .unwrap_err()
            .retry_at,
        1_796_950_800_000
    );
    assert!(
        policy.admit(&key(Resource::Graphql), FIXED_NOW).is_ok(),
        "other buckets are not held"
    );
    let mut reserve = key(Resource::Core);
    reserve.allow_reserve = true;
    assert!(policy.admit(&reserve, FIXED_NOW).is_ok());
    assert!(
        policy
            .admit(&key(Resource::Core), 1_796_950_800_000)
            .is_ok(),
        "the window reset"
    );
    // GitHub Enterprise Server without rate limiting sends no quota headers: nothing is held.
    let open = Policy::default();
    let leases = open.admit(&key(Resource::Core), FIXED_NOW).unwrap();
    open.settle(
        &key(Resource::Core),
        leases,
        Answer {
            tag: AnswerTag::Ok,
            status: 200,
            headers: &HeaderMap::new(),
            graphql_cost: None,
        },
        FIXED_NOW,
    )
    .unwrap();
    assert!(open.admit(&key(Resource::Core), FIXED_NOW).is_ok());
}

#[test]
fn a_secondary_limit_pauses_the_host_with_backoff() {
    let policy = Policy::default();
    let leases = policy.admit(&key(Resource::Core), FIXED_NOW).unwrap();
    let paused = policy
        .settle(
            &key(Resource::Core),
            leases,
            Answer {
                tag: AnswerTag::RateLimited(LimitKind::Secondary),
                status: 403,
                headers: &HeaderMap::new(),
                graphql_cost: None,
            },
            FIXED_NOW,
        )
        .unwrap_err();
    // Secondary limits without retry-after wait at least 60 s.
    assert_eq!(paused.retry_at, FIXED_NOW + 60_000);
    assert_eq!(
        policy
            .admit(&key(Resource::Graphql), FIXED_NOW + 1)
            .unwrap_err()
            .retry_at,
        FIXED_NOW + 60_000
    );
    assert_eq!(
        policy.pauses("github.com", "scope", FIXED_NOW),
        vec![("rate-limit-backoff", FIXED_NOW + 60_000)]
    );
}

#[test]
fn spend_counts_calls_routes_and_held_requests() {
    let policy = Policy::default();
    let mut rest = key(Resource::Core);
    rest.route = Some(rest_route_template("GET", "/api/v3/repos/acme/web/pulls/7"));
    assert_eq!(
        rest.route.as_deref(),
        Some("GET /repos/{owner}/{repo}/pulls/{n}")
    );
    let leases = policy.admit(&rest, FIXED_NOW).unwrap();
    policy
        .settle(
            &rest,
            leases,
            Answer {
                tag: AnswerTag::Ok,
                status: 200,
                headers: &quota_headers(0),
                graphql_cost: None,
            },
            FIXED_NOW,
        )
        .unwrap();
    assert!(policy.admit(&rest, FIXED_NOW).is_err());
    let spend = policy.spend("github.com", "scope", FIXED_NOW);
    let operation = &spend["windows"][0]["operations"][0];
    assert_eq!(
        (
            operation["calls"].as_u64(),
            operation["restCalls"].as_u64(),
            operation["held"].as_u64()
        ),
        (Some(2), Some(1), Some(1))
    );
    assert_eq!(
        operation["routes"][0]["route"],
        "GET /repos/{owner}/{repo}/pulls/{n}"
    );
}

#[path = "tests_dispatch.rs"]
mod dispatch;

#[tokio::test]
async fn reads_started_together_are_admitted_before_a_rate_limit_lands() {
    use super::transport::Graphql;
    use crate::forge::native::replay::{Exchange, ReplayServer};
    let limited = Exchange::new("POST", "/graphql", 200)
        .header("x-ratelimit-resource", "graphql")
        .header("x-ratelimit-limit", "5000")
        .header("x-ratelimit-remaining", "0")
        .header("x-ratelimit-reset", "1796950800")
        .json(json!({"errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded"}]}));
    let answered = Exchange::new("POST", "/graphql", 200)
        .json(json!({"data": {"viewer": {"login": "octocat"}}}));
    let server = ReplayServer::start(vec![limited, answered.clone()], TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    let query = |name| Graphql::new("probe", "query Probe{viewer{login}}", name, json!({}));
    let answers = cx.graphql_all(vec![query("Probe"), query("Probe")]).await;
    assert!(matches!(
        answers[0],
        Err(super::transport::GhError::RateLimited { held: false, .. })
    ));
    assert_eq!(
        answers[1].as_ref().unwrap(),
        &json!({"viewer": {"login": "octocat"}})
    );
    // The pause holds a third read that was not admitted with them, without sending it.
    assert!(matches!(
        cx.graphql(query("Probe")).await,
        Err(super::transport::GhError::RateLimited { held: true, .. })
    ));
    server.finish().unwrap();
    assert_eq!(server.received().len(), 2);
}

#[test]
fn the_credential_snapshot_matches_the_helper_view_without_the_value() {
    let backend = testkit::backend("http://127.0.0.1:9", None);
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    assert_eq!(
        cx.credential_snapshot(),
        json!({"provider": "github", "origin": "https://github.com", "account": "octocat", "sourceFingerprint": "stable-fingerprint"})
    );
}

#[tokio::test]
async fn calls_admitted_together_each_send_their_first_request() {
    use super::transport::{Admission, Graphql, Rest};
    use crate::forge::native::replay::{Exchange, ReplayServer};
    let limited = Exchange::new("GET", "/user", 403)
        .header("x-ratelimit-resource", "core")
        .header("x-ratelimit-limit", "5000")
        .header("x-ratelimit-remaining", "0")
        .header("x-ratelimit-reset", "1796950800")
        .json(json!({"message": "API rate limit exceeded"}));
    let answered = Exchange::new("POST", "/graphql", 200)
        .json(json!({"data": {"viewer": {"login": "octocat"}}}));
    let server = ReplayServer::start(vec![limited, answered], TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    let mut tickets = cx
        .admit_together(&[Admission::rest("first"), Admission::rest("second")])
        .into_iter();
    let first = cx.with_ticket(tickets.next().unwrap());
    let second = cx.with_ticket(tickets.next().unwrap());
    assert!(matches!(
        first.rest(Rest::get("first", "user")).await,
        Err(super::transport::GhError::RateLimited { held: false, .. })
    ));
    // Admitted before the core limit landed: it is sent (here a GraphQL read on its own bucket).
    let answer = second
        .graphql(Graphql::new(
            "second",
            "query Probe{viewer{login}}",
            "Probe",
            json!({}),
        ))
        .await;
    assert_eq!(answer.unwrap(), json!({"viewer": {"login": "octocat"}}));
    // A later core read through the same context admits again and is held without sending.
    assert!(matches!(
        second.rest(Rest::get("third", "user")).await,
        Err(super::transport::GhError::RateLimited { held: true, .. })
    ));
    server.finish().unwrap();
    assert_eq!(server.received().len(), 2);
}

#[tokio::test]
async fn a_redirect_answer_is_returned_with_its_location_and_never_followed() {
    use crate::forge::native::replay::{Exchange, ReplayServer};
    use crate::forge::native::{ForgeHttpClient, ForgeHttpConfig, ForgeHttpError, ForgeRequest};
    let redirect = || {
        Exchange::new("GET", "/logs", 302).header("location", "https://storage.example/log?sig=1")
    };
    let server = ReplayServer::start(vec![redirect(), redirect()], TOKEN).await;
    let config = ForgeHttpConfig {
        read_retries: 0,
        system_proxy: false,
        ..ForgeHttpConfig::default()
    };
    let client = ForgeHttpClient::new(server.origin(), config).unwrap();
    let url = client.url("/logs").unwrap();
    let answer = client
        .send(ForgeRequest::get(url.clone()).redirect_answer())
        .await
        .unwrap();
    assert_eq!(
        (answer.status(), answer.header("location")),
        (302, Some("https://storage.example/log?sig=1"))
    );
    // Without the opt-in a redirect stays an error, and the opt-in is refused for anything but a plain GET.
    assert_eq!(
        client
            .send(ForgeRequest::get(url.clone()))
            .await
            .unwrap_err(),
        ForgeHttpError::Redirected { status: 302 }
    );
    assert_eq!(
        client
            .send(ForgeRequest::post(url).redirect_answer())
            .await
            .unwrap_err(),
        ForgeHttpError::InvalidRequest
    );
    server.finish().unwrap();
    assert_eq!(
        server.received().len(),
        2,
        "nothing was sent to the storage location"
    );
}

#[tokio::test]
async fn storage_downloads_stop_at_the_limit_and_report_truncation() {
    use crate::forge::native::replay::{Exchange, ReplayServer};
    let log = |body: &str| Exchange::new("GET", "/log?sig=1", 200).body_text(body);
    let server = ReplayServer::start(vec![log("0123456789"), log("0123")], TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    let url = format!("{}/log?sig=1", server.origin());
    assert_eq!(
        cx.storage_get(&url, 4).await.unwrap(),
        (200, Vec::new(), true)
    );
    assert_eq!(
        cx.storage_get(&url, 4).await.unwrap(),
        (200, b"0123".to_vec(), false)
    );
    server.finish().unwrap();
    assert!(
        server
            .received()
            .iter()
            .all(|r| r.header("authorization").is_none()),
        "storage never sees the token"
    );
}

#[tokio::test]
async fn credentialed_git_carries_the_token_only_in_the_child_environment() {
    use super::git_process::CredentialedGit;
    let backend = testkit::backend("http://127.0.0.1:9", None);
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    let remote = CredentialedGit::remote_url("GitHub.com", "acme/web");
    assert_eq!(remote, "https://github.com/acme/web.git");
    let git = cx.credentialed_git(&remote).unwrap();
    assert!(!format!("{git:?}").contains(TOKEN));
    git.run(&["init", "--quiet"], false).await.unwrap();
    let header = git
        .run(
            &["config", "--get", &format!("http.{remote}.extraheader")],
            false,
        )
        .await
        .unwrap();
    let encoded = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("x-access-token:{TOKEN}"),
    );
    assert_eq!(
        header.stdout.trim(),
        format!("AUTHORIZATION: basic {encoded}")
    );
    for (key, value) in [
        ("safe.bareRepository", "explicit"),
        ("gc.auto", "0"),
        ("user.name", "GOAT"),
    ] {
        assert_eq!(
            git.run(&["config", "--get", key], false)
                .await
                .unwrap()
                .stdout
                .trim(),
            value,
            "{key}"
        );
    }
    // Nothing reaches the scratch repository's own config file.
    let local = git
        .run(&["config", "--local", "--list"], true)
        .await
        .unwrap();
    assert!(!local.stdout.contains(&encoded) && !local.stdout.contains("extraheader"));
    assert_eq!(
        git.run(&["rev-parse", "--verify", "HEAD"], true)
            .await
            .unwrap()
            .exit_code,
        128
    );
    assert_eq!(
        git.run(&["rev-parse", "--verify", "HEAD"], false)
            .await
            .unwrap_err(),
        super::transport::GhError::Request
    );
}

#[tokio::test]
async fn a_write_cut_by_the_call_deadline_answers_unknown_with_accepted_reruns() {
    use crate::forge::native::replay::{ContractFixture, ReplayServer, ResponseAction};
    // rerun-all: run 42 accepted, then run 43's POST never answers while the call deadline passes.
    let fixture = ContractFixture::load("github/actions-ci/rerun-all-checks-partial.json");
    let mut exchanges = fixture.exchanges.clone();
    let last = exchanges.len() - 1;
    exchanges[last].response.action = Some(ResponseAction::Stall);
    let server = ReplayServer::start(exchanges, TOKEN).await;
    let backend = testkit::backend(server.origin(), None)
        .with_call_timeout(std::time::Duration::from_secs(2));
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    let error =
        super::backend::GitHubBackend::call(cx, "pr.run_action", fixture.rpc.params.clone())
            .await
            .unwrap_err();
    assert_eq!(error, ForgeError::PartialRerunUnknown { accepted_runs: 1 });
    server.arrived(fixture.exchanges.len()).await;
    // A read cut by the deadline stays a timeout; a write with nothing accepted is unknown.
    let reads = ReplayServer::start(
        vec![
            crate::forge::native::replay::Exchange::new("GET", "/user", 200)
                .action(ResponseAction::Stall),
        ],
        TOKEN,
    )
    .await;
    let backend = testkit::backend(reads.origin(), None)
        .with_call_timeout(std::time::Duration::from_millis(300));
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(TOKEN),
            "github.com",
        )
        .unwrap();
    let params =
        json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web", "number": 7});
    assert_eq!(
        super::backend::GitHubBackend::call(cx, "pr.routing_identity", params)
            .await
            .unwrap_err(),
        ForgeError::Timeout
    );
    assert!(super::wire::is_mutation("pr.run_action") && super::wire::is_mutation("issue.create"));
    assert!(
        !super::wire::is_mutation("pr.capabilities")
            && !super::wire::is_mutation("pr.watch_fingerprints")
    );
}

/// Workflow files the helper's `parseDispatchWorkflow` (yaml 1.2, uniqueKeys, strict) was run on
/// under node; the native subset must give the same answer for each (inputs, not dispatchable, or
/// refused). Recorded with apps/forge-helper/src/drivers/github-workflow-dispatch.ts.
#[test]
fn workflow_inputs_match_the_helper_parser() {
    type Inputs = Result<Option<Vec<serde_json::Value>>, ()>;
    let cases: Vec<(&str, Inputs)> = vec![
        ("on: workflow_dispatch\npermissions: {contents: read}\n", Ok(Some(json!([]).as_array().cloned().unwrap_or_default()))),
        ("name: x\non:\n  workflow_dispatch: {}\njobs:\n  a: {runs-on: ubuntu-latest, steps: [{run: echo hi}]}\n", Ok(Some(json!([]).as_array().cloned().unwrap_or_default()))),
        ("on: {workflow_dispatch: {inputs: {env: {type: choice, options: [dev, prod], required: true}}}}\n", Ok(Some(json!([{"name":"env","description":"","type":"choice","required":true,"options":["dev","prod"]}]).as_array().cloned().unwrap_or_default()))),
        ("on:\n  push: {branches: [main]}\n  workflow_dispatch:\n    inputs:\n      dry: {type: boolean, default: false}\n", Ok(Some(json!([{"name":"dry","description":"","type":"boolean","required":false,"defaultValue":"false"}]).as_array().cloned().unwrap_or_default()))),
        ("on: [push, workflow_dispatch]\n", Ok(Some(json!([]).as_array().cloned().unwrap_or_default()))),
        ("on: workflow_dispatch\npermissions: {contents: read, contents: write}\n", Err(())),
        ("on: {workflow_dispatch: {inputs: {a: {type: string}, a: {type: string}}}}\n", Err(())),
        ("on: {\"workflow_dispatch\": {\"inputs\": {\"x\": {\"type\": \"number\", \"default\": 3}}}}\n", Ok(Some(json!([{"name":"x","description":"","type":"number","required":false,"defaultValue":"3"}]).as_array().cloned().unwrap_or_default()))),
        ("on:\n  workflow_dispatch:\n    inputs:\n      e:\n        type: choice\n        options: [a, 'b c', \"d\"]\n", Ok(Some(json!([{"name":"e","description":"","type":"choice","required":false,"options":["a","b c","d"]}]).as_array().cloned().unwrap_or_default()))),
        ("on: workflow_dispatch\nenv: {A: [1, 2}\n", Err(())),
        ("on: push\njobs: {a: {steps: [{uses: actions/checkout@v4}]}}\n", Ok(None)),
    ];
    for (source, expected) in cases {
        assert_eq!(super::ci::dispatch_inputs(source), expected, "{source:?}");
    }
}
