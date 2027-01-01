//! Slow pages: a navigation answers by its deadline and never leaves the tab wedged.

use crate::direct_cdp::events::handle_transport_event;
use crate::direct_cdp::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
use crate::direct_cdp::tab::Controller;
use crate::direct_cdp::test_support::*;
use crate::direct_cdp::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

fn slow_site() -> Route {
    Arc::new(|path: &str| match path {
        // The document commits at once, but an image it asks for never answers: no load event.
        "/slow" => {
            html_reply("<html><body><h1>Dashboard</h1><img src=\"/stuck.png\"></body></html>")
        }
        "/stuck.png" | "/never" => (
            "image/png".to_owned(),
            vec![(":hang".to_owned(), String::new())],
            String::new(),
        ),
        _ => html_reply("<html><body>Home</body></html>"),
    })
}

fn kind(outcome: &ScreenTabOutcome) -> &'static str {
    match outcome {
        ScreenTabOutcome::Ok { .. } => "ok",
        ScreenTabOutcome::Refused { .. } => "refused",
        _ => "unknown",
    }
}

async fn status(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> Value {
    ok_parts(send(port, json!({"op": "status", "tabRef": tab})).await)
        .1
        .unwrap()
}

/// A page nobody serves is a failed open, and its tab does not stay behind.
#[tokio::test]
async fn opening_a_closed_port_fails_and_leaves_no_tab() {
    let Some(port) = port_or_skip() else { return };
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let opened = send(
        &port,
        json!({"op": "open", "url": format!("http://{closed}/")}),
    )
    .await;
    assert_eq!(
        serde_json::to_value(&opened).unwrap(),
        json!({"kind": "unknown", "reason": "navigation_failed"})
    );
    let (_, listed) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert_eq!(listed.unwrap()["tabs"], json!([]));
    port.shutdown().await;
}

/// A slow single-page app commits its document but never fires load: the navigation landed, so it answers ok by
/// its deadline, and the next navigation runs without an observe first.
#[tokio::test]
async fn committed_slow_page_answers_ok_by_the_deadline_and_the_tab_stays_usable() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(slow_site()).await;
    let tab = open(&port, &server.url("/")).await;
    let started = Instant::now();
    let slow = send_by(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/slow")}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "answered by the deadline"
    );
    assert_eq!(kind(&slow), "ok", "{slow:?}");
    let back = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/")}),
    )
    .await;
    assert_eq!(kind(&back), "ok", "the tab is not wedged: {back:?}");
    port.shutdown().await;
}

/// A navigation whose document never arrives is stopped at its deadline: the answer is unknown (the request went
/// out), the tab is not left loading, and observe() then a new navigation recover it.
#[tokio::test]
async fn uncommitted_navigation_is_stopped_at_the_deadline_and_recoverable() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(slow_site()).await;
    let tab = open(&port, &server.url("/")).await;
    let never = send_by(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/never")}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert_eq!(kind(&never), "unknown", "{never:?}");
    let (port_ref, tab_ref) = (&port, &tab);
    assert!(
        eventually(
            || async move { status(port_ref, tab_ref).await["navPhase"] != json!("loading") }
        )
        .await,
        "the stopped navigation does not stay loading: {}",
        status(&port, &tab).await
    );
    let observed = send(&port, json!({"op": "observe", "tabRef": tab})).await;
    assert_eq!(kind(&observed), "ok", "{observed:?}");
    let home = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/")}),
    )
    .await;
    assert_eq!(kind(&home), "ok", "{home:?}");
    port.shutdown().await;
}

