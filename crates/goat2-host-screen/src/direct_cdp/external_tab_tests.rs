//! External (Chrome MV3) tabs: document invalidation from tab updates, the background paint probe,
//! recovery from lost events, presence leases and child-session logs, over a scripted transport.

use super::browser::Browser;
use super::egress::AgentPolicy;
use super::events::handle_transport_event;
use super::lifecycle::{ExternalTabSummary, HeadlessChromiumLifecycle};
use super::port::{DirectCdpConfig, DirectCdpTabPort};
use super::presence_lease::{LeaseOwnerKind, PRESENCE_LEASE_CONFLICT_CODE};
use super::tab::{PendingFileChooser, TabHandle, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use crate::direct_cdp::test_support::browser_policy;
use async_trait::async_trait;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

const THREAD: &str = "thr-a";
const TAB: &str = "chrome:work:7";

/// Answers like Chrome: the isolated world exists only for the real main frame id.
struct ScriptedTransport {
    calls: Mutex<Vec<(CdpTarget, String)>>,
    probe: Mutex<Value>,
    /// A session whose frame never answers.
    hung: Mutex<Option<String>>,
    /// What reading a frame's sensitive fields answers.
    fields: Mutex<Option<Value>>,
}

impl ScriptedTransport {
    fn sent(&self, method: &str) -> usize {
        let calls = self.calls.lock().expect("calls");
        calls.iter().filter(|(_, m)| m == method).count()
    }
}

#[async_trait]
impl CdpTransport for ScriptedTransport {
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.calls
            .lock()
            .expect("calls")
            .push((target.clone(), method.to_owned()));
        let hung = self.hung.lock().expect("hung").clone();
        if hung.is_some() && target.session_id == hung {
            std::future::pending::<()>().await;
        }
        let fields = self.fields.lock().expect("fields").clone();
        Ok(match method {
            "Page.createIsolatedWorld" if fields.is_some() => json!({"executionContextId": 5}),
            "Network.getCookies" if fields.is_some() => {
                json!({"cookies": [
                    {"name": "theme", "value": "midnight"},
                    {"name": "session", "value": "s3ss10n-widget-77"}
                ]})
            }
            "Runtime.callFunctionOn" => match params["functionDeclaration"].as_str() {
                Some(super::scripts::CHALLENGE_PROBE_FN) => json!({"result":{"value":false}}),
                _ if fields.is_some() => json!({"result":{"value":fields}}),
                Some(f) if f.contains("getEntriesByType('paint')") => {
                    json!({"result":{"value":self.probe.lock().expect("probe").clone()}})
                }
                _ => json!({}),
            },
            "Page.getFrameTree" => {
                json!({"frameTree": {"frame": {"id": "REAL-MAIN", "url": "https://shop.test/"}}})
            }
            "Page.createIsolatedWorld" if params["frameId"] == "REAL-MAIN" => {
                json!({"executionContextId": 5})
            }
            "Page.createIsolatedWorld" => {
                return Err(CdpError::Protocol {
                    code: -32602,
                    message: "No frame for given id found".to_owned(),
                });
            }
            "Page.getLayoutMetrics" => {
                json!({"cssLayoutViewport": {"clientWidth": 1280, "clientHeight": 720}})
            }
            "Page.getNavigationHistory" => json!({"currentIndex": 1, "entries": [
                {"id": 1, "url": "https://bank.test/"}, {"id": 2, "url": "https://shop.test/"}
            ]}),
            _ => json!({}),
        })
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

fn summary() -> ExternalTabSummary {
    ExternalTabSummary {
        external_tab_id: 7,
        window_id: 1,
        url: "https://shop.test/".into(),
        pending_url: None,
        status: Some("complete".into()),
        title: "Shop".into(),
        active: false,
        pinned: false,
        incognito: false,
        discarded: false,
        window_minimized: Some(false),
        group_id: None,
        agent_owned: false,
    }
}

fn background_probe() -> Value {
    json!({
        "visibilityState": "hidden", "readyState": "complete", "innerWidth": 1280,
        "innerHeight": 720, "paintEntries": 0, "hasBody": true, "isBlank": false
    })
}

async fn external_tab() -> (Arc<ScriptedTransport>, Arc<Browser>, DirectCdpTabPort) {
    let transport = Arc::new(ScriptedTransport {
        calls: Mutex::default(),
        probe: Mutex::new(background_probe()),
        hung: Mutex::default(),
        fields: Mutex::default(),
    });
    let (_events, rx) = mpsc::unbounded_channel();
    let browser = Browser::from_external_transport(
        transport.clone(),
        Arc::new(HeadlessChromiumLifecycle::new(transport.clone())),
        rx,
        Arc::new(|| AgentPolicy {
            agent_access: true,
            ..AgentPolicy::default()
        }),
        false,
        "chrome".to_owned(),
        (8, 32),
    );
    // The event task drops every tab once its sender is gone; these tests feed events directly.
    browser.shutdown().await;
    browser
        .register_external_tab(THREAD, TAB.to_owned(), &summary(), None, false)
        .expect("registered");
    let port = DirectCdpTabPort::from_browser(
        browser.clone(),
        DirectCdpConfig::for_host(None, None),
        browser_policy(1, &[]),
    )
    .await;
    (transport, browser, port)
}

fn updated(url: Option<&str>, title: &str, status: &str) -> TransportEvent {
    TransportEvent::TabUpdated {
        external_tab_id: 7,
        url: url.map(str::to_owned),
        title: Some(title.to_owned()),
        status: Some(status.to_owned()),
        discarded: false,
        minimized: Some(false),
    }
}

fn update_tab(browser: &Arc<Browser>, url: Option<&str>, title: &str, status: &str) {
    handle_transport_event(browser, updated(url, title, status));
}

async fn run(port: &DirectCdpTabPort, op: &str, extra: Value) -> Value {
    let mut request: Map<String, Value> = extra.as_object().cloned().unwrap_or_default();
    request.insert(
        "tabRef".into(),
        json!({"threadId": THREAD, "tabId": TAB, "generation": 1}),
    );
    port.dispatch_for_test(
        THREAD,
        op,
        "req",
        &request,
        Instant::now() + Duration::from_secs(5),
    )
    .await
}

fn click() -> Value {
    json!({"target": {"kind": "point", "point": {"x": 10, "y": 10}}})
}

/// Fills everything a tab remembers about its current document.
fn remember_document(browser: &Browser) -> (u64, u64) {
    browser
        .with_tab(TAB, |t| {
            t.world = Some((String::new(), 5));
            t.pierced_closed_nodes.insert(3);
            t.pending_file_chooser = Some(PendingFileChooser {
                accepting: false,
                session_id: t.session_id.clone(),
                frame_id: "REAL-MAIN".into(),
                selection: Some((4, "selectSingle".into())),
            });
            t.screenshot_scale = Some((2.0, 2.0, 0.0, 0.0));
            t.paint_state.mark_painted();
            (t.doc_generation, t.surface_generation)
        })
        .expect("tab")
}

fn forgot_document(browser: &Browser) -> bool {
    browser
        .with_tab(TAB, |t| {
            t.world.is_none()
                && t.pierced_closed_nodes.is_empty()
                && t.pending_file_chooser.is_none()
                && t.screenshot_scale.is_none()
        })
        .expect("tab")
}

fn generations(browser: &Browser) -> (u64, u64) {
    browser
        .with_tab(TAB, |t| (t.doc_generation, t.surface_generation))
        .expect("tab")
}

#[tokio::test]
async fn tab_updates_invalidate_the_document_on_navigation_and_on_nothing_else() {
    let (_, browser, _) = external_tab().await;

    // Reload: same address, entering the loading state.
    let (doc, surface) = remember_document(&browser);
    update_tab(&browser, Some("https://shop.test/"), "Shop", "loading");
    assert!(forgot_document(&browser));
    assert_eq!(generations(&browser), (doc + 1, surface + 1));

    // The same load goes on: a title arrives, then the page completes.
    remember_document(&browser);
    update_tab(&browser, Some("https://shop.test/"), "Shop!", "loading");
    update_tab(&browser, Some("https://shop.test/"), "Shop!", "complete");
    update_tab(
        &browser,
        Some("https://shop.test/#cart"),
        "Shop!",
        "complete",
    );
    assert!(!forgot_document(&browser));
    assert_eq!(generations(&browser), (doc + 1, surface + 1));

    // A navigation whose loading update never came: the new address alone is enough.
    update_tab(&browser, Some("https://shop.test/pay"), "Pay", "complete");
    assert!(forgot_document(&browser));
    assert_eq!(generations(&browser), (doc + 2, surface + 2));
}

#[tokio::test]
async fn a_loaded_background_tab_takes_input_but_blank_unloaded_and_minimized_ones_do_not() {
    let (transport, browser, port) = external_tab().await;
    // After any navigation the tab is unpainted, and a background tab never reports a paint.
    let navigated = || {
        update_tab(&browser, None, "Shop", "loading");
        update_tab(&browser, None, "Shop", "complete");
    };
    navigated();
    assert_eq!(run(&port, "click", click()).await["kind"], "ok");
    assert!(transport.sent("Input.dispatchMouseEvent") > 0);

    for (what, key, value) in [
        ("still loading", "readyState", json!("loading")),
        ("no body", "hasBody", json!(false)),
        ("blank", "isBlank", json!(true)),
        ("no viewport", "innerWidth", json!(0)),
    ] {
        navigated();
        let mut probe = background_probe();
        probe[key] = value;
        *transport.probe.lock().expect("probe") = probe;
        let before = transport.sent("Input.dispatchMouseEvent");
        let refused = run(&port, "click", click()).await;
        assert_eq!(refused["reason"], "unpainted_tab", "{what}");
        assert_eq!(transport.sent("Input.dispatchMouseEvent"), before, "{what}");
    }

    *transport.probe.lock().expect("probe") = background_probe();
    for (discarded, minimized) in [(true, false), (false, true)] {
        handle_transport_event(
            &browser,
            TransportEvent::TabUpdated {
                external_tab_id: 7,
                url: None,
                title: None,
                status: Some("complete".into()),
                discarded,
                minimized: Some(minimized),
            },
        );
        assert_eq!(
            run(&port, "click", click()).await["reason"],
            "unpainted_tab",
            "discarded={discarded} minimized={minimized}"
        );
    }
}

#[tokio::test]
async fn an_external_tab_resolves_its_real_main_frame_once() {
    let (transport, browser, _) = external_tab().await;
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: TAB.into(),
        session_id: "ext:7".into(),
        external_tab_id: Some(7),
        request_id: String::new(),
        deadline: Instant::now() + Duration::from_secs(5),
        frame: None,
    };
    assert_eq!(handle.world().await, Ok(5));
    browser.with_tab(TAB, |t| t.world = None);
    assert_eq!(handle.world().await, Ok(5));
    assert_eq!(transport.sent("Page.getFrameTree"), 1);
    assert_eq!(
        browser
            .with_tab(TAB, |t| t.main_frame_id.clone())
            .as_deref(),
        Some("REAL-MAIN")
    );
}

#[tokio::test]
async fn external_tabs_start_no_egress_proxy() {
    let (_, browser, _) = external_tab().await;
    assert_eq!(
        browser.with_tab(TAB, |t| t.context._proxy.is_none()),
        Some(true)
    );
}

#[tokio::test]
async fn lost_events_force_a_fresh_look_before_the_next_input() {
    let (transport, browser, port) = external_tab().await;
    remember_document(&browser);
    handle_transport_event(&browser, TransportEvent::EventsLost { missed: 9 });
    assert!(forgot_document(&browser));
    assert_eq!(
        run(&port, "click", click()).await["reason"],
        "stale_generation"
    );
    assert_eq!(transport.sent("Input.dispatchMouseEvent"), 0);
}

#[tokio::test]
async fn presence_leases_follow_agent_ops_and_a_persons_takeover() {
    let (_, browser, port) = external_tab().await;
    let holder = || {
        port.presence_leases()
            .active_lease_at(THREAD, TAB, std::time::Instant::now())
            .map(|lease| (lease.holder_id, lease.owner_kind))
    };
    assert_eq!(holder(), None);

    // Reading a tab claims nothing, acting on it does.
    run(&port, "status", json!({})).await;
    assert_eq!(holder(), None);
    assert_eq!(run(&port, "click", click()).await["kind"], "ok");
    assert_eq!(holder(), Some((THREAD.to_owned(), LeaseOwnerKind::Agent)));

    // Another agent session cannot act on the tab while that lease is live, nor claim it.
    let leases = port.presence_leases();
    let other_thread = leases
        .acquire_shared_tab("thr-b", TAB, None)
        .expect_err("held by thr-a");
    assert_eq!(other_thread.wire_code(), PRESENCE_LEASE_CONFLICT_CODE);

    // A person takes the tab at once; the agent is refused until they give it back and it claims.
    assert_eq!(
        run(&port, "human_take_control", json!({})).await["kind"],
        "ok"
    );
    let (person, kind) = holder().expect("person's lease");
    assert_eq!(kind, LeaseOwnerKind::HumanRemote);
    // The lease alone keeps the agent out, whatever the tab's own takeover flag says.
    browser.with_tab(TAB, |t| t.live.active = false);
    assert_eq!(
        run(&port, "claim", json!({})).await["reason"],
        "user_in_control"
    );
    browser.with_tab(TAB, |t| t.live.active = true);

    // Input renews the lease, also after it ran out.
    leases.release_tab(THREAD, TAB);
    let key_up = json!({"event": {"type": "key", "action": "up", "key": "a", "code": "KeyA", "modifiers": 0}});
    assert_eq!(run(&port, "human_input", key_up).await["kind"], "ok");
    assert_eq!(holder(), Some((person, LeaseOwnerKind::HumanRemote)));

    assert_eq!(
        run(&port, "human_release_control", json!({})).await["kind"],
        "ok"
    );
    assert_eq!(holder(), None);
    assert_eq!(run(&port, "claim", json!({})).await["kind"], "ok");
    assert_eq!(holder(), Some((THREAD.to_owned(), LeaseOwnerKind::Agent)));

    // The turn ends: other threads need not wait for the lease to run out.
    leases.release_agent_thread(THREAD);
    assert!(leases.acquire_shared_tab("thr-b", TAB, None).is_ok());
}

fn child_event(session: &str, method: &str, params: Value) -> TransportEvent {
    TransportEvent::Cdp {
        target: CdpTarget::chrome_tab(7, Some(session.to_owned())),
        method: method.to_owned(),
        params,
    }
}

/// A script context of one frame in a child session.
fn context(browser: &Arc<Browser>, session: &str, id: i64, frame: &str, origin: &str) {
    handle_transport_event(
        browser,
        child_event(
            session,
            "Runtime.executionContextCreated",
            json!({"context": {"id": id, "origin": origin, "auxData": {"frameId": frame, "isDefault": true}}}),
        ),
    );
}

/// A navigation of a frame inside a child session.
fn child_navigated(browser: &Arc<Browser>, session: &str, frame: &str, parent: &str, url: &str) {
    handle_transport_event(
        browser,
        child_event(
            session,
            "Page.frameNavigated",
            json!({"frame": {"id": frame, "parentId": parent, "url": url, "loaderId": format!("L-{url}")}}),
        ),
    );
}

fn main_frame(browser: &Browser) -> String {
    browser
        .with_tab(TAB, |t| t.main_frame_id.clone())
        .expect("tab")
}

fn attach_child(browser: &Arc<Browser>, session: &str, frame: &str, url: &str) {
    handle_transport_event(
        browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(7, None),
            method: "Target.attachedToTarget".into(),
            params: json!({"sessionId": session, "targetInfo": {
                "targetId": frame, "type": "iframe", "url": url, "parentFrameId": "REAL-MAIN"
            }}),
        },
    );
}

