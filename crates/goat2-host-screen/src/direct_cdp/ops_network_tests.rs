use super::*;
use crate::direct_cdp::events::handle_transport_event;
use crate::direct_cdp::network_record::scrub_preview;
use crate::direct_cdp::security_fetch_webauthn_tests::{
    RecordingTransport, insert_tab, make_test_browser,
};
use crate::direct_cdp::test_support::*;
use crate::direct_cdp::transport::TransportEvent;
use futures_util::{SinkExt as _, StreamExt as _};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn a_known_value_cut_off_at_the_end_of_a_preview_is_masked() {
    let secret = format!("cookie-value-{}", "z".repeat(600));
    let mask = ReplyMask::new(&DynamicSecrets::of_values(&[&secret, "abc"]));
    let payload = format!("{} {secret}", "x".repeat(200));
    let preview = scrub_preview(&payload);
    assert!(preview.cut && preview.text.contains("cookie-value-"));
    let shown = mask.preview(&preview);
    assert!(!shown.contains("cookie"), "{shown}");
    assert!(shown.starts_with("xxxx"));
    // The same value as a JSON string, where a quote in it is escaped.
    let quoted = format!("a\"b-{}", "q".repeat(600));
    let mask = ReplyMask::new(&DynamicSecrets::of_values(&[&quoted]));
    let payload = serde_json::to_string(&json!({"m": quoted})).unwrap();
    let shown = mask.preview(&scrub_preview(&payload));
    assert!(!shown.contains("b-qqqq"), "{shown}");
    // Whole short frames are only masked where the value is.
    let mask = ReplyMask::new(&DynamicSecrets::of_values(&["hello-world"]));
    assert_eq!(mask.preview(&scrub_preview("say hell")), "say hell");
}

#[test]
fn a_reply_masks_a_session_cookie_and_keeps_the_word_a_preference_cookie_holds() {
    let mask = ReplyMask::new(&DynamicSecrets::of_cookies(&[
        ("language", "english"),
        ("sid", "cookie-secret-1"),
    ]));
    assert_eq!(
        mask.text("https://shop.example/english/cookie-secret-1/list"),
        "https://shop.example/english/[REDACTED]/list"
    );
    // The end of a cut preview is judged by the same rule.
    let cut = |end: &str| {
        mask.preview(&scrub_preview(&format!(
            "{} {end}{}",
            "x".repeat(200),
            "-".repeat(600)
        )))
    };
    assert!(cut("english").contains("english"));
    assert!(!cut("cookie-secret-1").contains("cookie-secret-1"));
}

#[test]
fn id_like_path_segments_are_one_endpoint() {
    for (path, wanted) in [
        ("/users/42/posts", "/users/:id/posts"),
        ("/o/0b7d9f1e-1c2d-4e5f-8a9b-0c1d2e3f4a5b", "/o/:id"),
        ("/blob/deadbeefdeadbeef", "/blob/:id"),
        ("/k/abcdefghijklmnopqrstuvwx", "/k/:id"),
        ("/api/v2/search", "/api/v2/search"),
        ("/", "/"),
    ] {
        assert_eq!(endpoint_path(path), wanted);
    }
}

#[test]
fn replies_drop_the_oldest_entries_until_they_fit() {
    let entries: Vec<Value> = (0..200)
        .map(|n| json!({"seq": n, "url": "u".repeat(100_000)}))
        .collect();
    let reply = fit(entries, |e, cut| json!({"entries": e, "truncated": cut}));
    assert_eq!(reply["value"]["truncated"], true);
    let kept = reply["value"]["entries"].as_array().unwrap();
    assert!(!kept.is_empty() && kept.len() < 200);
    assert_eq!(kept.last().unwrap()["seq"], 199);
    assert!(fits_value_budget(&reply["value"]));
}

const PAGE: &str = r#"<html><head><title>Shop</title></head><body>
<input type="password" id="pw" value="hunter2-field"><script>
localStorage.setItem('cart', 'secret-cart-value');
sessionStorage.setItem('cache:4532015112830366-Kq2LmZpWv7', '1');
window.done = (async () => {
  await fetch('/api/user/42?token=query-secret');
  await fetch('/api/user/43');
  await fetch('/missing').catch(() => 0);
  await fetch('/path/cookie-secret-1/x');
  const ws = new WebSocket('ws://127.0.0.1:WSPORT/feed?ticket=ws-secret');
  await new Promise((r) => { ws.onopen = r; });
  ws.send(JSON.stringify({password: 'typed-secret', note: 'hello', field: document.getElementById('pw').value}));
  await new Promise((r) => { ws.onmessage = r; });
  window.ready = true;
})();
</script></body></html>"#;

