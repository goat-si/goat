//! Popup adoption: a page's window.open becomes a managed `<root>:popup:<n>` tab in its opener's
//! context, guarded like any tab (tabPopups.ts / tabManager.ts registerPopupPage parity).

use super::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::sync::Arc;

fn tabs(value: Option<Value>) -> Vec<Value> {
    value.unwrap()["tabs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn popups_of(port: &super::DirectCdpTabPort, opener: &str) -> Vec<Value> {
    let (_, listed) = ok_parts(send(port, json!({"op": "list_tabs"})).await);
    tabs(listed)
        .into_iter()
        .filter(|t| {
            t["tabId"]
                .as_str()
                .is_some_and(|id| id.starts_with(&format!("{opener}:popup:")))
        })
        .collect()
}

/// The opener's popups once at least `count` are listed (bounded poll, 10 s).
async fn wait_popups(port: &super::DirectCdpTabPort, opener: &str, count: usize) -> Vec<Value> {
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(50));
    let mut found = Vec::new();
    for _ in 0..200 {
        tick.tick().await;
        found = popups_of(port, opener).await;
        if found.len() >= count {
            break;
        }
    }
    found
}

#[tokio::test]
async fn window_open_becomes_a_managed_popup_tab() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/opener" {
            "<html><body><script>window.open('/child?code=s3cret#frag');document.title='opened'</script>opener</body></html>"
        } else if path.starts_with("/child") {
            "<html><head><title>Child</title></head><body>child page<script>window.open('/grandchild')</script></body></html>"
        } else {
            "<html><head><title>Grand</title></head><body>grandchild page</body></html>"
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let opener = open(&port, &server.url("/opener")).await;
    let opener_id = opener["tabId"].as_str().unwrap().to_owned();
    let found = wait_popups(&port, &opener_id, 2).await;
    assert_eq!(found.len(), 2, "{found:?}");
    let first = found
        .iter()
        .find(|t| t["tabId"] == format!("{opener_id}:popup:1"))
        .unwrap_or_else(|| panic!("{found:?}"))
        .clone();
    // A popup of a popup counts against the root opener.
    assert!(
        found
            .iter()
            .any(|t| t["tabId"] == format!("{opener_id}:popup:2")),
        "{found:?}"
    );
    assert_eq!(first["isPopup"], true);
    assert_eq!(first["openerTabId"], opener_id.as_str());
    // The popup's URL loses its query and fragment (OAuth codes, state).
    let url = first["url"].as_str().unwrap();
    assert!(url.ends_with("/child") && !url.contains("s3cret"), "{url}");
    let selected = send(&port, json!({"op": "select_tab", "tabId": first["tabId"]})).await;
    let (Some(popup), _) = ok_parts(selected) else {
        panic!("no tabRef")
    };
    assert!(read_until(&port, &popup, "child page").await);
    // The opener keeps working.
    assert!(matches!(
        send(&port, json!({"op": "status", "tabRef": opener})).await,
        ScreenTabOutcome::Ok { .. }
    ));
    ok_parts(send(&port, json!({"op": "close", "tabRef": popup})).await);
    port.shutdown().await;
}

#[tokio::test]
async fn popups_stay_guarded_and_in_their_opener_context() {
    let Some(port) = port_or_skip() else { return };
    // A second server the popup must never reach: localhost is not the loopback address the agent opened.
    let forbidden = Server::start(html("<html><body>forbidden</body></html>")).await;
    let target = format!("http://localhost:{}/steal", forbidden.port);
    let page = Box::leak(
        format!("<html><body><script>window.open('{target}');document.title='opened'</script>opener</body></html>")
            .into_boxed_str(),
    );
    let server = Server::start(Arc::new(move |path: &str| {
        let headers = if path == "/set" {
            vec![("Set-Cookie".to_owned(), "sid=shared1; Path=/".to_owned())]
        } else {
            Vec::new()
        };
        let body = match path {
            "/blocked" => page.to_owned(),
            "/private" => {
                "<html><body><script>window.open('/private-child')</script>private</body></html>"
                    .to_owned()
            }
            _ => "<html><body>page</body></html>".to_owned(),
        };
        ("text/html".to_owned(), headers, body)
    }))
    .await;
    open(&port, &server.url("/set")).await;
    let opener = open(&port, &server.url("/blocked")).await;
    let opened = eventually(|| async {
        matches!(send(&port, json!({"op": "status", "tabRef": opener})).await,
            ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == "opened")
    })
    .await;
    assert!(opened, "the opener stopped answering");
    // Incognito: the popup of an incognito tab shares nothing with the thread's context.
    let incognito = send(
        &port,
        json!({"op": "open_with_profile", "url": server.url("/private"), "profile": {"incognito": true}}),
    )
    .await;
    let (Some(incognito), _) = ok_parts(incognito) else {
        panic!("no tabRef")
    };
    let private_id = incognito["tabId"].as_str().unwrap().to_owned();
    let found = wait_popups(&port, &private_id, 1).await;
    assert!(!found.is_empty(), "the incognito tab has no popup");
    let child_cookie =
        eventually(|| async { server.hits().iter().any(|(p, _)| p == "/private-child") }).await;
    assert!(child_cookie, "the incognito popup never loaded");
    let cookie = server
        .hits()
        .into_iter()
        .find(|(p, _)| p == "/private-child")
        .and_then(|(_, c)| c);
    assert_eq!(cookie, None);
    // The forbidden server never saw a request, and the opener still answers.
    assert!(forbidden.hits().is_empty(), "{:?}", forbidden.hits());
    assert!(matches!(
        send(&port, json!({"op": "status", "tabRef": opener})).await,
        ScreenTabOutcome::Ok { .. }
    ));
    port.shutdown().await;
}

