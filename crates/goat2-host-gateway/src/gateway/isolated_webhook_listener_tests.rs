use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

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
    let router = isolated_webhook_router(Arc::clone(&gateway), cap);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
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
    let router = isolated_webhook_router(gateway, MAX_PAYLOAD_BYTES_CAP as usize);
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
