//! End-to-end tests of [DirectCdpTabPort] against a real Chromium and local HTTP servers.
//! Each test skips (printing a NOT RUN line) on a machine without a browser.

use super::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use std::sync::Mutex as StdMutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

type Hits = Arc<StdMutex<Vec<(String, Option<String>)>>>;
type Route = Arc<dyn Fn(&str) -> (String, Vec<(String, String)>, String) + Send + Sync>;

/// A tiny HTTP/1.0 server recording (path, cookie header) per request.
struct Server {
    port: u16,
    hits: Hits,
}

impl Server {
    async fn start(route: Route) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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
                    let mut response = format!(
                        "HTTP/1.0 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (name, value) in headers {
                        response.push_str(&format!("{name}: {value}\r\n"));
                    }
                    response.push_str("\r\n");
                    response.push_str(&body);
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { port, hits }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn hits(&self) -> Vec<(String, Option<String>)> {
        self.hits.lock().unwrap().clone()
    }
}

fn html(body: &'static str) -> Route {
    Arc::new(move |_path| ("text/html".to_owned(), Vec::new(), body.to_owned()))
}

fn thread() -> ScreenRelayThreadKey {
    ScreenRelayThreadKey::new("env:thread-a").unwrap()
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn request(value: Value) -> ScreenTabRequest {
    serde_json::from_value(value).unwrap()
}

fn port_or_skip() -> Option<DirectCdpTabPort> {
    if process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return None;
    }
    Some(DirectCdpTabPort::new(DirectCdpConfig::for_host(None, None)))
}

async fn send(port: &DirectCdpTabPort, value: Value) -> ScreenTabOutcome {
    match port.send(&thread(), request(value), soon(), &[]).await {
        TabSend::Answered(outcome) => outcome,
        other => panic!("not answered: {other:?}"),
    }
}

fn ok_parts(outcome: ScreenTabOutcome) -> (Option<Value>, Option<Value>) {
    match outcome {
        ScreenTabOutcome::Ok { tab_ref, value, .. } => (
            tab_ref.map(|r| serde_json::to_value(r).unwrap()),
            value.map(|v| v.as_value().clone()),
        ),
        other => panic!("expected ok, got {other:?}"),
    }
}

fn refusal(outcome: ScreenTabOutcome) -> String {
    match outcome {
        ScreenTabOutcome::Refused { reason, .. } => serde_json::to_value(reason)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned(),
        other => panic!("expected refused, got {other:?}"),
    }
}

async fn open(port: &DirectCdpTabPort, url: &str) -> Value {
    let (tab_ref, _) = ok_parts(send(port, json!({"op": "open", "url": url})).await);
    tab_ref.unwrap()
}

#[cfg(target_os = "linux")]
fn group_members(pgid: u32) -> usize {
    std::fs::read_dir("/proc")
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
                .filter(|stat| {
                    let rest = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
                    let fields: Vec<&str> = rest.split_whitespace().collect();
                    fields.get(2).and_then(|f| f.parse::<u32>().ok()) == Some(pgid)
                        && fields.first() != Some(&"Z")
                })
                .count()
        })
        .unwrap_or(0)
}

#[tokio::test]
async fn open_observe_navigate_status_and_close_end_to_end() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/two" {
            "<html><head><title>Two</title></head><body><a href=\"/\">back</a></body></html>"
        } else {
            "<html><head><title>One</title></head><body><button>Go now</button><input aria-label=\"Email\"></body></html>"
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let (tab_ref, value) =
        ok_parts(send(&port, json!({"op": "open", "url": server.url("/")})).await);
    let tab_ref = tab_ref.unwrap();
    let value = value.unwrap();
    assert_eq!(value["title"], "One");
    assert_eq!(value["_verification"]["verdict"], "confirmed");
    let (_, observation) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab_ref})).await);
    let observation = observation.unwrap();
    assert_eq!(observation["ref"]["tabId"], tab_ref["tabId"]);
    let elements = observation["elements"].as_array().unwrap();
    assert!(
        elements
            .iter()
            .any(|e| e["role"] == "button" && e.to_string().contains("Go now")),
        "{observation}"
    );
    assert!(
        elements
            .iter()
            .all(|e| e.get("backendNodeId").is_some() || e.get("omitted").is_some())
    );
    let navigated = send(
        &port,
        json!({"op": "navigate", "tabRef": tab_ref, "url": server.url("/two")}),
    )
    .await;
    assert!(
        matches!(
            navigated,
            ScreenTabOutcome::Ok {
                receipt: Some(_),
                ..
            }
        ),
        "{navigated:?}"
    );
    let (_, status) = ok_parts(send(&port, json!({"op": "status", "tabRef": tab_ref})).await);
    let status = status.unwrap();
    assert_eq!(status["title"], "Two");
    assert_eq!(status["canGoBack"], true);
    let back = send(
        &port,
        json!({"op": "history", "tabRef": tab_ref, "direction": "back"}),
    )
    .await;
    assert!(matches!(back, ScreenTabOutcome::Ok { .. }), "{back:?}");
    let (_, page) = ok_parts(send(&port, json!({"op": "read_page", "tabRef": tab_ref})).await);
    assert!(page.unwrap().to_string().contains("Go now"));
    let (_, tabs) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert_eq!(tabs.unwrap()["tabs"].as_array().unwrap().len(), 1);
    assert!(matches!(
        send(&port, json!({"op": "close", "tabRef": tab_ref})).await,
        ScreenTabOutcome::Ok { .. }
    ));
    assert_eq!(
        refusal(send(&port, json!({"op": "status", "tabRef": tab_ref})).await),
        "tab_closed"
    );
    // Another thread's ref is never served.
    let mut foreign = tab_ref.clone();
    foreign["threadId"] = json!("env:other");
    assert_eq!(
        refusal(send(&port, json!({"op": "status", "tabRef": foreign})).await),
        "not_owner"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn egress_guard_blocks_metadata_private_and_public_to_loopback() {
    let Some(port) = port_or_skip() else { return };
    let target = Server::start(html("<html><body>secret admin</body></html>")).await;
    for url in [
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/",
        "http://metadata.google.internal/",
        "file:///etc/passwd",
    ] {
        assert_eq!(
            refusal(send(&port, json!({"op": "open", "url": url})).await),
            "params_not_allowed",
            "{url}"
        );
    }
    // A non-loopback page (data:) must not reach a loopback service by subresource or fetch.
    let page = format!(
        "data:text/html,<img src=\"{0}\"><script>fetch(\"{0}?fetch\").catch(()=>{{}})</script><p>data page</p>",
        target.url("/probe")
    );
    let tab = open(&port, &page).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        target.hits().is_empty(),
        "loopback reached: {:?}",
        target.hits()
    );
    // Navigating that tab to a metadata address is refused as well.
    let refused_nav = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": "http://169.254.169.254/"}),
    )
    .await;
    assert_eq!(refusal(refused_nav), "params_not_allowed");
    port.shutdown().await;
}