#[tokio::test]
async fn child_frame_logs_reach_the_tab_except_from_sensitive_frames() {
    let (_, browser, _) = external_tab().await;
    browser.with_tab(TAB, |t| t.main_frame_id = "REAL-MAIN".into());
    attach_child(
        &browser,
        "S-widget",
        "F-widget",
        "https://widget.test/embed",
    );
    attach_child(&browser, "S-pay", "F-pay", "https://js.stripe.com/v3");
    attach_child(&browser, "S-early", "F-early", "");
    // Frames the widget holds share its session: its own next step, its checkout, a sign-in page of
    // another host with an ordinary frame below, a frame of another origin and a sandboxed one.
    let widget = "https://widget.test";
    for (frame, parent, url) in [
        ("F-step", "F-widget", "https://widget.test/step"),
        ("F-checkout", "F-widget", "https://widget.test/checkout"),
        ("F-login", "F-widget", "https://login.widget.test/"),
        ("F-in-login", "F-login", "https://widget.test/embed"),
        ("F-other", "F-widget", "https://cdn.widget.test/"),
        ("F-sandboxed", "F-widget", "https://widget.test/step"),
    ] {
        child_navigated(&browser, "S-widget", frame, parent, url);
    }
    for (session, id, frame, origin) in [
        ("S-widget", 1, "F-widget", widget),
        ("S-pay", 1, "F-pay", "https://js.stripe.com"),
        ("S-early", 1, "F-early", "://"),
        ("S-widget", 2, "F-step", widget),
        ("S-widget", 3, "F-checkout", widget),
        ("S-widget", 4, "F-login", "https://login.widget.test"),
        ("S-widget", 5, "F-in-login", widget),
        ("S-widget", 6, "F-other", "https://cdn.widget.test"),
        ("S-widget", 7, "F-sandboxed", "://"),
    ] {
        context(&browser, session, id, frame, origin);
    }
    // An ordinary frame in a payment frame, in a session of its own.
    attach_child(&browser, "S-in-pay", "F-in-pay", "https://bank.test/step");
    handle_transport_event(
        &browser,
        child_event(
            "S-pay",
            "Page.frameAttached",
            json!({"frameId": "F-in-pay", "parentFrameId": "F-pay"}),
        ),
    );
    context(&browser, "S-in-pay", 1, "F-in-pay", "https://bank.test");
    let line = |id: i64, text: &str| json!({"type": "log", "executionContextId": id, "args": [{"type": "string", "value": text}]});
    for (session, id, text) in [
        ("S-widget", 1, "widget ready"),
        ("S-widget", 2, "step ready"),
        ("S-pay", 1, "card 4242"),
        ("S-early", 1, "unknown address"),
        ("S-widget", 3, "checkout card"),
        ("S-widget", 4, "login password"),
        ("S-widget", 5, "below the login"),
        ("S-widget", 6, "another origin"),
        ("S-widget", 7, "sandboxed"),
        ("S-widget", 99, "unknown context"),
        ("S-in-pay", 1, "bank code"),
    ] {
        handle_transport_event(
            &browser,
            child_event(session, "Runtime.consoleAPICalled", line(id, text)),
        );
    }
    handle_transport_event(
        &browser,
        child_event(
            "S-widget",
            "Runtime.exceptionThrown",
            json!({"exceptionDetails": {"text": "widget broke", "executionContextId": 1}}),
        ),
    );
    for (method, params) in [
        (
            "Network.requestWillBeSent",
            json!({"requestId": "1", "frameId": "F-widget", "request": {"method": "GET", "url": "https://widget.test/a.js"}}),
        ),
        (
            "Network.loadingFailed",
            json!({"requestId": "1", "errorText": "net::ERR_FAILED"}),
        ),
    ] {
        handle_transport_event(&browser, child_event("S-widget", method, params));
    }
    let logs = browser
        .with_tab(TAB, |t| super::ops_logs::finalize_buffer(&t.logs, 0))
        .expect("tab");
    let seen: Vec<(&str, &str)> = logs["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| {
            (
                e["kind"].as_str().unwrap_or(""),
                e["text"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("console.log", "widget ready"),
            ("console.log", "step ready"),
            ("console.log", "another origin"),
            ("console.log", "sandboxed"),
            ("exception", "widget broke"),
            ("network_failed", "net::ERR_FAILED"),
        ]
    );
}

#[tokio::test]
async fn a_yield_replayed_after_a_gap_still_blocks_the_agent() {
    let (_, browser, port) = external_tab().await;
    handle_transport_event(&browser, TransportEvent::EventsLost { missed: 1 });
    handle_transport_event(
        &browser,
        TransportEvent::HumanYield {
            external_tab_id: 7,
            reason: "trusted_click".into(),
        },
    );
    assert!(matches!(
        browser.with_tab(TAB, |t| t.lifecycle_state.clone()),
        Some(TabLifecycleState::UserInControl { .. })
    ));
    assert_eq!(
        run(&port, "observe", json!({})).await["reason"],
        "user_in_control"
    );
}

/// Chrome reports a frame that moves to its own process as detached with the reason "swap", right
/// after its new session attached.
#[tokio::test]
async fn a_frame_swapped_to_its_own_process_keeps_its_session() {
    let (_, browser, _) = external_tab().await;
    attach_child(&browser, "S", "F", "https://widget.test/embed");
    let detach = |reason: &str| {
        handle_transport_event(
            &browser,
            TransportEvent::Cdp {
                target: CdpTarget::chrome_tab(7, None),
                method: "Page.frameDetached".into(),
                params: json!({"frameId": "F", "reason": reason}),
            },
        );
        browser.with_tab(TAB, |t| t.frame_sessions.contains_key("F"))
    };
    assert_eq!(detach("swap"), Some(true));
    assert_eq!(detach("remove"), Some(false));
}

/// Chrome can show a prerendered page: the tab strip then reports the new address, and the document
/// lives in another main frame.
#[tokio::test]
async fn a_tab_update_or_a_gap_forgets_the_main_frame() {
    let (_, browser, _) = external_tab().await;
    for event in [
        updated(Some("https://shop.test/next"), "Next", "complete"),
        TransportEvent::EventsLost { missed: 1 },
    ] {
        browser.with_tab(TAB, |t| t.main_frame_id = "OLD-MAIN".into());
        handle_transport_event(&browser, event);
        assert_eq!(main_frame(&browser), super::tab::UNRESOLVED_MAIN_FRAME);
    }
}

#[tokio::test]
async fn a_tab_a_person_holds_is_never_registered_for_another_thread() {
    let (_, browser, port) = external_tab().await;
    let take_over =
        || browser.register_external_tab("thr-b", TAB.to_owned(), &summary(), None, false);
    browser.with_tab(TAB, |t| t.live.active = true);
    assert_eq!(take_over(), Err("user_in_control"));
    assert_eq!(
        browser.with_tab(TAB, |t| (t.thread_key.clone(), t.live.active)),
        Some((THREAD.to_owned(), true))
    );

    // Given back, the tab can change threads, and its attached frames come along.
    browser.with_tab(TAB, |t| t.live.active = false);
    attach_child(&browser, "S", "F", "https://widget.test/embed");
    assert!(take_over().is_ok());
    assert_eq!(
        browser.with_tab(TAB, |t| (
            t.thread_key.clone(),
            t.frame_sessions.contains_key("F")
        )),
        Some(("thr-b".to_owned(), true))
    );
    assert_ne!(run(&port, "click", click()).await["kind"], "ok");
}

#[tokio::test]
async fn an_agent_op_is_refused_while_another_thread_drives_the_tab() {
    let (transport, _, port) = external_tab().await;
    port.presence_leases()
        .acquire_shared_tab("thr-b", TAB, None)
        .expect("free");
    assert_eq!(
        run(&port, "click", click()).await["reason"],
        PRESENCE_LEASE_CONFLICT_CODE
    );
    assert_eq!(transport.sent("Input.dispatchMouseEvent"), 0);
    // Giving the page its own answers back is never held up.
    assert_ne!(
        run(&port, "unroute", json!({})).await["reason"],
        PRESENCE_LEASE_CONFLICT_CODE
    );
}

#[tokio::test]
async fn a_frame_scope_ends_with_its_document() {
    let (_, browser, _) = external_tab().await;
    attach_child(&browser, "S", "F", "https://widget.test/embed");
    let scope = super::tab::FrameScope {
        frame_id: "F".into(),
        session_id: "S".into(),
        loader_id: "L-https://widget.test/embed".into(),
        card_gateway: false,
    };
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: TAB.into(),
        session_id: "ext:7".into(),
        external_tab_id: Some(7),
        request_id: String::new(),
        deadline: Instant::now() + Duration::from_secs(5),
        frame: None,
    };
    let open = || super::oopif::scope_is_open(&handle, &scope).is_ok();
    assert!(open());
    // The page's own session reported the blank document the frame started with.
    child_navigated(&browser, "ext:7", "F", "REAL-MAIN", "about:blank");
    child_navigated(&browser, "S", "F", "REAL-MAIN", "https://widget.test/embed");
    assert!(open());
    child_navigated(&browser, "S", "F", "REAL-MAIN", "https://widget.test/next");
    assert!(!open());
    // After lost events the last report may be out of date; it must not close the frame for good.
    handle_transport_event(&browser, TransportEvent::EventsLost { missed: 1 });
    assert!(open());
}