/// The thread's tabs once one shows `path` (bounded poll, 10 s).
async fn wait_tab_at(port: &super::DirectCdpTabPort, path: &str) -> Option<Value> {
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(50));
    for _ in 0..200 {
        tick.tick().await;
        let (_, listed) = ok_parts(send(port, json!({"op": "list_tabs"})).await);
        let found = tabs(listed)
            .into_iter()
            .find(|t| t["url"].as_str().is_some_and(|u| u.ends_with(path)));
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Chromium gives an ordinary `target="_blank"` link no opener. Its page is still a tab the agent can use.
#[tokio::test]
async fn a_blank_target_link_without_an_opener_becomes_a_tab() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/links" {
            r#"<html><body><a id="go" target="_blank" href="/linked">Open</a></body></html>"#
        } else {
            "<html><head><title>Linked</title></head><body>linked page</body></html>"
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let first = open(&port, &server.url("/links")).await;
    ok_parts(send(&port, json!({"op": "click", "tabRef": first, "target": {"kind": "selector", "selector": "#go"}})).await);
    let linked = wait_tab_at(&port, "/linked")
        .await
        .unwrap_or_else(|| panic!("the linked page never became a tab"));
    let (Some(tab), _) =
        ok_parts(send(&port, json!({"op": "select_tab", "tabId": linked["tabId"]})).await)
    else {
        panic!("no tabRef")
    };
    assert!(read_until(&port, &tab, "linked page").await);
    // The browser goes on opening its own tabs, and each open answers its own page.
    let next = open(&port, &server.url("/linked?again")).await;
    assert_ne!(next["tabId"], linked["tabId"]);
    port.shutdown().await;
}

/// The page runs as soon as its setup is sent, so its very first request must already meet the guard.
#[tokio::test]
async fn a_blank_target_link_is_guarded_from_its_first_request() {
    let Some(port) = port_or_skip() else { return };
    let forbidden = Server::start(html("<html><body>forbidden</body></html>")).await;
    let page = format!(
        r#"<html><body><a id="bad" target="_blank" href="http://localhost:{}/steal">Bad</a><a id="good" target="_blank" href="/fine">Good</a></body></html>"#,
        forbidden.port
    );
    let server = Server::start(Arc::new(move |path: &str| {
        let body = if path == "/links" {
            page.clone()
        } else {
            "<html><body>fine page</body></html>".to_owned()
        };
        ("text/html".to_owned(), Vec::new(), body)
    }))
    .await;
    let tab = open(&port, &server.url("/links")).await;
    for selector in ["#bad", "#good"] {
        ok_parts(send(&port, json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": selector}})).await);
    }
    // The allowed link, clicked second, has loaded: the blocked one had its chance.
    assert!(wait_tab_at(&port, "/fine").await.is_some());
    assert!(forbidden.hits().is_empty(), "{:?}", forbidden.hits());
    port.shutdown().await;
}

/// A link's page that attaches while GOAT creates a tab is adopted, and the created tab stays the one opened.
#[tokio::test]
async fn links_opened_while_a_tab_is_being_created_are_adopted_too() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/burst" {
            r#"<html><body>burst<script>let n = 0; const t = setInterval(() => { const a = document.createElement('a'); a.target = '_blank'; a.href = '/burst-' + n; a.click(); if (++n === 2) clearInterval(t); }, 30);</script></body></html>"#.to_owned()
        } else {
            format!("<html><body>page {path}</body></html>")
        };
        ("text/html".to_owned(), Vec::new(), body)
    }))
    .await;
    open(&port, &server.url("/burst")).await;
    let opened = open(&port, &server.url("/mine")).await;
    assert!(read_until(&port, &opened, "page /mine").await);
    for path in ["/burst-0", "/burst-1"] {
        assert!(wait_tab_at(&port, path).await.is_some(), "{path} is no tab");
    }
    port.shutdown().await;
}

#[tokio::test]
async fn simultaneous_popups_respect_the_tab_limit() {
    if super::process::resolve_browser(
        std::env::var_os("GOAT2_DIRECT_CDP_TEST_BROWSER")
            .map(std::path::PathBuf::from)
            .as_deref(),
        None,
    )
    .is_none()
    {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let mut config = super::DirectCdpConfig::for_host(
        std::env::var_os("GOAT2_DIRECT_CDP_TEST_BROWSER").map(std::path::PathBuf::from),
        None,
    );
    config.max_tabs_per_thread = 3;
    let port = super::DirectCdpTabPort::new(config);
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/burst" {
            "<html><body><script>for (var i = 0; i < 6; i++) window.open('/p' + i);document.title='burst'</script>burst</body></html>"
        } else {
            "<html><body>popup</body></html>"
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let opener = open(&port, &server.url("/burst")).await;
    let opener_id = opener["tabId"].as_str().unwrap().to_owned();
    // Wait until the burst settled (two popups fit next to the opener), then a little longer.
    let settled = wait_popups(&port, &opener_id, 2).await;
    assert_eq!(settled.len(), 2, "{settled:?}");
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(100));
    for _ in 0..10 {
        tick.tick().await;
        let (_, listed) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
        let count = tabs(listed).len();
        assert!(count <= 3, "{count} tabs open past the limit of 3");
    }
    port.shutdown().await;
}