/// Reloading a slow page commits a fresh document whose load event never comes: the reload landed, so it answers
/// ok by its deadline and the next navigation runs at once.
#[tokio::test]
async fn reload_of_a_slow_page_answers_ok_by_the_deadline() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(slow_site()).await;
    let tab = open(&port, &server.url("/")).await;
    let _ = send_by(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/slow")}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    let reloaded = send_by(
        &port,
        json!({"op": "reload", "tabRef": tab}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert_eq!(kind(&reloaded), "ok", "{reloaded:?}");
    let home = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/")}),
    )
    .await;
    assert_eq!(kind(&home), "ok", "{home:?}");
    port.shutdown().await;
}
/// Every page asks before it is left, once a click gave it the user activation the browser wants for that.
const ASKS: &str = "<html><body><h1>Draft</h1><button id=\"edit\" style=\"position:absolute;left:20px;top:80px;width:100px;height:40px\" onclick=\"this.textContent='edited'\">Edit</button>\
<script>addEventListener('beforeunload', (e) => { e.preventDefault(); e.returnValue = 'stay'; });</script></body></html>";

async fn edit(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) {
    let click =
        json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#edit"}});
    ok_parts(send(port, click).await);
    assert!(read_until(port, tab, "edited").await);
}

/// A tab the agent drives leaves a page that asks to stay: the question is accepted, and the answer says so.
#[tokio::test]
async fn an_agent_tab_never_waits_on_beforeunload() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(ASKS)).await;
    let tab = open(&port, &server.url("/one")).await;
    for (request, path) in [
        (json!({"op": "navigate", "url": server.url("/two")}), "/two"),
        (json!({"op": "reload"}), "/two"),
        (json!({"op": "history", "direction": "back"}), "/one"),
    ] {
        edit(&port, &tab).await;
        let mut request = request;
        request["tabRef"] = tab.clone();
        let left = send_by(
            &port,
            request.clone(),
            Instant::now() + Duration::from_secs(8),
        )
        .await;
        assert_eq!(kind(&left), "ok", "{request}: {left:?}");
        let (_, value) = ok_parts(left);
        let value = value.unwrap();
        assert_eq!(
            value["acceptedDialogs"][0]["type"], "beforeunload",
            "{request}: {value}"
        );
        let now = status(&port, &tab).await;
        assert!(
            now["url"].as_str().unwrap().ends_with(path),
            "{request}: {now}"
        );
    }
    port.shutdown().await;
}

/// A dialog that a page opens while it loads answers the navigation at once, with the dialog that waits.
#[tokio::test]
async fn a_dialog_that_opens_during_a_navigation_answers_it_at_once() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/alert" {
            "<html><body><script>alert('hello')</script>Loaded</body></html>"
        } else {
            "<html><body>Home</body></html>"
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let answer = json!({"op": "dialog", "tabRef": tab, "accept": true});
    for request in [
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/alert")}),
        json!({"op": "reload", "tabRef": tab}),
    ] {
        let started = Instant::now();
        let landed = send_by(&port, request, Instant::now() + Duration::from_secs(20)).await;
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "answered at once: {landed:?}"
        );
        let (_, value) = ok_parts(landed);
        assert_eq!(value.unwrap()["pendingDialog"]["type"], "alert");
        ok_parts(send(&port, answer.clone()).await);
        assert!(read_until(&port, &tab, "Loaded").await);
    }
    // A new tab on such a page opens, and can be answered and used.
    let opened = send_by(
        &port,
        json!({"op": "open", "url": server.url("/alert")}),
        Instant::now() + Duration::from_secs(20),
    )
    .await;
    let (tab, value) = ok_parts(opened);
    assert_eq!(value.unwrap()["pendingDialog"]["type"], "alert");
    // Nothing is sent to a page that already waits on a dialog.
    let blocked = send(&port, json!({"op": "reload", "tabRef": tab})).await;
    assert_eq!(refusal(blocked), "dialog_open");
    answered(
        &port,
        json!({"op": "dialog", "tabRef": tab, "accept": true}),
    )
    .await;
    assert!(read_until(&port, &tab.unwrap(), "Loaded").await);
    port.shutdown().await;
}
/// A person's tab keeps the question: the page stays, the dialog waits, and nothing of the agent answers it.
#[tokio::test]
async fn a_persons_tab_keeps_its_beforeunload_question() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(ASKS)).await;
    let tab = open(&port, &server.url("/one")).await;
    ok_parts(send(&port, json!({"op": "human_take_control", "tabRef": tab})).await);
    edit_as_person(&port, &tab).await;
    let reload = json!({"op": "human_input", "tabRef": tab, "event": {"type": "reload"}});
    let started = Instant::now();
    let _ = send_by(&port, reload, Instant::now() + Duration::from_secs(20)).await;
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the question answers at once"
    );
    ok_parts(send(&port, json!({"op": "human_release_control", "tabRef": tab})).await);
    ok_parts(send(&port, json!({"op": "claim", "tabRef": tab})).await);
    let (_, seen) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    assert_eq!(seen.unwrap()["dialog"]["type"], "beforeunload");
    answered(
        &port,
        json!({"op": "dialog", "tabRef": tab, "accept": false}),
    )
    .await;
    assert!(
        read_until(&port, &tab, "edited").await,
        "the page and its draft stayed"
    );
    port.shutdown().await;
}