/// A page can log a password and clear it within milliseconds.
#[tokio::test]
async fn a_child_line_has_its_own_session_read_at_once_whatever_other_frames_do() {
    let (transport, browser, _) = external_tab().await;
    browser.with_tab(TAB, |t| t.main_frame_id = "REAL-MAIN".into());
    for (session, frame) in [("S", "F"), ("S-hung", "F-hung")] {
        attach_child(&browser, session, frame, "https://widget.test/embed");
        context(&browser, session, 1, frame, "https://widget.test");
    }
    let log = |session: &str| {
        handle_transport_event(
            &browser,
            child_event(
                session,
                "Runtime.consoleAPICalled",
                json!({"type": "log", "executionContextId": 1, "args": []}),
            ),
        );
    };
    // The clock stands still while the test only yields, so a read that waits never comes.
    tokio::time::pause();
    let settle = async || {
        for _ in 0..2000 {
            tokio::task::yield_now().await;
        }
    };
    settle().await;
    *transport.hung.lock().expect("hung") = Some("S-hung".into());
    let reads = |session: &str| {
        let calls = transport.calls.lock().expect("calls");
        calls
            .iter()
            .filter(|(target, method)| {
                method == "Page.createIsolatedWorld"
                    && target.session_id.as_deref() == Some(session)
            })
            .count()
    };
    log("S-hung");
    settle().await;
    assert_eq!((reads("S-hung"), reads("S")), (1, 0));
    // Lines that arrive before the read could run share it and one more.
    let asked = transport.sent("Page.getFrameTree");
    for _ in 0..50 {
        log("S");
    }
    settle().await;
    assert_eq!((reads("S-hung"), reads("S")), (1, 2));
    log("S");
    settle().await;
    assert_eq!((reads("S-hung"), reads("S")), (1, 3));
    assert_eq!(transport.sent("Page.getFrameTree"), asked);
}

