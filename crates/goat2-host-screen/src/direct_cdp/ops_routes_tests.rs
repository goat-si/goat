use super::*;
use crate::direct_cdp::events::handle_transport_event;
use crate::direct_cdp::security_fetch_webauthn_tests::{
    RecordingTransport, insert_tab, make_test_browser,
};
use crate::direct_cdp::test_support::*;
use crate::direct_cdp::transport::TransportEvent;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[test]
fn globs_follow_the_browsers_url_patterns() {
    for (pattern, url, wanted) in [
        ("*", "https://a.example/x", true),
        ("*/api/user", "https://a.example/api/user", true),
        ("*/api/user", "https://a.example/api/user/1", false),
        ("*/api/*", "https://a.example/v/api/1/2", true),
        ("https://a.example/?", "https://a.example/x", true),
        ("https://a.example/?", "https://a.example/", false),
        (r"*\?q=1", "https://a.example/s?q=1", true),
        (r"*\?q=1", "https://a.example/sXq=1", false),
        ("*a*a*b", "https://aaaaaaaaaaaaaaaaaaaaaaaa", false),
        ("", "https://a.example/", false),
    ] {
        assert_eq!(
            RouteGlob::new(pattern).matches(url),
            wanted,
            "{pattern} {url}"
        );
    }
}

#[test]
fn sign_in_and_payment_hosts_and_their_parents_are_untouchable() {
    for url in [
        "https://accounts.google.com/x",
        "https://google.com/",
        "https://js.stripe.com/v3",
        "https://stripe.com./",
        "not a url",
    ] {
        assert!(is_untouchable(url), "{url}");
    }
    for url in [
        "https://app.example/",
        "http://127.0.0.1:8080/",
        "http://localhost/",
    ] {
        assert!(!is_untouchable(url), "{url}");
    }
    assert!(!is_untouchable_page("about:blank"));
}

fn spec(value: Value) -> ScreenTabRouteSpec {
    serde_json::from_value(value).unwrap()
}

#[test]
fn the_newest_route_wins_and_times_run_out() {
    let mut routes = TabRoutes::default();
    let expires = Instant::now();
    routes.add(
        spec(json!({"pattern": "*", "action": {"kind": "abort"}})),
        expires,
    );
    routes.add(
        spec(json!({"pattern": "*/api", "action": {"kind": "delay", "ms": 5}, "times": 2})),
        expires,
    );
    let mut kinds = Vec::new();
    for _ in 0..3 {
        kinds.push(match routes.take_match("https://a.example/api") {
            Some(ScreenTabRouteAction::Delay { .. }) => "delay",
            Some(ScreenTabRouteAction::Abort { .. }) => "abort",
            _ => "none",
        });
    }
    assert_eq!(kinds, ["delay", "delay", "abort"]);
    assert_eq!(routes.len(), 1);
}

#[test]
fn commands_name_the_browsers_reasons_and_merge_headers() {
    let params = json!({"requestId": "r", "request": {"headers": {"Accept": "a", "X-Old": "1", "X-Keep": "k"}}});
    let abort: ScreenTabRouteAction =
        serde_json::from_value(json!({"kind": "abort", "errorReason": "name_not_resolved"}))
            .unwrap();
    assert_eq!(
        command(&abort, &params).unwrap().1["errorReason"],
        "NameNotResolved"
    );
    let plain: ScreenTabRouteAction = serde_json::from_value(json!({"kind": "abort"})).unwrap();
    assert_eq!(command(&plain, &params).unwrap().1["errorReason"], "Failed");
    let change: ScreenTabRouteAction = serde_json::from_value(json!({
        "kind": "continue", "setHeaders": [{"name": "accept", "value": "b"}], "removeHeaders": ["x-old"]
    }))
    .unwrap();
    let (method, sent) = command(&change, &params).unwrap();
    assert_eq!(method, "Fetch.continueRequest");
    let mut headers: Vec<String> = sent["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            format!(
                "{}={}",
                h["name"].as_str().unwrap(),
                h["value"].as_str().unwrap()
            )
        })
        .collect();
    headers.sort();
    assert_eq!(headers, ["X-Keep=k", "accept=b"]);
}

fn paused(id: &str, url: &str, frame: &str) -> Value {
    json!({"requestId": id, "networkId": format!("net-{id}"), "frameId": frame, "resourceType": "Fetch", "request": {"url": url, "headers": {}}})
}

/// The Fetch answers sent for one paused request.
fn answers(transport: &RecordingTransport, id: &str) -> Vec<(String, Value)> {
    transport
        .recorded()
        .into_iter()
        .filter(|(_, method, params)| method.starts_with("Fetch.") && params["requestId"] == id)
        .map(|(_, method, params)| (method, params))
        .collect()
}

