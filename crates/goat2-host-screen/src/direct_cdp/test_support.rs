//! Shared helpers for the direct backend's end-to-end tests: a tiny recording HTTP server and
//! request/outcome shortcuts against a real [DirectCdpTabPort].

use super::port::{DirectCdpConfig, DirectCdpTabPort};
use super::process;
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::ScreenBrowserPolicy;
use goat2_contracts::screen_relay::{ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabRequest};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::Instant;

pub(crate) type Hits = Arc<StdMutex<Vec<(String, Option<String>)>>>;
pub(crate) type Route = Arc<dyn Fn(&str) -> (String, Vec<(String, String)>, String) + Send + Sync>;

/// The highest port Chromium refuses with `ERR_UNSAFE_PORT` (`kRestrictedPorts` in
/// net/base/port_util.cc ends with 10080).
pub(crate) const HIGHEST_RESTRICTED_PORT: u16 = 10080;

/// A loopback listener for a test page on a port Chromium will load. A host whose ephemeral range
/// starts low (Windows with Hyper-V, WSL or Docker often hands out 1024-15000) gives out ports such
/// as 6000 or 6666 that Chromium refuses; an open there fails as `unknown lost_channel`.
pub(crate) async fn page_listener() -> TcpListener {
    for _ in 0..256 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        if listener.local_addr().unwrap().port() > HIGHEST_RESTRICTED_PORT {
            return listener;
        }
    }
    // An ephemeral range wholly at or below the restricted ports: pick high ports directly.
    use rand::Rng;
    for _ in 0..256 {
        let port: u16 = rand::rng().random_range(20_000..=60_000);
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return listener;
        }
    }
    panic!("no free loopback port above {HIGHEST_RESTRICTED_PORT}");
}

/// A tiny HTTP/1.0 server recording (path, cookie header) per request.
pub(crate) struct Server {
    pub(crate) port: u16,
    hits: Hits,
}

impl Server {
    pub(crate) async fn start(route: Route) -> Self {
        let listener = page_listener().await;
        let port = listener.local_addr().unwrap().port();
        let hits: Hits = Arc::default();
        let recorded = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let route = route.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    let mut len = 0;
                    while len < buf.len() {
                        let Ok(n) = stream.read(&mut buf[len..]).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        len += n;
                        if buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let head = String::from_utf8_lossy(&buf[..len]).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let cookie = head
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("Cookie: ")
                                .or_else(|| l.strip_prefix("cookie: "))
                        })
                        .map(str::to_owned);
                    recorded.lock().unwrap().push((path.clone(), cookie));
                    let (content_type, headers, body) = route(&path);
                    // ":hang" holds the request open without an answer (a slow page's pending request).
                    if headers.iter().any(|(name, _)| name == ":hang") {
                        std::future::pending::<()>().await;
                    }
                    // ":body-base64" answers these bytes instead of the text body (binary documents).
                    let bytes = headers
                        .iter()
                        .find(|(name, _)| name == ":body-base64")
                        .map_or_else(
                            || body.clone().into_bytes(),
                            |(_, value)| {
                                base64::Engine::decode(
                                    &base64::engine::general_purpose::STANDARD,
                                    value,
                                )
                                .unwrap()
                            },
                        );
                    // A ":status" pseudo-header sets the status line (default 200 OK).
                    let status = headers
                        .iter()
                        .find(|(name, _)| name == ":status")
                        .map_or_else(|| "200 OK".to_owned(), |(_, value)| value.clone());
                    let mut response = format!(
                        "HTTP/1.0 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        bytes.len()
                    );
                    for (name, value) in headers
                        .into_iter()
                        .filter(|(name, _)| !name.starts_with(':'))
                    {
                        response.push_str(&format!("{name}: {value}\r\n"));
                    }
                    response.push_str("\r\n");
                    let mut wire = response.into_bytes();
                    wire.extend_from_slice(&bytes);
                    let _ = stream.write_all(&wire).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { port, hits }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub(crate) fn hits(&self) -> Vec<(String, Option<String>)> {
        self.hits.lock().unwrap().clone()
    }
}