/// A field too long to read makes the list incomplete; the values that were read still count.
#[tokio::test]
async fn values_of_an_incomplete_read_still_mask_later_lines() {
    let (transport, browser, _) = external_tab().await;
    browser.with_tab(TAB, |t| t.main_frame_id = "REAL-MAIN".into());
    attach_child(&browser, "S", "F", "https://widget.test/embed");
    context(&browser, "S", 1, "F", "https://widget.test");
    *transport.fields.lock().expect("fields") =
        Some(json!({"values": ["w1dget-pass"], "complete": false}));
    handle_transport_event(
        &browser,
        child_event(
            "S",
            "Runtime.consoleAPICalled",
            json!({"type": "log", "executionContextId": 1, "args": []}),
        ),
    );
    let known = super::test_support::eventually(|| async {
        browser.with_tab(TAB, |t| t.seen_secrets.contains(&"w1dget-pass".to_owned())) == Some(true)
    })
    .await;
    assert!(known);
}

/// The network record follows the tab's own session, and a gap in the events ends its open requests.
#[tokio::test]
async fn network_idle_waits_for_no_child_frame_and_no_lost_request() {
    let (_, browser, _) = external_tab().await;
    browser.with_tab(TAB, |t| t.main_frame_id = "REAL-MAIN".into());
    attach_child(&browser, "S", "F", "https://widget.test/embed");
    let request = |session: &str, frame: &str, id: &str| {
        handle_transport_event(
            &browser,
            child_event(
                session,
                "Network.requestWillBeSent",
                json!({
                    "requestId": id, "loaderId": "L", "frameId": frame, "type": "Fetch",
                    "documentURL": "https://shop.test/",
                    "request": {"method": "GET", "url": "https://shop.test/data"}
                }),
            ),
        );
    };
    let quiet = || {
        browser
            .with_tab(TAB, |t| {
                t.network.is_quiet(Instant::now() + Duration::from_secs(60))
            })
            .expect("tab")
    };
    request("S", "F", "1");
    assert!(quiet());
    request("ext:7", "REAL-MAIN", "2");
    assert!(!quiet());
    handle_transport_event(&browser, TransportEvent::EventsLost { missed: 1 });
    assert!(quiet());
}