#[tokio::test]
async fn reads_of_a_real_page_are_filtered_and_hold_no_secret() {
    let Some(port) = port_or_skip() else { return };
    let sockets = page_listener().await;
    let page = PAGE.replace("WSPORT", &sockets.local_addr().unwrap().port().to_string());
    tokio::spawn(async move {
        let (stream, _) = sockets.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let _ = ws.next().await;
        let _ = ws.send(Message::text("echo cookie-secret-1")).await;
        while ws.next().await.is_some() {}
    });
    let server = Server::start(Arc::new(move |path| {
        let set_cookie = |pair: &str| ("Set-Cookie".to_owned(), pair.to_owned());
        // The second value holds a number that passes the card check.
        let cookies = vec![
            set_cookie("sid=cookie-secret-1"),
            set_cookie("session_id=4532015112830366-Kq2LmZpWv7"),
        ];
        match path {
            "/" => ("text/html".to_owned(), cookies, page.clone()),
            "/missing" => {
                let status = (":status".to_owned(), "404 Not Found".to_owned());
                ("text/plain".to_owned(), vec![status], "no".to_owned())
            }
            _ => (
                "application/json".to_owned(),
                Vec::new(),
                r#"{"body":"body-secret"}"#.to_owned(),
            ),
        }
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let ready = json!({"op": "wait_for_function", "tabRef": tab, "expression": "window.ready === true", "timeoutMs": 15000});
    assert_eq!(ok_parts(send(&port, ready).await).1.unwrap()["met"], true);
    let read = |op: &str, query: Value| {
        let mut request = json!({"op": op, "tabRef": tab});
        if op != "analyze" {
            request["query"] = query;
        }
        let reply = send(&port, request);
        async { ok_parts(reply.await).1.unwrap() }
    };

    let failed = read("network", json!({"failedOnly": true, "url": "/missing"})).await;
    assert_eq!(failed["matched"], 1, "{failed}");
    let entry = &failed["entries"][0];
    assert_eq!(
        (&entry["status"], &entry["resourceType"]),
        (&json!(404), &json!("fetch"))
    );
    let newest = read(
        "network",
        json!({"url": "/api/", "method": "get", "limit": 1}),
    )
    .await;
    assert_eq!(
        (
            &newest["matched"],
            newest["entries"].as_array().unwrap().len()
        ),
        (&json!(2), 1)
    );
    assert!(
        newest["entries"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with("/api/user/43")
    );
    // A filter for a masked value finds nothing: it cannot be used to guess one.
    let guess = read("network", json!({"url": "cookie-secret"})).await;
    assert_eq!(guess["matched"], 0);

    let sent = read("ws_frames", json!({"direction": "sent"})).await;
    let preview = sent["entries"][0]["preview"].as_str().unwrap();
    assert!(preview.contains("hello"), "{preview}");
    let received = read("ws_frames", json!({"direction": "received"})).await;
    assert!(
        received["entries"][0]["preview"]
            .as_str()
            .unwrap()
            .starts_with("echo ")
    );

    let har = read("export_har", json!({"url": "/api/"})).await;
    let entry = &har["har"]["log"]["entries"][0];
    assert_eq!(har["har"]["log"]["version"], "1.2");
    assert_eq!(
        entry["request"]["queryString"],
        json!([{"name": "token", "value": ""}])
    );
    assert_eq!(entry["response"]["status"], 200);
    assert_eq!(
        (&entry["request"]["cookies"], &entry["response"]["cookies"]),
        (&json!([]), &json!([]))
    );

    let analysis = read("analyze", json!({})).await;
    assert_eq!(analysis["page"]["title"], "Shop");
    let rest = analysis["endpoints"]["rest"][0]["paths"]
        .as_array()
        .unwrap();
    let user = rest.iter().find(|p| p["path"] == "/api/user/:id").unwrap();
    assert_eq!(
        (&user["count"], &user["methods"]),
        (&json!(2), &json!(["GET"]))
    );
    assert_eq!(analysis["storageKeys"]["local"]["keys"], json!(["cart"]));
    let session = &analysis["storageKeys"]["session"]["keys"];
    assert_eq!(session, &json!(["cache:[REDACTED]"]));
    assert_eq!(analysis["failures"]["count"], 1);
    assert_eq!(analysis["endpoints"]["websocket"][0]["sent"], 1);

    let everything = [
        read("network", json!({"limit": 200})).await,
        read("ws_frames", json!({"limit": 200})).await,
        read("export_har", json!({})).await,
        analysis,
    ];
    for reply in everything {
        let reply = reply.to_string();
        for secret in [
            "query-secret",
            "cookie-secret",
            "ws-secret",
            "typed-secret",
            "hunter2-field",
            "body-secret",
            "secret-cart-value",
            "Kq2LmZpWv7",
        ] {
            assert!(!reply.contains(secret), "{secret}: {reply}");
        }
    }
    port.shutdown().await;
}

/// The extension drops an attached Chrome tab's network events until the host asks for them: every read
/// and every networkIdle wait asks first, and none answers when that fails.
#[tokio::test]
async fn an_attached_tab_is_asked_for_its_network_events_before_it_is_read() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    browser.with_tab("tab-1", |t| t.external_tab_id = Some(7));
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: "tab-1".to_owned(),
        session_id: "sess-1".to_owned(),
        external_tab_id: Some(7),
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + std::time::Duration::from_secs(20),
        frame: None,
    };
    ensure_recording(&handle, RECORD_BUDGET).await.unwrap();
    let (target, method, params) = transport.recorded().pop().unwrap();
    assert_eq!(target, CdpTarget::chrome_tab(7, None));
    assert_eq!(method, "Network.enable");
    assert_eq!(params["maxTotalBufferSize"], 0);
    assert!(
        browser
            .with_tab("tab-1", |t| t.network.recorded_since())
            .flatten()
            .is_some()
    );

    let fail = "Network.enable".to_owned();
    transport.fail_methods.lock().unwrap().push(fail);
    let request = |value: Value| value.as_object().unwrap().clone();
    for op in ["network", "ws_frames", "export_har", "analyze"] {
        let reply = run(&handle, op, &request(json!({"query": {}}))).await;
        assert_eq!(reply, refused("unavailable"), "{op}");
    }
    let idle = request(json!({"condition": {"loadState": "networkIdle"}, "timeoutMs": 1000}));
    for op in ["wait_for", "verify_state"] {
        let reply = crate::direct_cdp::ops_wait::run(&handle, op, &idle).await;
        assert_eq!(reply, refused("unavailable"), "{op}");
    }
}

/// An attached tab's status says "loading" for pushState and for frames too: only a new document ends the
/// requests of the old one, and that is also when a page the agent navigated to starts to be recorded.
#[tokio::test]
async fn only_a_new_document_ends_the_open_requests_of_an_attached_tab() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    browser.with_tab("tab-1", |t| {
        t.external_tab_id = Some(7);
        t.main_frame_id = "main".to_owned();
    });
    let event = |method: &str, params: Value| {
        handle_transport_event(
            &browser,
            TransportEvent::Cdp {
                target: CdpTarget::chrome_tab(7, None),
                method: method.to_owned(),
                params,
            },
        );
    };
    let quiet_later = || {
        let later = Instant::now() + Duration::from_secs(60);
        browser.with_tab("tab-1", |t| t.network.is_quiet(later)) == Some(true)
    };
    event(
        "Network.requestWillBeSent",
        json!({"requestId": "r", "loaderId": "doc-1", "documentURL": "https://app.example/", "frameId": "F",
            "type": "Fetch", "request": {"url": "https://app.example/slow", "method": "GET", "headers": {}}}),
    );
    for status in ["loading", "complete"] {
        handle_transport_event(
            &browser,
            TransportEvent::TabUpdated {
                external_tab_id: 7,
                url: Some("https://app.example/pushed".to_owned()),
                title: None,
                status: Some(status.to_owned()),
                discarded: false,
                minimized: Some(false),
            },
        );
    }
    let child = json!({"frame": {"id": "C", "parentId": "F", "loaderId": "doc-c", "url": "https://app.example/c"}});
    event("Page.frameNavigated", child);
    assert!(!quiet_later(), "the request of this document is still open");

    // Leaving the page is not held up by a command a hung page would never answer.
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: "tab-1".to_owned(),
        session_id: "sess-1".to_owned(),
        external_tab_id: Some(7),
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + Duration::from_secs(20),
        frame: None,
    };
    crate::direct_cdp::ops_routes::prepare_attached(&handle, "navigate").await;
    let asked = || {
        let calls = transport.recorded();
        calls
            .iter()
            .filter(|(_, m, _)| m == "Network.enable")
            .count()
    };
    assert_eq!(asked(), 0);
    let next =
        json!({"frame": {"id": "F", "loaderId": "doc-2", "url": "https://app.example/next"}});
    event("Page.frameNavigated", next);
    assert!(quiet_later());
    assert!(eventually(|| async { asked() == 1 }).await);
}
