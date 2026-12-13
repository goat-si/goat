use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::Engine as _;
use serde_json::json;
use tracing::instrument::WithSubscriber;

use super::replay::{Exchange, ReplayServer, ResponseAction};
use super::{
    ForgeAuth, ForgeHttpClient, ForgeHttpConfig, ForgeHttpError, ForgeMethod, ForgeRequest,
    QuotaGuard, QuotaHeaders,
};
use crate::forge::ForgeError;
use crate::secrets::SecretValue;

const CANARY: &str = "CANARY-forge-token-7f3a9c";

fn config(read_retries: u8) -> ForgeHttpConfig {
    ForgeHttpConfig {
        read_retries,
        retry_backoff: Duration::ZERO,
        system_proxy: false,
        ..ForgeHttpConfig::default()
    }
}

fn client(server: &ReplayServer, read_retries: u8) -> ForgeHttpClient {
    ForgeHttpClient::new(server.origin(), config(read_retries)).unwrap()
}

fn token() -> SecretValue {
    SecretValue::new(CANARY)
}

fn request(http: &ForgeHttpClient, method: ForgeMethod, path: &str) -> ForgeRequest {
    ForgeRequest::new(method, http.url(path).unwrap()).auth(ForgeAuth::bearer(&token()))
}

const MUTATIONS: [(ForgeMethod, &str); 4] = [
    (ForgeMethod::Post, "POST"),
    (ForgeMethod::Put, "PUT"),
    (ForgeMethod::Patch, "PATCH"),
    (ForgeMethod::Delete, "DELETE"),
];

// Invariant 1: redirects are never followed.

#[tokio::test]
async fn redirects_are_never_followed_for_any_method() {
    for status in [301, 302, 303, 307, 308] {
        for (method, name) in [(ForgeMethod::Get, "GET"), (ForgeMethod::Post, "POST")] {
            let server = ReplayServer::start(
                vec![Exchange::new(name, "/start", status).header("location", "{{origin}}/stolen")],
                CANARY,
            )
            .await;
            let error = client(&server, 3)
                .send(request(&client(&server, 3), method, "/start"))
                .await
                .unwrap_err();
            // A read reports the redirect; a write may already have been applied.
            let expected = if method == ForgeMethod::Get {
                ForgeHttpError::Redirected { status }
            } else {
                ForgeHttpError::UnknownOutcome
            };
            assert_eq!(error, expected);
            // One request: the Location was never fetched (nor retried), with or without the token.
            assert_eq!(server.received().len(), 1, "{status} {name}");
            server.finish().unwrap();
        }
    }
}

#[tokio::test]
async fn cross_origin_urls_and_hand_set_credentials_are_refused_before_sending() {
    let server = ReplayServer::start(Vec::new(), CANARY).await;
    let http = client(&server, 0);
    let elsewhere = url::Url::parse("https://evil.example/repos").unwrap();
    assert_eq!(
        http.send(ForgeRequest::get(elsewhere).auth(ForgeAuth::bearer(&token())))
            .await
            .unwrap_err(),
        ForgeHttpError::CrossOrigin
    );
    let other_port = url::Url::parse(&format!(
        "{}/x",
        server.origin().replace("127.0.0.1", "localhost")
    ))
    .unwrap();
    assert_eq!(
        http.send(ForgeRequest::get(other_port)).await.unwrap_err(),
        ForgeHttpError::CrossOrigin
    );
    for path in ["//evil.example/x", "repos", "/a#b", "/a\\b", "/a\nb"] {
        assert_eq!(
            http.url(path).unwrap_err(),
            ForgeHttpError::InvalidRequest,
            "{path}"
        );
    }
    let userinfo =
        url::Url::parse(&server.origin().replace("http://", "http://user:pass@")).unwrap();
    assert_eq!(
        http.send(ForgeRequest::get(userinfo)).await.unwrap_err(),
        ForgeHttpError::InvalidRequest
    );
    for header in [
        "Authorization",
        "proxy-authorization",
        "Cookie",
        "PRIVATE-TOKEN",
        "host",
        "If-None-Match",
    ] {
        let sent = http
            .send(ForgeRequest::get(http.url("/x").unwrap()).header(header, CANARY))
            .await;
        assert_eq!(
            sent.unwrap_err(),
            ForgeHttpError::InvalidRequest,
            "{header}"
        );
    }
    for origin in [
        "ftp://forge.example",
        "https://user@forge.example",
        "https://forge.example/api",
        "https://forge.example/?q=1",
        "not a url",
    ] {
        assert_eq!(
            ForgeHttpClient::new(origin, config(0)).unwrap_err(),
            ForgeHttpError::InvalidRequest,
            "{origin}"
        );
    }
    assert!(server.received().is_empty());
}