pub(crate) fn html(body: impl Into<String>) -> Route {
    let body = body.into();
    Arc::new(move |_path| html_reply(body.clone()))
}

pub(crate) fn html_reply(body: impl Into<String>) -> (String, Vec<(String, String)>, String) {
    ("text/html".to_owned(), Vec::new(), body.into())
}

pub(crate) fn browser_policy(generation: u64, blocked: &[&str]) -> ScreenBrowserPolicy {
    ScreenBrowserPolicy {
        generation,
        agent_access: true,
        blocked_browser_hosts: blocked.iter().map(|host| (*host).to_owned()).collect(),
        capture_redaction: None,
    }
}

pub(crate) fn thread() -> ScreenRelayThreadKey {
    ScreenRelayThreadKey::new("env:thread-a").unwrap()
}

pub(crate) fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

pub(crate) fn request(value: Value) -> ScreenTabRequest {
    serde_json::from_value(value).unwrap()
}

pub(crate) fn port_or_skip() -> Option<DirectCdpTabPort> {
    // GOAT2_DIRECT_CDP_TEST_BROWSER runs the suite against one explicit browser (for example a
    // chrome-headless-shell next to an installed Chrome).
    let explicit = std::env::var_os("GOAT2_DIRECT_CDP_TEST_BROWSER").map(std::path::PathBuf::from);
    if process::resolve_browser(explicit.as_deref(), None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return None;
    }
    Some(DirectCdpTabPort::new(DirectCdpConfig::for_host(
        explicit, None,
    )))
}

pub(crate) async fn send(port: &DirectCdpTabPort, value: Value) -> ScreenTabOutcome {
    send_by(port, value, soon()).await
}

/// [send] with the request's own deadline.
pub(crate) async fn send_by(
    port: &DirectCdpTabPort,
    value: Value,
    deadline: Instant,
) -> ScreenTabOutcome {
    match port.send(&thread(), request(value), deadline, &[]).await {
        TabSend::Answered(outcome) => outcome,
        other => panic!("not answered: {other:?}"),
    }
}

pub(crate) async fn answered(
    port: &DirectCdpTabPort,
    request: Value,
) -> (Option<Value>, Option<Value>) {
    ok_parts(send(port, request).await)
}

pub(crate) fn ok_parts(outcome: ScreenTabOutcome) -> (Option<Value>, Option<Value>) {
    match outcome {
        ScreenTabOutcome::Ok { tab_ref, value, .. } => (
            tab_ref.map(|r| serde_json::to_value(r).unwrap()),
            value.map(|v| v.as_value().clone()),
        ),
        other => panic!("expected ok, got {other:?}"),
    }
}

pub(crate) fn refusal(outcome: ScreenTabOutcome) -> String {
    match outcome {
        ScreenTabOutcome::Refused { reason, .. } => serde_json::to_value(reason)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned(),
        other => panic!("expected refused, got {other:?}"),
    }
}

pub(crate) async fn open(port: &DirectCdpTabPort, url: &str) -> Value {
    let (tab_ref, _) = ok_parts(send(port, json!({"op": "open", "url": url})).await);
    tab_ref.unwrap()
}

/// Polls `check` every 50 ms until it holds or 10 s pass; returns whether it held.
pub(crate) async fn eventually<F, Fut>(mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    for _ in 0..200 {
        tick.tick().await;
        if check().await {
            return true;
        }
    }
    false
}

/// Whether the tab's read_page text comes to contain `needle` (bounded poll).
pub(crate) async fn read_until(port: &DirectCdpTabPort, tab: &Value, needle: &str) -> bool {
    eventually(|| async {
        match send(port, json!({"op": "read_page", "tabRef": tab})).await {
            ScreenTabOutcome::Ok { value: Some(v), .. } => {
                v.as_value().to_string().contains(needle)
            }
            _ => false,
        }
    })
    .await
}