/// A child frame's cookies follow the rule of the tab's own: a preference is no secret.
#[tokio::test]
async fn a_child_frames_session_cookie_is_masked_and_its_preferences_are_not() {
    let (transport, browser, _) = external_tab().await;
    browser.with_tab(TAB, |t| t.main_frame_id = "REAL-MAIN".into());
    attach_child(&browser, "S", "F", "https://widget.test/embed");
    context(&browser, "S", 1, "F", "https://widget.test");
    *transport.fields.lock().expect("fields") =
        Some(json!({"values": ["w1dget-pass"], "complete": true}));
    handle_transport_event(
        &browser,
        child_event(
            "S",
            "Runtime.consoleAPICalled",
            json!({"type": "log", "executionContextId": 1, "args": []}),
        ),
    );
    let read = super::test_support::eventually(|| async {
        browser.with_tab(TAB, |t| !t.seen_secrets.is_empty()) == Some(true)
    })
    .await;
    assert!(read);
    assert_eq!(
        browser.with_tab(TAB, |t| t.seen_secrets.to_vec()),
        Some(vec![
            "w1dget-pass".to_owned(),
            "s3ss10n-widget-77".to_owned()
        ])
    );
}

/// A new document in the tab strip leaves no screenshot whose pixels could be clicked.
#[tokio::test]
async fn a_screenshot_point_is_stale_after_the_tab_moved_on() {
    let (transport, browser, port) = external_tab().await;
    let pixel = json!({"target": {"kind": "point", "point": {"x": 10, "y": 10, "coordinateSpace": "screenshot"}}});
    remember_document(&browser);
    assert_eq!(run(&port, "click", pixel.clone()).await["kind"], "ok");
    let sent = transport.sent("Input.dispatchMouseEvent");
    update_tab(&browser, Some("https://shop.test/next"), "Next", "complete");
    assert_eq!(
        run(&port, "click", pixel).await["reason"],
        "stale_reference"
    );
    assert_eq!(transport.sent("Input.dispatchMouseEvent"), sent);
}