// Invariant 2: mutations are never retried.

#[tokio::test]
async fn a_mutation_answered_5xx_is_sent_once_and_has_an_unknown_outcome() {
    for status in [500, 502, 503, 504] {
        for (method, name) in MUTATIONS {
            let server = ReplayServer::start(
                vec![Exchange::new(name, "/write", status).expect_json(json!({"body": "hi"}))],
                CANARY,
            )
            .await;
            let http = client(&server, 3);
            let error = http
                .send(request(&http, method, "/write").json(&json!({"body": "hi"})))
                .await
                .unwrap_err();
            assert_eq!(error, ForgeHttpError::UnknownOutcome, "{status} {name}");
            assert_eq!(server.received().len(), 1, "{status} {name}");
            server.finish().unwrap();
        }
    }
}

#[tokio::test]
async fn a_mutation_whose_connection_drops_after_sending_is_sent_once_with_an_unknown_outcome() {
    for (method, name) in MUTATIONS {
        let server = ReplayServer::start(
            vec![Exchange::new(name, "/write", 200).action(ResponseAction::Close)],
            CANARY,
        )
        .await;
        let http = client(&server, 3);
        assert_eq!(
            http.send(request(&http, method, "/write"))
                .await
                .unwrap_err(),
            ForgeHttpError::UnknownOutcome,
            "{name}"
        );
        assert_eq!(server.received().len(), 1);
        server.finish().unwrap();
    }
}

#[tokio::test]
async fn a_mutation_that_times_out_has_an_unknown_outcome() {
    let server = ReplayServer::start(
        vec![Exchange::new("POST", "/write", 200).action(ResponseAction::Stall)],
        CANARY,
    )
    .await;
    let http = ForgeHttpClient::new(
        server.origin(),
        ForgeHttpConfig {
            timeout: Duration::from_millis(300),
            ..config(3)
        },
    )
    .unwrap();
    assert_eq!(
        http.send(request(&http, ForgeMethod::Post, "/write"))
            .await
            .unwrap_err(),
        ForgeHttpError::UnknownOutcome
    );
    assert_eq!(server.received().len(), 1);
}

#[tokio::test]
async fn a_mutation_that_cannot_connect_is_a_plain_transport_failure() {
    // A socket bound but never listening: connecting to it is refused, and it keeps holding the port
    // so a sibling test's ReplayServer cannot take it and receive this POST (a freed port is reused
    // under load, which turned this into an answered write and a second request in another test).
    let closed = tokio::net::TcpSocket::new_v4().unwrap();
    closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let origin = format!("http://{}", closed.local_addr().unwrap());
    let http = ForgeHttpClient::new(&origin, config(3)).unwrap();
    let sent = http.send(request(&http, ForgeMethod::Post, "/write")).await;
    assert_eq!(sent.unwrap_err(), ForgeHttpError::Transport);
    drop(closed);
    // The host still treats any failed write as an unknown outcome; Transport is what the helper's
    // result_unknown maps to as well.
    assert_eq!(
        ForgeError::from(ForgeHttpError::UnknownOutcome),
        ForgeError::Transport
    );
}

// Invariant 3: bounded read retries and ETag reuse.

#[tokio::test]
async fn reads_retry_transient_failures_up_to_the_bound() {
    for (method, name) in [(ForgeMethod::Get, "GET"), (ForgeMethod::Head, "HEAD")] {
        let server = ReplayServer::start(
            vec![
                Exchange::new(name, "/read", 503),
                Exchange::new(name, "/read", 200).action(ResponseAction::Close),
                Exchange::new(name, "/read", 200).header("x-n", "3"),
            ],
            CANARY,
        )
        .await;
        let http = client(&server, 2);
        let response = http.send(request(&http, method, "/read")).await.unwrap();
        assert_eq!((response.status(), response.attempts()), (200, 3), "{name}");
        assert_eq!(response.header("x-n"), Some("3"));
        server.finish().unwrap();
    }
}