/// Routes never see what the guard denies, never run for the browser-level copy of a request, and an
/// answer the browser refuses ends in a plain continue.
#[tokio::test]
async fn a_route_only_changes_answers_the_guard_already_allowed() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, tx) =
        make_test_browser(transport.clone(), vec!["blocked.example".to_owned()]).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    let expires = Instant::now() + Duration::from_secs(60);
    let mock =
        json!({"pattern": "*", "action": {"kind": "fulfill", "status": 200, "body": "mock"}});
    browser.with_tab("tab-1", |t| t.routes.add(spec(mock.clone()), expires));
    let pause = |target: CdpTarget, params: Value| TransportEvent::Cdp {
        target,
        method: "Fetch.requestPaused".to_owned(),
        params,
    };
    let tab = || CdpTarget::session("sess-1");
    for (id, url) in [
        ("metadata", "http://169.254.169.254/latest"),
        ("policy", "https://blocked.example/x"),
        ("idp", "https://accounts.google.com/o/oauth2"),
        ("ok", "https://api.example/x"),
    ] {
        tx.send(pause(tab(), paused(id, url, "main-frame-1")))
            .unwrap();
    }
    let copy = paused("copy", "https://api.example/x", "main-frame-1");
    tx.send(pause(CdpTarget::browser(), copy)).unwrap();
    assert!(
        eventually(|| async {
            ["metadata", "policy", "idp", "ok", "copy"]
                .iter()
                .all(|id| !answers(&transport, id).is_empty())
        })
        .await
    );
    let method = |id: &str| answers(&transport, id)[0].0.clone();
    assert_eq!(method("metadata"), "Fetch.failRequest");
    assert_eq!(method("policy"), "Fetch.failRequest");
    assert_eq!(method("idp"), "Fetch.continueRequest");
    assert_eq!(method("ok"), "Fetch.fulfillRequest");
    assert_eq!(method("copy"), "Fetch.continueRequest");

    transport
        .fail_methods
        .lock()
        .unwrap()
        .push("Fetch.fulfillRequest".to_owned());
    let refused = paused("refused", "https://api.example/x", "main-frame-1");
    tx.send(pause(tab(), refused)).unwrap();
    assert!(eventually(|| async { answers(&transport, "refused").len() == 2 }).await);
    assert_eq!(answers(&transport, "refused")[1].0, "Fetch.continueRequest");
}

/// A held request goes on at once when the person takes the tab, and is judged again first.
#[tokio::test]
async fn a_held_request_is_released_and_judged_again_when_routes_go() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "http://127.0.0.1:4000/");
    let expires = Instant::now() + Duration::from_secs(60);
    let hold = json!({"pattern": "*", "action": {"kind": "delay", "ms": 10_000}});
    browser.with_tab("tab-1", |t| t.routes.add(spec(hold.clone()), expires));
    let pause = |id: &str, url: &str| {
        let mut params = paused(id, url, "main-frame-1");
        params["request"]["headers"]["Referer"] = json!("http://127.0.0.1:4000/");
        handle_transport_event(
            &browser,
            TransportEvent::Cdp {
                target: CdpTarget::session("sess-1"),
                method: "Fetch.requestPaused".to_owned(),
                params,
            },
        );
    };
    pause("public", "https://api.example/x");
    pause("local", "http://127.0.0.1:4000/x");
    assert_eq!(browser.with_tab("tab-1", |t| t.routes.held), Some(2));
    assert!(answers(&transport, "public").is_empty());
    // The page moved to a public site meanwhile: it may no longer reach this computer.
    browser
        .state
        .lock()
        .unwrap()
        .frames
        .navigated("main-frame-1", "https://other.example/", None);
    browser.with_tab("tab-1", |t| t.mark_user_in_control("took over"));
    assert!(
        eventually(|| async {
            !answers(&transport, "public").is_empty() && !answers(&transport, "local").is_empty()
        })
        .await
    );
    assert_eq!(answers(&transport, "public")[0].0, "Fetch.continueRequest");
    assert_eq!(answers(&transport, "local")[0].0, "Fetch.failRequest");
    assert_eq!(
        browser.with_tab("tab-1", |t| (t.routes.len(), t.routes.held)),
        Some((0, 0))
    );

    // The end of the tab releases a held request too.
    browser.with_tab("tab-1", |t| t.routes.add(spec(hold.clone()), expires));
    pause("closing", "https://api.example/y");
    browser.state.lock().unwrap().drop_tab("tab-1");
    assert!(eventually(|| async { !answers(&transport, "closing").is_empty() }).await);
}

