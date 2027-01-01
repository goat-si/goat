use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;

use crate::gateway::share_links::ClockFn;
use crate::gateway::store::GatewayStore;
use crate::gateway::webhooks::{
    MAX_PAYLOAD_BYTES_CAP, WebhookEndpoint, WebhookIngressGateway, WebhookSecret,
    compute_github_signature,
};

use super::{
    LISTENER_HEALTH_BODY, WebhookListenAddr, isolated_webhook_router, parse_webhook_listen_addr,
};

const FIXED_MS: u64 = 1_700_000_000_000;

struct Running {
    addr: SocketAddr,
    handle: tokio::task::JoinHandle<()>,
    gateway: Arc<WebhookIngressGateway>,
    store: Arc<GatewayStore>,
    _dir: tempfile::TempDir,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn fixed_clock() -> ClockFn {
    Arc::new(|| FIXED_MS)
}

async fn start(cap: usize) -> Running {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway =
        Arc::new(WebhookIngressGateway::with_store(fixed_clock(), Arc::clone(&store)).unwrap());
    let router = isolated_webhook_router(Arc::clone(&gateway), cap, Router::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(super::serve_tcp(listener, router));
    Running {
        addr,
        handle,
        gateway,
        store,
        _dir: dir,
    }
}

fn crlf() -> Vec<u8> {
    vec![13, 10]
}

fn http_request(start: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(start.as_bytes());
    out.extend(crlf());
    for (name, value) in headers {
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend(crlf());
    }
    out.extend(crlf());
    out.extend_from_slice(body);
    out
}

fn read_response(stream: &mut impl Read) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if response_complete(&buf) {
                    break;
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::TimedOut
                    || err.kind() == std::io::ErrorKind::WouldBlock =>
            {
                break;
            }
            Err(err) => panic!("read response: {err}"),
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn response_complete(buf: &[u8]) -> bool {
    let Some(header_end) = header_end(buf) else {
        return false;
    };
    let head = std::str::from_utf8(&buf[..header_end]).unwrap_or("");
    let mut len = None;
    for line in head.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            len = value.trim().parse::<usize>().ok();
        }
    }
    match len {
        Some(n) => buf.len() >= header_end + n,
        None => false,
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == [13, 10, 13, 10])
        .map(|index| index + 4)
}

fn exchange(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream.write_all(request).unwrap();
    stream.flush().unwrap();
    let answer = read_response(&mut stream);
    // The URL can hold the secret, so no answer may be kept, refusals included.
    assert_eq!(header_of(&answer, "cache-control"), Some("no-store"));
    answer
}

fn status_of(raw: &str) -> u16 {
    raw.split_whitespace()
        .nth(1)
        .unwrap_or("0")
        .parse()
        .unwrap_or(0)
}

fn body_of(raw: &str) -> &str {
    raw.split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("")
}

fn header_of<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    let head = raw
        .split_once("\r\n\r\n")
        .map(|(head, _)| head)
        .unwrap_or(raw);
    for line in head.split("\r\n").skip(1) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(value.trim());
        }
    }
    None
}

fn github_request(id: &str, secret: &WebhookSecret, delivery: &str, body: &str) -> Vec<u8> {
    let signature = compute_github_signature(secret, body.as_bytes());
    http_request(
        &format!("POST /v1/hooks/{id} HTTP/1.1"),
        &[
            ("Host", "127.0.0.1"),
            ("Content-Type", "application/json"),
            ("X-Hub-Signature-256", &signature),
            ("X-GitHub-Delivery", delivery),
            ("Content-Length", &body.len().to_string()),
            ("Connection", "close"),
        ],
        body.as_bytes(),
    )
}