#[tokio::test]
async fn read_retries_are_clamped_and_the_last_5xx_is_returned() {
    let exchanges = (0..4).map(|_| Exchange::new("GET", "/read", 502)).collect();
    let server = ReplayServer::start(exchanges, CANARY).await;
    let http = client(&server, 200);
    let response = http
        .send(request(&http, ForgeMethod::Get, "/read"))
        .await
        .unwrap();
    assert_eq!((response.status(), response.attempts()), (502, 4));
    assert_eq!(
        response.error_for_status().unwrap_err(),
        ForgeHttpError::Status { status: 502 }
    );
    server.finish().unwrap();
    // No retries configured: one attempt, then the transport failure.
    let server = ReplayServer::start(
        vec![Exchange::new("GET", "/read", 200).action(ResponseAction::Close)],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    assert_eq!(
        http.send(request(&http, ForgeMethod::Get, "/read"))
            .await
            .unwrap_err(),
        ForgeHttpError::Transport
    );
    server.finish().unwrap();
}

#[tokio::test]
async fn conditional_reads_reuse_the_etag_per_credential_scope() {
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/pulls", 200)
                .expect_absent("if-none-match")
                .header("etag", "W/\"v1\"")
                .json(json!({"n": 1})),
            Exchange::new("GET", "/pulls", 304)
                .expect_header("if-none-match", "W/\"v1\"")
                .header("x-ratelimit-remaining", "41"),
            // Another credential never sees the first one's ETag or body.
            Exchange::new("GET", "/pulls", 200)
                .expect_absent("if-none-match")
                .json(json!({"n": 2})),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let read = |scope: &str| {
        request(&http, ForgeMethod::Get, "/pulls")
            .credential_scope(scope)
            .conditional()
    };
    let first = http.send(read("cred-a")).await.unwrap();
    assert!(!first.from_cache());
    let second = http.send(read("cred-a")).await.unwrap();
    assert!(second.from_cache());
    assert_eq!((second.status(), second.body()), (200, first.body()));
    assert_eq!(second.header("x-ratelimit-remaining"), Some("41"));
    let other = http.send(read("cred-b")).await.unwrap();
    assert_eq!(other.json::<serde_json::Value>().unwrap(), json!({"n": 2}));
    assert!(!other.from_cache());
    server.finish().unwrap();
    // A 200 without an ETag is not cached; conditional writes and unscoped conditionals are refused.
    assert_eq!(http.conditional_entries(), 1);
    let post = request(&http, ForgeMethod::Post, "/pulls")
        .credential_scope("cred-a")
        .conditional();
    assert_eq!(
        http.send(post).await.unwrap_err(),
        ForgeHttpError::InvalidRequest
    );
    let unscoped = request(&http, ForgeMethod::Get, "/pulls").conditional();
    assert_eq!(
        http.send(unscoped).await.unwrap_err(),
        ForgeHttpError::InvalidRequest
    );
}

#[tokio::test]
async fn an_unsolicited_304_is_not_a_valid_answer() {
    let server = ReplayServer::start(vec![Exchange::new("GET", "/pulls", 304)], CANARY).await;
    let http = client(&server, 0);
    assert_eq!(
        http.send(request(&http, ForgeMethod::Get, "/pulls"))
            .await
            .unwrap_err(),
        ForgeHttpError::Status { status: 304 }
    );
}

#[tokio::test]
async fn a_mutation_answered_with_a_redirect_an_oversized_body_or_any_5xx_has_an_unknown_outcome() {
    for status in [302, 307, 501, 505, 550] {
        let server =
            ReplayServer::start(vec![Exchange::new("POST", "/write", status)], CANARY).await;
        let http = client(&server, 3);
        assert_eq!(
            http.send(request(&http, ForgeMethod::Post, "/write"))
                .await
                .unwrap_err(),
            ForgeHttpError::UnknownOutcome,
            "{status}"
        );
        assert_eq!(server.received().len(), 1, "{status}");
    }
    let server = ReplayServer::start(
        vec![Exchange::new("PATCH", "/write", 200).json(json!({"data": "x".repeat(200)}))],
        CANARY,
    )
    .await;
    let http = ForgeHttpClient::new(
        server.origin(),
        ForgeHttpConfig {
            max_body_bytes: 64,
            ..config(3)
        },
    )
    .unwrap();
    assert_eq!(
        http.send(request(&http, ForgeMethod::Patch, "/write"))
            .await
            .unwrap_err(),
        ForgeHttpError::UnknownOutcome
    );
    assert_eq!(server.received().len(), 1);
    // A definite refusal (4xx) is still an ordinary answer the caller can read.
    let server = ReplayServer::start(
        vec![Exchange::new("POST", "/write", 422).json(json!({"message": "Validation Failed"}))],
        CANARY,
    )
    .await;
    let http = client(&server, 3);
    let refused = http
        .send(request(&http, ForgeMethod::Post, "/write"))
        .await
        .unwrap();
    assert_eq!(refused.status(), 422);
}

#[tokio::test]
async fn two_accounts_sharing_a_secret_never_share_cached_reads() {
    use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
    let identity = |account: &str| {
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some(account.into()),
                secret_kind: None,
            },
            token(),
        )
        .unwrap()
        .identity()
        .clone()
    };
    let (alice, bob) = (identity("alice"), identity("bob"));
    assert_eq!(alice.source_fingerprint(), bob.source_fingerprint());
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/user", 200)
                .expect_absent("if-none-match")
                .header("etag", "\"alice\"")
                .json(json!({"login": "alice"})),
            Exchange::new("GET", "/user", 200)
                .expect_absent("if-none-match")
                .json(json!({"login": "bob"})),
            Exchange::new("GET", "/user", 304).expect_header("if-none-match", "\"alice\""),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let read = |who: &crate::forge::credentials::CredentialIdentity| {
        request(&http, ForgeMethod::Get, "/user")
            .credential(who)
            .conditional()
    };
    http.send(read(&alice)).await.unwrap();
    let bob_read = http.send(read(&bob)).await.unwrap();
    assert_eq!(
        bob_read.json::<serde_json::Value>().unwrap(),
        json!({"login": "bob"})
    );
    let alice_again = http.send(read(&alice)).await.unwrap();
    assert!(alice_again.from_cache());
    assert_eq!(
        alice_again.json::<serde_json::Value>().unwrap(),
        json!({"login": "alice"})
    );
    server.finish().unwrap();
}