/// Only the host's own reading scripts, unchanged, are declared as anything but an act.
#[tokio::test]
async fn a_script_effect_is_declared_for_the_hosts_own_scripts_only() {
    use super::script_effect::{Effect, effect_of, looking};
    use super::scripts;
    let call = |function: &str| {
        let params = json!({"functionDeclaration": function});
        effect_of("Runtime.callFunctionOn", &params)
    };
    let edited = format!("{} ", scripts::OBSERVE_FN);
    for (function, effect) in [
        (scripts::OBSERVE_FN, Effect::Read),
        (scripts::PAGE_WITNESS_FN, Effect::Read),
        (super::ops::FILTER_IDS_IN_SCOPE_FN, Effect::Read),
        (scripts::CENTER_BY_ID_FN, Effect::HitTest),
        (super::ops_input::HOLDS_FOCUS_FN, Effect::Read),
        (scripts::SET_VALUE_BY_ID_FN, Effect::Act),
        (scripts::SELECT_OPTION_BY_ID_FN, Effect::Act),
        (scripts::REPLACE_FIELD_FN, Effect::Act),
        (scripts::PASTE_VIRTUAL_FN, Effect::Act),
        (scripts::SELECT_TEXT_BY_ID_FN, Effect::Act),
        (&edited, Effect::Act),
        ("(function () { return document.title; })", Effect::Act),
    ] {
        assert_eq!(call(function), effect, "{function:.60}");
    }
    let observed = looking(async { call(scripts::OBSERVE_FN) }).await;
    assert_eq!(observed, Effect::Observe);
    let read = json!({"functionDeclaration": scripts::PAGE_WITNESS_FN});
    assert_eq!(effect_of("Runtime.evaluate", &read), Effect::Act);
}