#[test]
fn parse_listen_addr_accepts_ip_literals_and_absolute_unix_paths() {
    assert_eq!(
        parse_webhook_listen_addr("127.0.0.1:9").unwrap(),
        WebhookListenAddr::Tcp("127.0.0.1:9".parse().unwrap())
    );
    assert_eq!(
        parse_webhook_listen_addr("0.0.0.0:8080").unwrap(),
        WebhookListenAddr::Tcp("0.0.0.0:8080".parse().unwrap())
    );
    assert_eq!(
        parse_webhook_listen_addr("[::1]:9").unwrap(),
        WebhookListenAddr::Tcp("[::1]:9".parse().unwrap())
    );
    assert!(parse_webhook_listen_addr("").is_err());
    assert!(parse_webhook_listen_addr("127.0.0.1").is_err());
    assert!(parse_webhook_listen_addr("localhost:80").is_err());
    assert!(parse_webhook_listen_addr("unix:").is_err());
    assert!(parse_webhook_listen_addr("unix:relative.sock").is_err());
    assert!(parse_webhook_listen_addr("unix:tmp/hook.sock").is_err());
    assert!(parse_webhook_listen_addr("unix:/").is_err());
    assert!(parse_webhook_listen_addr("unix://tmp/hook.sock").is_err());
    #[cfg(unix)]
    {
        match parse_webhook_listen_addr("unix:/tmp/goat2-hook.sock").unwrap() {
            WebhookListenAddr::Unix(path) => {
                assert_eq!(path, std::path::PathBuf::from("/tmp/goat2-hook.sock"));
            }
            WebhookListenAddr::Tcp(_) => panic!("unix path parsed as tcp"),
        }
    }
    #[cfg(not(unix))]
    assert!(parse_webhook_listen_addr("unix:/tmp/goat2-hook.sock").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn healthz_is_exact_and_other_routes_are_404() {
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let health = exchange(
        running.addr,
        &http_request(
            "GET /healthz HTTP/1.1",
            &[("Host", "127.0.0.1"), ("Connection", "close")],
            b"",
        ),
    );
    assert_eq!(status_of(&health), 200, "{health}");
    assert_eq!(body_of(&health), LISTENER_HEALTH_BODY);

    for start_line in [
        "POST /api/gateway/webhooks HTTP/1.1",
        "GET /s/x HTTP/1.1",
        "GET /v1/hooks/wh HTTP/1.1",
        "POST /healthz HTTP/1.1",
        "PUT /v1/hooks/wh HTTP/1.1",
    ] {
        let raw = exchange(
            running.addr,
            &http_request(
                start_line,
                &[
                    ("Host", "127.0.0.1"),
                    ("Content-Length", "2"),
                    ("Connection", "close"),
                ],
                b"{}",
            ),
        );
        assert_eq!(status_of(&raw), 404, "{start_line} -> {raw}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_internal_and_duplicate_headers() {
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let internal = http_request(
        "POST /v1/hooks/wh HTTP/1.1",
        &[
            ("Host", "127.0.0.1"),
            ("X-Goat-Internal-Path", "/secret"),
            ("Content-Length", "2"),
            ("Connection", "close"),
        ],
        b"{}",
    );
    let raw = exchange(running.addr, &internal);
    assert_eq!(status_of(&raw), 400, "{raw}");

    let mut duplicate = b"POST /v1/hooks/wh HTTP/1.1".to_vec();
    duplicate.extend(crlf());
    duplicate.extend_from_slice(b"Host: 127.0.0.1");
    duplicate.extend(crlf());
    duplicate.extend_from_slice(b"X-Test: one");
    duplicate.extend(crlf());
    duplicate.extend_from_slice(b"X-Test: two");
    duplicate.extend(crlf());
    duplicate.extend_from_slice(b"Content-Length: 2");
    duplicate.extend(crlf());
    duplicate.extend_from_slice(b"Connection: close");
    duplicate.extend(crlf());
    duplicate.extend(crlf());
    duplicate.extend_from_slice(b"{}");
    let raw = exchange(running.addr, &duplicate);
    assert_eq!(status_of(&raw), 400, "{raw}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn content_length_over_cap_is_413_without_a_body() {
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let over = (MAX_PAYLOAD_BYTES_CAP as u64) + 1;
    let raw = exchange(
        running.addr,
        &http_request(
            "POST /v1/hooks/wh HTTP/1.1",
            &[
                ("Host", "127.0.0.1"),
                ("Content-Length", &over.to_string()),
                ("Connection", "close"),
            ],
            b"",
        ),
    );
    assert_eq!(status_of(&raw), 413, "{raw}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streaming_body_over_cap_is_413() {
    let running = start(4).await;
    let mut body = Vec::new();
    body.extend_from_slice(b"5");
    body.extend(crlf());
    body.extend_from_slice(b"hello");
    body.extend(crlf());
    body.extend_from_slice(b"0");
    body.extend(crlf());
    body.extend(crlf());
    let raw = exchange(
        running.addr,
        &http_request(
            "POST /v1/hooks/wh HTTP/1.1",
            &[
                ("Host", "127.0.0.1"),
                ("Transfer-Encoding", "chunked"),
                ("Connection", "close"),
            ],
            &body,
        ),
    );
    assert_eq!(status_of(&raw), 413, "{raw}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_github_delivery_then_replay_and_unknown_webhook() {
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let secret = WebhookSecret::new(b"test-webhook-secret").unwrap();
    running
        .gateway
        .register_endpoint(WebhookEndpoint::github("wh-gh", secret.clone()))
        .unwrap();
    let first = github_request("wh-gh", &secret, "gh-dlv-1", r#"{"n":1}"#);
    let ok = exchange(running.addr, &first);
    assert_eq!(status_of(&ok), 200, "{ok}");
    assert_eq!(body_of(&ok), r#"{"stored":true}"#);

    let replay = exchange(running.addr, &first);
    assert_eq!(status_of(&replay), 409, "{replay}");
    assert!(body_of(&replay).contains("duplicate_delivery"), "{replay}");

    let unknown = github_request("missing", &secret, "gh-dlv-9", r#"{"n":9}"#);
    let raw = exchange(running.addr, &unknown);
    assert_eq!(status_of(&raw), 404, "{raw}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncs_endpoint_and_held_from_a_second_gateway() {
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let other =
        WebhookIngressGateway::with_store(fixed_clock(), Arc::clone(&running.store)).unwrap();
    let secret = WebhookSecret::new(b"test-webhook-secret").unwrap();
    other
        .register_endpoint(WebhookEndpoint::github("wh-sync", secret.clone()))
        .unwrap();
    // Lookups follow the shared store: the endpoint the other gateway registered resolves here at once.
    assert!(running.gateway.get_config("wh-sync").is_some());

    let accepted = exchange(
        running.addr,
        &github_request("wh-sync", &secret, "gh-sync-1", r#"{"n":1}"#),
    );
    assert_eq!(status_of(&accepted), 200, "{accepted}");
    assert_eq!(body_of(&accepted), r#"{"stored":true}"#);

    other.set_held("wh-sync", true).unwrap();
    let held = exchange(
        running.addr,
        &github_request("wh-sync", &secret, "gh-sync-2", r#"{"n":2}"#),
    );
    assert_eq!(status_of(&held), 503, "{held}");
    assert_eq!(header_of(&held, "retry-after"), Some("5"), "{held}");
    assert!(body_of(&held).contains("held"), "{held}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unix_socket_serves_one_request_and_refuses_a_non_socket() {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hook.sock");
    let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway =
        Arc::new(WebhookIngressGateway::with_store(fixed_clock(), Arc::clone(&store)).unwrap());
    let router = isolated_webhook_router(gateway, MAX_PAYLOAD_BYTES_CAP as usize, Router::new());
    let listener = super::bind_unix_listener(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router.into_make_service()).await;
    });
    let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream
        .write_all(&http_request(
            "GET /healthz HTTP/1.1",
            &[("Host", "localhost"), ("Connection", "close")],
            b"",
        ))
        .unwrap();
    stream.flush().unwrap();
    let raw = read_response(&mut stream);
    assert_eq!(status_of(&raw), 200, "{raw}");
    assert_eq!(body_of(&raw), LISTENER_HEALTH_BODY);
    drop(stream);
    // A socket a live listener answers on is never taken over.
    let busy = super::bind_unix_listener(&path).unwrap_err();
    assert_eq!(busy.kind(), std::io::ErrorKind::AddrInUse);
    handle.abort();
    let _ = handle.await;

    let again = super::bind_unix_listener(&path).unwrap();
    drop(again);
    assert!(std::fs::metadata(&path).unwrap().file_type().is_socket());

    let blocked = dir.path().join("not-a-socket");
    std::fs::write(&blocked, b"keep").unwrap();
    let err = super::bind_unix_listener(&blocked).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&blocked).unwrap(), b"keep");
}

/// The address the owner's proxy forwards for a URL-token routine or a declared URL secret has a second segment. It is
/// checked here and never stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_secret_is_checked_and_not_stored() {
    const TOKEN: &str = "listener-url-token-0001";
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    running
        .gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
            "wh-token",
            WebhookSecret::new(TOKEN.as_bytes().to_vec()).unwrap(),
        ))
        .unwrap();
    let addr = running.addr;
    let post = move |path: String| {
        tokio::task::spawn_blocking(move || {
            let request = http_request(
                &format!("POST {path} HTTP/1.1"),
                &[
                    ("Host", "localhost"),
                    ("Content-Length", "2"),
                    ("Connection", "close"),
                ],
                b"{}",
            );
            status_of(&exchange(addr, &request))
        })
    };
    assert_eq!(post("/v1/hooks/wh-token".into()).await.unwrap(), 404);
    assert_eq!(
        post("/v1/hooks/wh-token/listener-url-token-0002".into())
            .await
            .unwrap(),
        404
    );
    assert_eq!(
        post(format!("/v1/hooks/wh-token/{TOKEN}/more"))
            .await
            .unwrap(),
        404
    );
    assert_eq!(
        post(format!("/v1/hooks/wh-token/{TOKEN}")).await.unwrap(),
        200
    );
    let rows = running.store.pending_webhooks(8).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "/v1/hooks/wh-token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_percent_encoding_in_webhook_path_or_query_returns_400() {
    const TOKEN: &str = "listener-url-token-0001";
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    running
        .gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
            "wh-pct",
            WebhookSecret::new(TOKEN.as_bytes().to_vec()).unwrap(),
        ))
        .unwrap();
    let addr = running.addr;
    let post = move |uri: String| {
        tokio::task::spawn_blocking(move || {
            let request = http_request(
                &format!("POST {uri} HTTP/1.1"),
                &[
                    ("Host", "localhost"),
                    ("Content-Length", "2"),
                    ("Connection", "close"),
                ],
                b"{}",
            );
            status_of(&exchange(addr, &request))
        })
    };
    for bad in [
        "/v1/hooks/wh%ZZ".to_owned(),
        format!("/v1/hooks/wh-pct/{TOKEN}%2"),
        format!("/v1/hooks/wh-pct/{TOKEN}?x=%ZZ"),
        format!("/v1/hooks/wh-pct/{TOKEN}?%G0=1"),
        format!("/v1/hooks/wh-pct/{TOKEN}?tail=%"),
    ] {
        assert_eq!(post(bad.clone()).await.unwrap(), 400, "uri={bad}");
    }
    assert_eq!(
        post(format!("/v1/hooks/wh-pct/{TOKEN}?ok=hello%20world"))
            .await
            .unwrap(),
        200
    );
}

/// What a sender signed is what is checked and stored, byte for byte, for JSON and for form bodies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_signature_is_checked_over_the_bytes_on_the_wire() {
    use crate::gateway::webhooks::{
        WebhookSender, compute_slack_signature, compute_webhook_signature,
    };
    use base64::Engine as _;
    use goat2_contracts::WebhookSignatureEncoding::{Base64, Hex};

    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let secret = WebhookSecret::new(b"test-webhook-secret").unwrap();
    let ts = (FIXED_MS / 1000).to_string();
    for endpoint in [
        WebhookEndpoint::slack("slack", secret.clone()),
        WebhookEndpoint::github("github", secret.clone()),
        WebhookEndpoint::for_sender("stripe", WebhookSender::Stripe, secret.clone()),
        WebhookEndpoint::for_sender("linear", WebhookSender::Linear, secret.clone()),
        WebhookEndpoint::standard_webhooks("standard", secret.clone()),
    ] {
        running.gateway.register_endpoint(endpoint).unwrap();
    }
    // Key order, spacing, escapes and percent signs that no re-encoding would give back.
    let json: &[u8] =
        b"{ \"b\" : 1.0,\n\t\"a\":\"\\u00e9\\/\",\"webhookTimestamp\":1700000000000 }\r\n";
    let form: &[u8] = b"payload=%7B%22a%22%3a+1%7D&text=a%20b+c&empty=&x";
    let mut expected = Vec::new();
    for id in ["slack", "github", "stripe", "linear", "standard"] {
        for (content_type, body) in [
            ("application/json", json),
            ("application/x-www-form-urlencoded", form),
        ] {
            if id == "linear" && body == form {
                continue;
            }
            let message = format!("msg-{}", body.len());
            let signed: Vec<(&str, String)> = match id {
                "slack" => vec![
                    ("X-Slack-Request-Timestamp", ts.clone()),
                    (
                        "X-Slack-Signature",
                        compute_slack_signature(&secret, &ts, body),
                    ),
                ],
                "github" => vec![(
                    "X-Hub-Signature-256",
                    compute_github_signature(&secret, body),
                )],
                "stripe" => {
                    let v1 = compute_webhook_signature(&secret, Some(&ts), body, Hex, None);
                    vec![("Stripe-Signature", format!("t={ts},v1={v1}"))]
                }
                "linear" => vec![(
                    "Linear-Signature",
                    compute_webhook_signature(&secret, None, body, Hex, None),
                )],
                _ => {
                    let stamp = format!("{message}.{ts}");
                    let v1 = compute_webhook_signature(&secret, Some(&stamp), body, Base64, None);
                    let tag = base64::engine::general_purpose::STANDARD
                        .decode(&v1)
                        .unwrap();
                    assert_eq!(tag.len(), 32);
                    vec![
                        ("webhook-id", message.clone()),
                        ("webhook-timestamp", ts.clone()),
                        ("webhook-signature", format!("v1,{v1}")),
                    ]
                }
            };
            let length = body.len().to_string();
            let mut headers = vec![
                ("Host", "127.0.0.1"),
                ("Content-Type", content_type),
                ("Content-Length", &length),
            ];
            headers.extend(signed.iter().map(|(name, value)| (*name, value.as_str())));
            let request = http_request(&format!("POST /v1/hooks/{id} HTTP/1.1"), &headers, body);
            let answer = exchange(running.addr, &request);
            // Linear counts nothing but a 200 as delivered.
            assert_eq!(status_of(&answer), 200, "{id} {content_type}: {answer}");
            expected.push((id.to_owned(), body.to_vec()));
        }
    }
    let mut stored: Vec<_> = (running.store.pending_webhooks(50).unwrap().into_iter())
        .map(|row| (row.webhook_id, row.body))
        .collect();
    stored.sort();
    expected.sort();
    assert_eq!(stored, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn address_checks_get_their_answer_and_store_nothing() {
    use crate::gateway::webhooks::compute_slack_signature;
    let running = start(MAX_PAYLOAD_BYTES_CAP as usize).await;
    let secret = WebhookSecret::new(b"test-webhook-secret").unwrap();
    running
        .gateway
        .register_endpoint(WebhookEndpoint::slack("wh", secret.clone()))
        .unwrap();
    let body = br#"{"challenge":"abc","type":"url_verification"}"#;
    let ts = (FIXED_MS / 1000).to_string();
    let good = compute_slack_signature(&secret, &ts, body);
    let forged = format!("v0={}", "0".repeat(64));
    for (signature, status) in [(good, 200), (forged, 401)] {
        let headers = [
            ("Host", "127.0.0.1"),
            ("Content-Type", "application/json"),
            ("X-Slack-Request-Timestamp", ts.as_str()),
            ("X-Slack-Signature", signature.as_str()),
            ("Content-Length", "45"),
        ];
        assert_eq!(body.len(), 45);
        let answer = exchange(
            running.addr,
            &http_request("POST /v1/hooks/wh HTTP/1.1", &headers, body),
        );
        assert_eq!(status_of(&answer), status, "{answer}");
        assert_eq!(body_of(&answer) == r#"{"challenge":"abc"}"#, status == 200);
    }

    let get = "GET /v1/hooks/wh?hub.mode=subscribe&hub.verify_token=verify-token-0001&hub.challenge=42 HTTP/1.1";
    let request = http_request(get, &[("Host", "127.0.0.1")], b"");
    assert_eq!(status_of(&exchange(running.addr, &request)), 404);
    let token = WebhookSecret::new(b"verify-token-0001").unwrap();
    running
        .store
        .set_get_challenge_token("wh", Some(&token))
        .unwrap();
    let answer = exchange(running.addr, &request);
    assert_eq!((status_of(&answer), body_of(&answer)), (200, "42"));
    assert_eq!(
        header_of(&answer, "content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert!(running.store.pending_webhooks(8).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_past_the_cap_is_told_to_come_back_and_the_place_is_freed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway = Arc::new(WebhookIngressGateway::with_store(fixed_clock(), store).unwrap());
    // A webhook of an app says where it came from.
    let app = async |ConnectInfo(from): ConnectInfo<SocketAddr>| from.ip().to_string();
    let apps = Router::new().route("/v1/apps/bridge/in", axum::routing::post(app));
    let state = super::ListenerState {
        gateway,
        max_body_bytes: 1024,
        in_flight: Arc::new(tokio::sync::Semaphore::new(1)),
    };
    let router = super::router_of(state, apps);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(super::serve_tcp(listener, router));

    let post = |expect: &'static str| {
        http_request(
            "POST /v1/hooks/wh HTTP/1.1",
            &[
                ("Host", "x"),
                ("Content-Length", "2"),
                ("X-Test", "1"),
                ("Expect", expect),
            ],
            b"",
        )
    };
    let mut slow = std::net::TcpStream::connect(addr).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    slow.write_all(&post("100-continue")).unwrap();
    // The server asks for the body once it reads it, and by then the request has its place.
    let mut go_on = [0u8; 25];
    slow.read_exact(&mut go_on).unwrap();
    assert!(go_on.starts_with(b"HTTP/1.1 100"));

    let to_app = http_request("POST /v1/apps/bridge/in HTTP/1.1", &[("Host", "x")], b"");
    for late in [&post("100-continue"), &to_app] {
        let refused = exchange(addr, late);
        assert_eq!(status_of(&refused), 503, "{refused}");
        assert_eq!(header_of(&refused, "retry-after"), Some("5"));
    }
    slow.write_all(b"{}").unwrap();
    let answer = read_response(&mut slow);
    assert_eq!(status_of(&answer), 404, "{answer}");
    assert_eq!(header_of(&answer, "connection"), Some("close"));
    let next = http_request("POST /v1/hooks/wh HTTP/1.1", &[("Host", "x")], b"");
    assert_eq!(status_of(&exchange(addr, &next)), 404);
    let taken = exchange(addr, &to_app);
    assert_eq!((status_of(&taken), body_of(&taken)), (200, "127.0.0.1"));
    assert_eq!(header_of(&taken, "connection"), Some("close"));
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_refused_before_it_is_read_is_kept_for_its_owner() {
    let running = start(4).await;
    let secret = WebhookSecret::new(b"test-webhook-secret").unwrap();
    running
        .gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret))
        .unwrap();
    for (id, headers) in [
        ("wh", [("Host", "x"), ("Content-Length", "5000")]),
        ("made-up", [("Host", "x"), ("Content-Length", "5000")]),
        ("wh", [("Host", "x"), ("X-Goat-Internal-Path", "CANARY")]),
    ] {
        let start_line = format!("POST /v1/hooks/{id} HTTP/1.1");
        exchange(running.addr, &http_request(&start_line, &headers, b""));
    }
    let rows = running.store.list_ingress_rejections("wh", 50).unwrap();
    let seen: Vec<_> = rows.iter().map(|r| (r.http_status, r.body_bytes)).collect();
    assert_eq!(seen, [(400, 0), (413, 5000)]);
    assert!(!format!("{rows:?}").contains("CANARY"));
    assert!(
        running
            .store
            .list_ingress_rejections("made-up", 50)
            .unwrap()
            .is_empty()
    );
}