#[tokio::test]
async fn incognito_tabs_do_not_share_cookies_and_popups_are_closed() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let headers = if path == "/set" {
            vec![("Set-Cookie".to_owned(), "sid=abc123; Path=/".to_owned())]
        } else {
            Vec::new()
        };
        let body = if path == "/popup" {
            "<html><body><script>window.open('/child')</script>opener</body></html>"
        } else {
            "<html><body>page</body></html>"
        };
        ("text/html".to_owned(), headers, body.to_owned())
    }))
    .await;
    open(&port, &server.url("/set")).await;
    open(&port, &server.url("/shared")).await;
    let incognito = send(
        &port,
        json!({"op": "open_with_profile", "url": server.url("/private"), "profile": {"incognito": true}}),
    )
    .await;
    assert!(
        matches!(incognito, ScreenTabOutcome::Ok { .. }),
        "{incognito:?}"
    );
    let cookie_of = |path: &str| {
        server
            .hits()
            .into_iter()
            .find(|(p, _)| p == path)
            .and_then(|(_, c)| c)
    };
    assert_eq!(cookie_of("/shared").as_deref(), Some("sid=abc123"));
    assert_eq!(cookie_of("/private"), None);
    // A named profile is not served by the headless backend.
    let named = send(
        &port,
        json!({"op": "open_with_profile", "url": server.url("/"), "profile": {"profileId": "work"}}),
    )
    .await;
    assert!(
        matches!(named, ScreenTabOutcome::Refused { .. }),
        "{named:?}"
    );
    open(&port, &server.url("/popup")).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let (_, tabs) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert_eq!(tabs.unwrap()["tabs"].as_array().unwrap().len(), 4);
    assert!(
        !server.hits().iter().any(|(p, _)| p == "/child"),
        "popup loaded"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn screenshots_mask_password_fields_in_rust() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        "<html><body style=\"margin:0;background:#fff\">\
         <input type=\"password\" value=\"hunter2hunter2\" style=\"position:absolute;left:20px;top:20px;width:300px;height:40px;background:#fff;border:0;color:#000;font-size:30px\">\
         <p style=\"position:absolute;left:20px;top:200px\">plain words</p></body></html>",
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let shot = shot.unwrap();
    assert_eq!(shot["mimeType"], "image/png");
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!((image.width(), image.height()), (1440, 900));
    // Inside the password box: the mask color; far from anything: the white page.
    assert_eq!(image.get_pixel(150, 40).0, [128, 128, 128, 255]);
    assert_eq!(image.get_pixel(1000, 600).0, [255, 255, 255, 255]);
    assert_eq!(
        refusal(send(&port, json!({"op": "screenshot", "tabRef": tab, "region": {"x": 0, "y": 0, "width": 10, "height": 10}})).await),
        "unsupported_op"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn policy_changes_close_tabs_and_refuse_blocked_hosts() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body>ok</body></html>")).await;
    let tab = open(&port, &server.url("/")).await;
    port.set_browser_policy(ScreenBrowserPolicy {
        generation: 1,
        agent_access: true,
        blocked_browser_hosts: vec!["127.0.0.1".to_owned()],
    })
    .await;
    assert_eq!(
        refusal(send(&port, json!({"op": "status", "tabRef": tab})).await),
        "tab_closed"
    );
    assert_eq!(
        refusal(send(&port, json!({"op": "open", "url": server.url("/again")})).await),
        "blocked_host"
    );
    port.set_browser_policy(ScreenBrowserPolicy {
        generation: 2,
        agent_access: false,
        blocked_browser_hosts: Vec::new(),
    })
    .await;
    assert_eq!(
        refusal(send(&port, json!({"op": "list_tabs"})).await),
        "blocked_host"
    );
    // An older generation never replaces a newer policy.
    port.set_browser_policy(ScreenBrowserPolicy {
        generation: 1,
        agent_access: true,
        blocked_browser_hosts: Vec::new(),
    })
    .await;
    assert!(!port.browser_policy().agent_access);
    port.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn shutdown_leaves_no_browser_processes() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body>bye</body></html>")).await;
    open(&port, &server.url("/")).await;
    let pgid = port.browser_pid().await.unwrap();
    assert!(group_members(pgid) >= 1);
    port.shutdown().await;
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while group_members(pgid) > 0 && std::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(group_members(pgid), 0);
    assert!(matches!(
        port.send(&thread(), request(json!({"op": "list_tabs"})), soon(), &[])
            .await,
        TabSend::Unavailable
    ));
}