#[tokio::test]
async fn request_headers_select_their_own_cache_entry() {
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/diff", 200)
                .expect_absent("if-none-match")
                .header("etag", "\"json\"")
                .body_text("{}"),
            Exchange::new("GET", "/diff", 200)
                .expect_absent("if-none-match")
                .header("etag", "\"diff\"")
                .body_text("diff --git"),
            Exchange::new("GET", "/diff", 304).expect_header("if-none-match", "\"json\""),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let read = |accept: &str| {
        request(&http, ForgeMethod::Get, "/diff")
            .header("accept", accept)
            .credential_scope("cred")
            .conditional()
    };
    http.send(read("application/json")).await.unwrap();
    http.send(read("application/vnd.github.diff"))
        .await
        .unwrap();
    let again = http.send(read("application/json")).await.unwrap();
    assert_eq!((again.from_cache(), again.body()), (true, b"{}".as_slice()));
    server.finish().unwrap();
}

#[tokio::test]
async fn a_mutation_drops_its_credentials_cached_reads() {
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/pulls/7", 200)
                .header("etag", "\"v1\"")
                .json(json!({"n": 1})),
            Exchange::new("GET", "/pulls/8", 200)
                .header("etag", "\"w1\"")
                .json(json!({"n": 1})),
            Exchange::new("POST", "/pulls/7/comments", 201),
            Exchange::new("GET", "/pulls/7", 200)
                .expect_absent("if-none-match")
                .json(json!({"n": 2})),
            // Another credential's entry survives.
            Exchange::new("GET", "/pulls/8", 304).expect_header("if-none-match", "\"w1\""),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let read = |path: &str, scope: &str| {
        request(&http, ForgeMethod::Get, path)
            .credential_scope(scope)
            .conditional()
    };
    http.send(read("/pulls/7", "cred-a")).await.unwrap();
    http.send(read("/pulls/8", "cred-b")).await.unwrap();
    http.send(request(&http, ForgeMethod::Post, "/pulls/7/comments").credential_scope("cred-a"))
        .await
        .unwrap();
    assert!(
        !http
            .send(read("/pulls/7", "cred-a"))
            .await
            .unwrap()
            .from_cache()
    );
    assert!(
        http.send(read("/pulls/8", "cred-b"))
            .await
            .unwrap()
            .from_cache()
    );
    server.finish().unwrap();
}