/// Answers every request with its own head, so a page can read the headers it sent.
/// What the page itself runs: an agent expression may not name fetch.
const PAGE_SCRIPT: &str = "<script>
const load = (path) => fetch(path).then(async (r) => r.status + ' ' + await r.text(), () => 'failed');
const loadSlow = () => {
  const t = performance.now();
  fetch('/slow').then(() => { window.took = performance.now() - t; });
  return 'started';
};
</script>";

async fn echo_server() -> u16 {
    let listener = page_listener().await;
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = vec![0u8; 16 * 1024];
                let mut len = 0;
                while !head[..len].windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut head[len..]).await {
                        Ok(n) if n > 0 => len += n,
                        _ => return,
                    }
                }
                let mut body = String::from_utf8_lossy(&head[..len]).into_owned();
                if body.starts_with("GET / ") {
                    body.push_str(PAGE_SCRIPT);
                }
                let answer = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

#[tokio::test]
async fn routes_mock_change_abort_and_hold_requests_of_a_real_page() {
    let Some(port) = port_or_skip() else { return };
    let server = echo_server().await;
    let tab = open(&port, &format!("http://127.0.0.1:{server}/")).await;
    let evaluate = async |expression: String| {
        let request = json!({"op": "evaluate", "tabRef": tab, "expression": expression});
        ok_parts(send(&port, request).await).1.unwrap()["result"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let fetch = async |path: &str| evaluate(format!("load('{path}')")).await;
    let route = |route: Value| send(&port, json!({"op": "route", "tabRef": tab, "route": route}));
    let unroute = |pattern: Option<&str>| {
        let mut request = json!({"op": "unroute", "tabRef": tab});
        if let Some(pattern) = pattern {
            request["pattern"] = json!(pattern);
        }
        send(&port, request)
    };

    // The guard pauses each request twice (tab and browser); one use is one request.
    let mock = json!({"pattern": "*/api", "times": 1, "action": {"kind": "fulfill", "status": 418, "body": "mocked", "contentType": "text/plain"}});
    assert_eq!(ok_parts(route(mock).await).1.unwrap()["routes"], 1);
    assert_eq!(fetch("/api").await, "418 mocked");
    assert!(fetch("/api").await.starts_with("200 GET /api"));

    let change = json!({"pattern": "*/head", "action": {"kind": "continue", "setHeaders": [{"name": "X-Test", "value": "yes"}]}});
    ok_parts(route(change).await);
    let head = fetch("/head").await.to_lowercase();
    assert!(head.contains("x-test: yes"), "{head}");
    let abort = json!({"pattern": "*/gone", "action": {"kind": "abort"}});
    assert_eq!(ok_parts(route(abort).await).1.unwrap()["routes"], 2);
    assert_eq!(fetch("/gone").await, "failed");
    assert_eq!(
        ok_parts(unroute(Some("*/gone")).await).1.unwrap()["routes"],
        1
    );
    assert!(fetch("/gone").await.starts_with("200 "));

    // Held for longer than the test may take: only unroute lets it go on.
    let hold = json!({"pattern": "*/slow", "action": {"kind": "delay", "ms": 10_000}});
    ok_parts(route(hold).await);
    evaluate("loadSlow()".to_owned()).await;
    let idle = |timeout: u64| {
        let condition = json!({"loadState": "networkIdle"});
        send(
            &port,
            json!({"op": "wait_for", "tabRef": tab, "condition": condition, "timeoutMs": timeout}),
        )
    };
    let (_, waiting) = ok_parts(idle(1_500).await);
    assert_eq!(waiting.unwrap()["met"], false, "a request is open");
    // Routes still go after an evaluate that threw.
    let thrown = send(
        &port,
        json!({"op": "evaluate", "tabRef": tab, "expression": "nope()"}),
    )
    .await;
    assert!(
        matches!(thrown, ScreenTabOutcome::Unknown { .. }),
        "{thrown:?}"
    );
    assert_eq!(ok_parts(unroute(None).await).1.unwrap()["routes"], 0);
    let (_, met) = ok_parts(idle(8_000).await);
    assert_eq!(met.unwrap()["met"], true);
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    // Whole milliseconds: the decimals of a timer can pass for a card number, which is masked.
    let took = evaluate("String(Math.round(window.took))".to_owned()).await;
    let took: u64 = took.parse().unwrap();
    assert!(took < 9_000, "released early, after {took} ms");
    port.shutdown().await;
}

#[tokio::test]
async fn routes_are_capped_refuse_sign_in_hosts_and_end_when_a_person_takes_the_tab() {
    let Some(port) = port_or_skip() else { return };
    let server = echo_server().await;
    let tab = open(&port, &format!("http://127.0.0.1:{server}/")).await;
    let route = |pattern: String| {
        let route = json!({"pattern": pattern, "action": {"kind": "abort"}});
        send(&port, json!({"op": "route", "tabRef": tab, "route": route}))
    };
    let sign_in = route("https://accounts.google.com/*".to_owned()).await;
    assert_eq!(refusal(sign_in), "blocked_host");
    for n in 0..MAX_ROUTES {
        ok_parts(route(format!("*/r{n}")).await);
    }
    assert_eq!(refusal(route("*/more".to_owned()).await), "route_limit");
    ok_parts(send(&port, json!({"op": "human_take_control", "tabRef": tab})).await);
    let held = route("*/more".to_owned()).await;
    assert_eq!(refusal(held), "user_in_control");
    ok_parts(send(&port, json!({"op": "human_release_control", "tabRef": tab})).await);
    ok_parts(send(&port, json!({"op": "claim", "tabRef": tab})).await);
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    let (_, fresh) = ok_parts(route("*/more".to_owned()).await);
    assert_eq!(
        fresh.unwrap()["routes"],
        1,
        "the takeover removed the others"
    );
    port.shutdown().await;
}

fn attached_handle(browser: &Arc<Browser>) -> TabHandle {
    browser.with_tab("tab-1", |t| t.external_tab_id = Some(7));
    TabHandle {
        browser: browser.clone(),
        tab_id: "tab-1".to_owned(),
        session_id: "sess-1".to_owned(),
        external_tab_id: Some(7),
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + Duration::from_secs(30),
        frame: None,
    }
}

fn route_request(value: Value) -> Map<String, Value> {
    Map::from_iter([("route".to_owned(), value)])
}

fn pause_attached(browser: &Arc<Browser>, session: Option<&str>, params: Value) {
    handle_transport_event(
        browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(7, session.map(str::to_owned)),
            method: "Fetch.requestPaused".to_owned(),
            params,
        },
    );
}

/// An attached Chrome tab is intercepted only while a route needs it: a used-up route, a takeover and
/// unroute all switch it off, on the page's own session.
#[tokio::test]
async fn an_attached_tab_is_intercepted_only_while_it_has_routes() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "http://localhost:3000/");
    let handle = attached_handle(&browser);
    let switches = || -> Vec<String> {
        let calls = transport.recorded().into_iter();
        calls
            .filter(|(_, method, _)| matches!(method.as_str(), "Fetch.enable" | "Fetch.disable"))
            .map(|(target, method, _)| {
                assert_eq!(target, CdpTarget::chrome_tab(7, None));
                method
            })
            .collect()
    };
    let once = json!({"pattern": "*", "times": 1, "action": {"kind": "fulfill", "status": 200, "body": "mock"}});
    route(&handle, &route_request(once)).await;
    assert_eq!(switches(), ["Fetch.enable"]);
    // A page of this computer keeps reaching this computer.
    let local = paused("local", "http://localhost:3000/api", "main-frame-1");
    pause_attached(&browser, None, local);
    assert!(eventually(|| async { switches().len() == 2 }).await);
    assert_eq!(switches()[1], "Fetch.disable");
    assert_eq!(answers(&transport, "local")[0].0, "Fetch.fulfillRequest");

    let keep = json!({"pattern": "*", "action": {"kind": "abort"}});
    route(&handle, &route_request(keep.clone())).await;
    browser.with_tab("tab-1", |t| t.routes.clear());
    stop_if_unused_soon(&handle);
    assert!(eventually(|| async { switches().len() == 4 }).await);
    assert_eq!(switches()[3], "Fetch.disable");

    route(&handle, &route_request(keep)).await;
    unroute(&handle, &Map::new()).await;
    unroute(&handle, &Map::new()).await;
    assert_eq!(switches()[4..], ["Fetch.enable", "Fetch.disable"]);
}