/// Back to an origin the person took away is refused like a navigation there.
#[tokio::test]
async fn history_never_leads_to_a_revoked_origin() {
    let (transport, browser, port) = external_tab().await;
    let session = browser.grant_session_for(THREAD).to_owned();
    browser
        .origin_grants
        .revoke_origin(&session, "https://bank.test/")
        .expect("revoked");
    let back = run(&port, "history", json!({"direction": "back"})).await;
    assert_eq!(back["reason"], "origin_grant_revoked", "{back}");
    assert_eq!(transport.sent("Page.navigateToHistoryEntry"), 0);
}

/// Frames of another origin that share the page's process log on the page's own session.
#[tokio::test]
async fn frames_in_the_pages_process_keep_the_log_rules_of_child_frames() {
    let (transport, browser, _) = external_tab().await;
    browser.with_tab(TAB, |t| t.main_frame_id = "REAL-MAIN".into());
    for (frame, parent, url) in [
        ("F-same", "REAL-MAIN", "https://shop.test/part"),
        ("F-blank", "REAL-MAIN", "about:blank"),
        ("F-widget", "REAL-MAIN", "https://widget.shop.test/embed"),
        (
            "F-checkout",
            "F-widget",
            "https://widget.shop.test/checkout",
        ),
        ("F-login", "REAL-MAIN", "https://login.shop.test/"),
        ("F-in-login", "F-login", "https://widget.shop.test/embed"),
    ] {
        child_navigated(&browser, "ext:7", frame, parent, url);
    }
    let (shop, widget) = ("https://shop.test", "https://widget.shop.test");
    for (id, frame, origin) in [
        (1, "REAL-MAIN", shop),
        (2, "F-same", shop),
        (3, "F-blank", shop),
        (4, "F-widget", widget),
        (5, "F-checkout", widget),
        (6, "F-login", "https://login.shop.test"),
        (7, "F-in-login", widget),
    ] {
        context(&browser, "ext:7", id, frame, origin);
        handle_transport_event(
            &browser,
            child_event(
                "ext:7",
                "Runtime.consoleAPICalled",
                json!({"type": "log", "executionContextId": id, "args": [{"type": "string", "value": frame}]}),
            ),
        );
    }
    // A failed request keeps the frame it was made for, though its end names none.
    for (id, frame) in [("1", "F-widget"), ("2", "F-login"), ("3", "REAL-MAIN")] {
        for (method, params) in [
            (
                "Network.requestWillBeSent",
                json!({"requestId": id, "frameId": frame, "request": {"method": "GET", "url": "https://shop.test/a.js"}}),
            ),
            (
                "Network.loadingFailed",
                json!({"requestId": id, "errorText": format!("failed in {frame}")}),
            ),
        ] {
            handle_transport_event(&browser, child_event("ext:7", method, params));
        }
    }
    let logged = browser
        .with_tab(TAB, |t| t.logs.texts_by_child())
        .expect("tab");
    let line = |child: Option<&str>, text: &str| (child.map(str::to_owned), text.to_owned());
    assert_eq!(
        logged,
        [
            line(None, "REAL-MAIN"),
            line(None, "F-same"),
            line(None, "F-blank"),
            line(Some("F-widget"), "F-widget"),
            line(Some("F-widget"), "failed in F-widget"),
            line(None, "failed in REAL-MAIN"),
        ]
    );
    // The frame's fields are read on the page's own target: "ext:7" is no session Chrome knows.
    let read = super::test_support::eventually(|| async {
        transport.sent("Page.createIsolatedWorld") > 0
    })
    .await;
    assert!(read);
    let calls = transport.calls.lock().expect("calls");
    assert!(calls.iter().all(|(target, _)| target.session_id.is_none()));
}