async fn edit_as_person(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) {
    for (action, buttons) in [("move", 0), ("down", 1), ("up", 0)] {
        let event = json!({"type": "mouse", "action": action, "x": 60, "y": 100, "button": "left",
            "buttons": buttons, "clickCount": 1, "modifiers": 0});
        ok_parts(
            send(
                port,
                json!({"op": "human_input", "tabRef": tab, "event": event}),
            )
            .await,
        );
    }
}
/// A browser that records what it is asked, and whether the tab state was locked then.
#[derive(Default)]
struct Recorder {
    browser: std::sync::OnceLock<std::sync::Weak<crate::direct_cdp::browser::Browser>>,
    calls: std::sync::Mutex<Vec<(String, bool)>>,
    /// Holds an answer to a dialog back until it is notified, as a full queue to the browser does.
    full: Option<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl CdpTransport for Recorder {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        _params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        if let Some(full) = self
            .full
            .as_ref()
            .filter(|_| method == "Page.handleJavaScriptDialog")
        {
            full.notified().await;
        }
        let browser = self.browser.get().and_then(std::sync::Weak::upgrade);
        let locked = browser.is_some_and(|b| b.state.try_lock().is_err());
        self.calls.lock().unwrap().push((method.to_owned(), locked));
        Ok(json!({}))
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

async fn recorded_tab(
    full: Option<tokio::sync::Notify>,
) -> (
    Arc<Recorder>,
    Arc<crate::direct_cdp::browser::Browser>,
    impl Sized,
) {
    let recorder = Arc::new(Recorder {
        full,
        ..Default::default()
    });
    let (browser, context, events) = make_test_browser(recorder.clone(), Vec::new()).await;
    recorder.browser.set(Arc::downgrade(&browser)).unwrap();
    insert_tab(&browser, &context, "https://app.example/");
    (recorder, browser, events)
}

/// The answer is queued while the tab state is locked, so no takeover and no other dialog fits between the check
/// and the answer.
#[tokio::test]
async fn beforeunload_is_answered_in_the_same_step_as_the_control_check() {
    let (recorder, browser, _events) = recorded_tab(None).await;
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::session("sess-1"),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({"type": "beforeunload", "url": "https://app.example/"}),
        },
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    let calls = recorder.calls.lock().unwrap().clone();
    let answers: Vec<_> = calls
        .iter()
        .filter(|(m, _)| m == "Page.handleJavaScriptDialog")
        .collect();
    assert_eq!(answers, [&("Page.handleJavaScriptDialog".to_owned(), true)]);
    let state = browser.state.lock().unwrap();
    let kept = state.frames.page.accepted_since("tab-1", 0);
    assert_eq!(
        (kept.len(), kept[0].kind.as_str(), kept[0].origin.as_deref()),
        (1, "beforeunload", Some("https://app.example"))
    );
}

/// "Leave this page?" is answered for the agent only while the tab is still the agent's and that question is still
/// the open one, checked at the moment the answer goes out.
#[tokio::test]
async fn a_takeover_or_another_dialog_keeps_beforeunload_unanswered() {
    for person_takes_over in [true, false] {
        let (recorder, browser, _events) = recorded_tab(None).await;
        let event = |method: &str, params: Value| {
            handle_transport_event(
                &browser,
                TransportEvent::Cdp {
                    target: CdpTarget::session("sess-1"),
                    method: method.to_owned(),
                    params,
                },
            );
        };
        event(
            "Page.javascriptDialogOpening",
            json!({"type": "beforeunload", "url": "https://app.example/"}),
        );
        // Both happen before the answer's own task gets to run.
        if person_takes_over {
            browser.with_tab("tab-1", |t| t.controller = Controller::Human);
        } else {
            event("Page.javascriptDialogClosed", json!({"result": false}));
            event(
                "Page.javascriptDialogOpening",
                json!({"type": "confirm", "url": "https://app.example/"}),
            );
        }
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        let calls = recorder.calls.lock().unwrap().clone();
        let answered = calls
            .iter()
            .any(|(m, _)| m == "Page.handleJavaScriptDialog");
        assert!(!answered, "takeover={person_takes_over}");
        let open = browser
            .with_tab("tab-1", |t| t.dialog.clone())
            .flatten()
            .unwrap();
        assert_eq!(
            open.kind,
            if person_takes_over {
                "beforeunload"
            } else {
                "confirm"
            }
        );
        let state = browser.state.lock().unwrap();
        assert!(state.frames.page.accepted_since("tab-1", 0).is_empty());
    }
}

/// An answer that still waits for room in the queue to the browser is dropped when the person takes the tab.
#[tokio::test]
async fn a_takeover_stops_an_answer_that_was_not_queued_yet() {
    let (recorder, browser, _events) = recorded_tab(Some(tokio::sync::Notify::new())).await;
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::session("sess-1"),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({"type": "beforeunload", "url": "https://app.example/"}),
        },
    );
    let settle = || async {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    };
    settle().await;
    browser.with_tab("tab-1", |t| t.controller = Controller::Human);
    recorder.full.as_ref().unwrap().notify_one();
    settle().await;
    assert!(recorder.calls.lock().unwrap().is_empty());
    let open = browser.with_tab("tab-1", |t| t.dialog.clone()).flatten();
    assert_eq!(open.unwrap().kind, "beforeunload");
    let state = browser.state.lock().unwrap();
    assert!(state.frames.page.accepted_since("tab-1", 0).is_empty());
}