/// A frame that was there before the attach may be a sign-in frame: until its URL is known its requests
/// go on untouched.
#[tokio::test]
async fn requests_of_an_unknown_frame_of_an_attached_tab_are_never_routed() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    let handle = attached_handle(&browser);
    let attach = |session: &str, frame: &str, url: &str| {
        handle_transport_event(
            &browser,
            TransportEvent::Cdp {
                target: CdpTarget::chrome_tab(7, None),
                method: "Target.attachedToTarget".to_owned(),
                params: json!({"sessionId": session, "waitingForDebugger": false,
                    "targetInfo": {"targetId": frame, "type": "iframe", "url": url}}),
            },
        );
    };
    attach("s-unknown", "f-unknown", "");
    attach("s-idp", "f-idp", "https://accounts.google.com/embed");
    attach("s-widget", "f-widget", "https://widget.example/");
    let all = json!({"pattern": "*", "action": {"kind": "abort"}});
    route(&handle, &route_request(all)).await;
    for name in ["unknown", "idp", "widget"] {
        let request = paused(name, "https://api.example/x", &format!("f-{name}"));
        pause_attached(&browser, Some(&format!("s-{name}")), request);
    }
    assert!(
        eventually(|| async {
            ["unknown", "idp", "widget"]
                .iter()
                .all(|id| !answers(&transport, id).is_empty())
        })
        .await
    );
    let method = |id: &str| answers(&transport, id)[0].0.clone();
    assert_eq!(method("unknown"), "Fetch.continueRequest");
    assert_eq!(method("idp"), "Fetch.continueRequest");
    assert_eq!(method("widget"), "Fetch.failRequest");
}