#[tokio::test]
async fn a_mutation_without_a_credential_drops_every_cached_read() {
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/pulls/7", 200)
                .header("etag", "\"v1\"")
                .json(json!({"n": 1})),
            Exchange::new("DELETE", "/pulls/7/labels/bug", 204),
            Exchange::new("GET", "/pulls/7", 200)
                .expect_absent("if-none-match")
                .json(json!({"n": 2})),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let read = || {
        request(&http, ForgeMethod::Get, "/pulls/7")
            .credential_scope("cred")
            .conditional()
    };
    http.send(read()).await.unwrap();
    http.send(request(&http, ForgeMethod::Delete, "/pulls/7/labels/bug"))
        .await
        .unwrap();
    assert_eq!(http.conditional_entries(), 0);
    assert!(!http.send(read()).await.unwrap().from_cache());
    server.finish().unwrap();
}

#[tokio::test]
async fn a_read_that_overlaps_a_mutation_rereads_without_its_etag() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/pulls/7", 200)
                .header("etag", "\"v1\"")
                .json(json!({"n": 1})),
            Exchange::new("GET", "/pulls/7", 304)
                .expect_header("if-none-match", "\"v1\"")
                .gate(gate.clone()),
            Exchange::new("POST", "/pulls/7/merge", 200),
            Exchange::new("GET", "/pulls/7", 200)
                .expect_absent("if-none-match")
                .header("etag", "\"v2\"")
                .json(json!({"n": 2})),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let read = {
        let http = http.clone();
        move || {
            request(&http, ForgeMethod::Get, "/pulls/7")
                .credential_scope("cred")
                .conditional()
        }
    };
    http.send(read()).await.unwrap();
    let overlapping = tokio::spawn({
        let http = http.clone();
        let request = read();
        async move { http.send(request).await }
    });
    server.arrived(2).await;
    http.send(request(&http, ForgeMethod::Post, "/pulls/7/merge").credential_scope("cred"))
        .await
        .unwrap();
    gate.add_permits(1);
    let answer = overlapping.await.unwrap().unwrap();
    assert!(!answer.from_cache());
    assert_eq!(answer.attempts(), 2);
    assert_eq!(answer.json::<serde_json::Value>().unwrap(), json!({"n": 2}));
    server.finish().unwrap();
}

// Invariant 4: quota reserve and the fail-closed canary, end to end.

#[tokio::test]
async fn the_quota_guard_admits_against_the_reserve_and_fails_closed_without_headers() {
    let reset = "4102444800"; // 2100-01-01
    let quota = |remaining: &str| {
        [
            ("x-ratelimit-limit", "100".to_owned()),
            ("x-ratelimit-remaining", remaining.to_owned()),
            ("x-ratelimit-reset", reset.to_owned()),
        ]
    };
    let mut exchanges = Vec::new();
    for remaining in ["11", "10", "9"] {
        let mut exchange = Exchange::new("GET", "/q", 200);
        for (name, value) in quota(remaining) {
            exchange = exchange.header(name, &value);
        }
        exchanges.push(exchange);
    }
    let server = ReplayServer::start(exchanges, CANARY).await;
    let http = client(&server, 0).with_quota(QuotaGuard::new(QuotaHeaders::GITHUB));
    let get = || request(&http, ForgeMethod::Get, "/q").credential_scope("cred");
    assert_eq!(
        http.send(request(&http, ForgeMethod::Get, "/q"))
            .await
            .unwrap_err(),
        ForgeHttpError::InvalidRequest
    );
    http.send(get()).await.unwrap(); // canary: 11 left
    http.send(get()).await.unwrap(); // 10 left: the reserve of 100
    assert_eq!(
        http.send(get()).await.unwrap_err(),
        ForgeHttpError::RateLimited {
            retry_at: Some(4_102_444_800_000)
        }
    );
    http.send(get().interactive()).await.unwrap(); // interactive may spend the reserve
    assert_eq!(server.received().len(), 3);
    server.finish().unwrap();

    let server = ReplayServer::start(vec![Exchange::new("GET", "/q", 200)], CANARY).await;
    let http = client(&server, 0).with_quota(QuotaGuard::new(QuotaHeaders::GITHUB));
    let get = || {
        request(&http, ForgeMethod::Get, "/q")
            .credential_scope("cred")
            .interactive()
    };
    http.send(get()).await.unwrap();
    assert_eq!(
        http.send(get()).await.unwrap_err(),
        ForgeHttpError::QuotaUnverified
    );
    assert_eq!(server.received().len(), 1);
}

