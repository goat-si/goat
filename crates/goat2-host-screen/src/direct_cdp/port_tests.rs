//! End-to-end tests of [DirectCdpTabPort] against a real Chromium and local HTTP servers.
//! Each test skips (printing a NOT RUN line) on a machine without a browser.

use super::*;
use crate::direct_cdp::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;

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
        "data:text/html,<script>let n=0;const done=()=>{{if(++n===2)document.title='blocked'}};const i=new Image();i.onerror=done;i.onload=done;i.src=\"{0}\";fetch(\"{0}?fetch\").then(done,done)</script><p>data page</p>",
        target.url("/probe")
    );
    let tab = open(&port, &page).await;
    // Both requests settled (failed) in the page before the server is checked.
    let settled = eventually(|| async {
        matches!(send(&port, json!({"op": "status", "tabRef": tab})).await,
            ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == "blocked")
    })
    .await;
    assert!(settled, "the data page never finished its requests");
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
async fn incognito_tabs_do_not_share_cookies_and_popups_are_adopted() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let headers = if path == "/set" {
            vec![("Set-Cookie".to_owned(), "sid=abc123; Path=/".to_owned())]
        } else {
            Vec::new()
        };
        let body = if path == "/popup" {
            "<html><body><script>window.open('/child');document.title='opened'</script>opener</body></html>"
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
    let opener = open(&port, &server.url("/popup")).await;
    let opened = eventually(|| async {
        matches!(send(&port, json!({"op": "status", "tabRef": opener})).await,
            ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == "opened")
    })
    .await;
    assert!(opened);
    // The popup is adopted as the opener's managed tab and loads under the guard.
    let opener_id = opener["tabId"].as_str().unwrap().to_owned();
    let adopted = eventually(|| async {
        let (_, tabs) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
        tabs.unwrap()["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["tabId"] == format!("{opener_id}:popup:1"))
    })
    .await;
    assert!(adopted);
    assert!(eventually(|| async { server.hits().iter().any(|(p, _)| p == "/child") }).await);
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
    // A region starting inside the masked field holds only the mask.
    let region = json!({"x": 145, "y": 35, "width": 10, "height": 10});
    let (_, cut) = ok_parts(
        send(
            &port,
            json!({"op": "screenshot", "tabRef": tab, "region": region}),
        )
        .await,
    );
    let cut = base64::engine::general_purpose::STANDARD
        .decode(cut.unwrap()["base64"].as_str().unwrap())
        .unwrap();
    let cut = image::load_from_memory(&cut).unwrap().to_rgba8();
    assert_eq!(cut.dimensions(), (10, 10));
    assert!(cut.pixels().all(|p| p.0 == [128, 128, 128, 255]));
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
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    for _ in 0..200 {
        if group_members(pgid) == 0 {
            break;
        }
        tick.tick().await;
    }
    assert_eq!(group_members(pgid), 0);
    assert!(matches!(
        port.send(&thread(), request(json!({"op": "list_tabs"})), soon(), &[])
            .await,
        TabSend::Unavailable
    ));
}

#[tokio::test]
async fn a_close_whose_live_grant_ended_never_starts_and_the_tab_stays_open() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_: &str| {
        (
            "text/html".to_owned(),
            Vec::new(),
            "<html><head><title>One</title></head><body>one</body></html>".to_owned(),
        )
    }))
    .await;
    let (tab_ref, _) = ok_parts(send(&port, json!({"op": "open", "url": server.url("/")})).await);
    let tab_ref = tab_ref.unwrap();
    // A person's live-view close whose caller lost its grant while it waited for the tab.
    let revoked = crate::screen::admission::Admission::new(Arc::new(|| false));
    let refused = revoked
        .scope(send(&port, json!({"op": "close", "tabRef": tab_ref})))
        .await;
    assert_eq!(refusal(refused), "not_authorized");
    let (_, tabs) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert_eq!(
        tabs.unwrap()["tabs"].as_array().unwrap().len(),
        1,
        "the tab stays open"
    );
    // With the grant still held the close runs (and the tab is gone).
    let allowed = crate::screen::admission::Admission::new(Arc::new(|| true));
    let closed = allowed
        .scope(send(&port, json!({"op": "close", "tabRef": tab_ref})))
        .await;
    assert!(matches!(closed, ScreenTabOutcome::Ok { .. }), "{closed:?}");
    assert_eq!(
        refusal(send(&port, json!({"op": "status", "tabRef": tab_ref})).await),
        "tab_closed"
    );
    port.shutdown().await;
}