/// A switch-off the browser refused is asked for again by the next request that pauses, and removing one
/// of two routes never leaves the tab intercepting for a route that was used up meanwhile.
#[tokio::test]
async fn a_lost_switch_off_of_an_attached_tab_is_asked_for_again() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    let handle = attached_handle(&browser);
    let intercepting = || browser.with_tab("tab-1", |t| t.routes.intercepting) == Some(true);
    let last_switch = || {
        let calls = transport
            .recorded()
            .into_iter()
            .map(|(_, method, _)| method);
        calls
            .rev()
            .find(|m| m == "Fetch.enable" || m == "Fetch.disable")
    };
    let abort = |pattern: &str, times: u32| {
        let action = json!({"kind": "abort"});
        route_request(json!({"pattern": pattern, "times": times, "action": action}))
    };
    route(&handle, &abort("*/a", 1)).await;
    let fail = "Fetch.disable".to_owned();
    transport.fail_methods.lock().unwrap().push(fail);
    let reply = unroute(&handle, &Map::new()).await;
    assert_eq!(reply["value"]["clearPending"], true, "{reply}");
    assert!(intercepting());
    transport.fail_methods.lock().unwrap().clear();
    let late = paused("late", "https://api.example/x", "main-frame-1");
    pause_attached(&browser, None, late);
    assert!(eventually(|| async { !intercepting() }).await);
    assert_eq!(answers(&transport, "late")[0].0, "Fetch.continueRequest");

    route(&handle, &abort("*/a", 1)).await;
    route(&handle, &abort("*/b", 1)).await;
    let switching = browser
        .with_tab("tab-1", |t| t.routes.switching.clone())
        .unwrap();
    let held = switching.lock().await;
    let only_a = Map::from_iter([("pattern".to_owned(), json!("*/a"))]);
    let removing = unroute(&handle, &only_a);
    tokio::pin!(removing);
    // It waits for the switch, and the last route is used up meanwhile.
    assert!(futures_util::poll!(removing.as_mut()).is_pending());
    let used = browser.with_tab("tab-1", |t| t.routes.take_match("https://a.example/b"));
    assert!(used.flatten().is_some());
    drop(held);
    removing.await;
    assert!(!intercepting());
    assert_eq!(last_switch().as_deref(), Some("Fetch.disable"));
}

/// Routing a page of this computer opens this computer to that page only, never to a frame of another
/// site inside it, whose URL the browser may not have named yet.
#[tokio::test]
async fn a_frame_of_another_process_is_not_taken_for_a_local_page() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "http://localhost:3000/");
    let _handle = attached_handle(&browser);
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(7, None),
            method: "Target.attachedToTarget".to_owned(),
            params: json!({"sessionId": "s-ad", "waitingForDebugger": false,
                "targetInfo": {"targetId": "f-ad", "type": "iframe", "url": ""}}),
        },
    );
    let request = |id: &str, frame: &str| paused(id, "http://127.0.0.1:9000/x", frame);
    pause_attached(&browser, Some("s-ad"), request("frame", "f-ad"));
    pause_attached(&browser, None, request("page", "main-frame-1"));
    assert!(
        eventually(|| async {
            !answers(&transport, "frame").is_empty() && !answers(&transport, "page").is_empty()
        })
        .await
    );
    assert_eq!(answers(&transport, "frame")[0].0, "Fetch.failRequest");
    assert_eq!(answers(&transport, "page")[0].0, "Fetch.continueRequest");
}