#[tokio::test]
async fn status_errors_map_to_forge_errors() {
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/e", 401),
            Exchange::new("GET", "/e", 403),
            Exchange::new("GET", "/e", 403)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "4102444800"),
            Exchange::new("GET", "/e", 404),
            Exchange::new("GET", "/e", 429).header("retry-after", "30"),
            Exchange::new("GET", "/e", 422),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let now = 1_800_000_000_000;
    let mut errors = Vec::new();
    for _ in 0..6 {
        let response = http
            .send(request(&http, ForgeMethod::Get, "/e"))
            .await
            .unwrap();
        errors.push(response.error_for_status_at(now).unwrap_err());
    }
    assert_eq!(
        errors,
        [
            ForgeHttpError::Unauthorized,
            ForgeHttpError::Forbidden,
            ForgeHttpError::RateLimited {
                retry_at: Some(now + 300_000)
            },
            ForgeHttpError::NotFound,
            ForgeHttpError::RateLimited {
                retry_at: Some(now + 30_000)
            },
            ForgeHttpError::Status { status: 422 },
        ]
    );
    assert_eq!(
        errors
            .iter()
            .map(|e| ForgeError::from(*e))
            .collect::<Vec<_>>(),
        [
            ForgeError::Unauthenticated,
            ForgeError::Forbidden,
            ForgeError::RateLimited {
                retry_at: Some(now + 300_000)
            },
            ForgeError::NotFound,
            ForgeError::RateLimited {
                retry_at: Some(now + 30_000)
            },
            ForgeError::Transport,
        ]
    );
    server.finish().unwrap();
}

#[tokio::test]
async fn oversized_answers_are_refused() {
    let server = ReplayServer::start(
        vec![Exchange::new("GET", "/big", 200).json(json!({"data": "x".repeat(200)}))],
        CANARY,
    )
    .await;
    let http = ForgeHttpClient::new(
        server.origin(),
        ForgeHttpConfig {
            max_body_bytes: 64,
            ..config(0)
        },
    )
    .unwrap();
    assert_eq!(
        http.send(request(&http, ForgeMethod::Get, "/big"))
            .await
            .unwrap_err(),
        ForgeHttpError::BodyTooLarge
    );
}

// Invariant 5: no token in Debug, Display, errors or tracing.

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);
impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_token_never_reaches_debug_errors_or_tracing() {
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("x-token-auth:{CANARY}"));
    let leaks = |text: &str| text.contains(CANARY) || text.contains(&basic);
    let auths = [
        ForgeAuth::bearer(&token()),
        ForgeAuth::token(&token()),
        ForgeAuth::basic("x-token-auth", &token()),
        ForgeAuth::header("private-token", &token()),
    ];
    for auth in &auths {
        assert!(!leaks(&format!("{auth:?}")), "{auth:?}");
        assert!(auth.header_value_for_test().is_sensitive());
    }

    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let server = ReplayServer::start(
        vec![
            Exchange::new("GET", "/a?access_token=nope", 302).header("location", "{{origin}}/b"),
            Exchange::new("POST", "/w", 503),
            Exchange::new("GET", "/ok", 200)
                .expect_header("authorization", &format!("Basic {basic}"))
                .json(json!({})),
        ],
        CANARY,
    )
    .await;
    let http = client(&server, 0);
    let mut texts = Vec::new();
    async {
        let redirect = request(&http, ForgeMethod::Get, "/a?access_token=nope");
        texts.push(format!("{redirect:?}"));
        let error = http.send(redirect).await.unwrap_err();
        tracing::error!(%error, ?error, "send failed");
        texts.push(format!("{error} {error:?} {}", ForgeError::from(error)));
        let error = http
            .send(request(&http, ForgeMethod::Post, "/w").json(&json!({"secret": "body"})))
            .await
            .unwrap_err();
        texts.push(format!("{error} {error:?}"));
        let ok = ForgeRequest::get(http.url("/ok").unwrap())
            .auth(ForgeAuth::basic("x-token-auth", &token()));
        let response = http.send(ok).await.unwrap();
        tracing::info!(?response, ?http, "answered");
        texts.push(format!("{response:?} {http:?}"));
    }
    .with_subscriber(subscriber)
    .await;
    server.finish().unwrap();
    // The token did travel on the wire, where it belongs.
    assert_eq!(
        server.received()[0].header("authorization"),
        Some(format!("Bearer {CANARY}").as_str())
    );
    for text in &texts {
        assert!(!leaks(text), "{text}");
        assert!(!text.contains("access_token"), "{text}");
    }
    let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("send failed"), "the capture saw the run");
    assert!(!leaks(&logged), "{logged}");
}