/// Chrome's extension runs one command of a tab after the other, so an answer would wait behind the navigation the
/// question holds, and could meet another dialog later. The question is shown at once instead.
#[tokio::test]
async fn an_attached_chrome_tab_shows_beforeunload_instead_of_answering_it() {
    let (recorder, browser, _events) = recorded_tab(None).await;
    browser.with_tab("tab-1", |t| t.external_tab_id = Some(7));
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(7, None),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({"type": "beforeunload", "url": "https://app.example/"}),
        },
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(recorder.calls.lock().unwrap().is_empty());
    let open = browser.with_tab("tab-1", |t| t.dialog.clone()).flatten();
    assert_eq!(open.unwrap().kind, "beforeunload");
}

#[tokio::test]
async fn a_named_claim_never_takes_a_page_that_changed_during_masking() {
    use crate::direct_cdp::{browser::Browser, ops::observe_tests::scripted};
    let browser = Arc::new(std::sync::OnceLock::<std::sync::Weak<Browser>>::new());
    let target = browser.clone();
    let fx = scripted("https://app.example/", move |method, _| {
        if method == "Storage.getCookies" {
            target
                .get()?
                .upgrade()?
                .with_tab("tab-1", |t| t.url = "https://other.example/".into());
        }
        None
    })
    .await;
    browser.set(Arc::downgrade(&fx.browser)).unwrap();
    let tab = fx
        .handle
        .with_tab(|t| {
            t.controller = Controller::Human;
            t.tab_ref()
        })
        .unwrap();
    let req = json!({"tabId":"tab-1", "tabRef":tab, "expectedOrigin":"https://app.example"});
    let outcome = super::claim(&fx.handle, req.as_object().unwrap()).await;
    assert_eq!(outcome["reason"], "stale_tab_mention", "{outcome}");
    assert_eq!(
        fx.handle.with_tab(|t| t.controller),
        Some(Controller::Human)
    );
}
