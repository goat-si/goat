//! External (Chrome MV3) tabs: document invalidation from tab updates, the background paint probe,
//! recovery from lost events, presence leases and child-session logs, over a scripted transport.

use super::browser::Browser;
use super::egress::AgentPolicy;
use super::events::handle_transport_event;
use super::lifecycle::{ExternalTabSummary, HeadlessChromiumLifecycle};
use super::port::{DirectCdpConfig, DirectCdpTabPort};
use super::presence_lease::{LeaseOwnerKind, PRESENCE_LEASE_CONFLICT_CODE};
use super::tab::{FileChooserEvent, TabHandle, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use async_trait::async_trait;
use goat2_contracts::screen_relay::ScreenBrowserPolicy;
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
        Ok(match method {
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
            "Runtime.callFunctionOn"
                if params["functionDeclaration"]
                    .as_str()
                    .is_some_and(|f| f.contains("getEntriesByType('paint')")) =>
            {
                json!({"result": {"value": self.probe.lock().expect("probe").clone()}})
            }
            "Page.getLayoutMetrics" => {
                json!({"cssLayoutViewport": {"clientWidth": 1280, "clientHeight": 720}})
            }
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
        title: "Shop".into(),
        active: false,
        pinned: false,
        incognito: false,
        discarded: false,
        window_minimized: false,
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
    });
    let (_events, rx) = mpsc::unbounded_channel();
    let browser = Browser::from_external_transport(
        transport.clone(),
        Arc::new(HeadlessChromiumLifecycle::new(transport.clone())),
        rx,
        Arc::new(AgentPolicy::default),
        false,
        "chrome".to_owned(),
        (8, 32),
    );
    // The event task drops every tab once its sender is gone; these tests feed events directly.
    browser.shutdown().await;
    browser
        .register_external_tab(THREAD, TAB.to_owned(), &summary(), false)
        .expect("registered");
    let port = DirectCdpTabPort::from_browser(
        browser.clone(),
        DirectCdpConfig::for_host(None, None),
        ScreenBrowserPolicy {
            generation: 1,
            agent_access: true,
            blocked_browser_hosts: Vec::new(),
        },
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
        minimized: false,
    }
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
            t.pending_file_chooser = Some(FileChooserEvent {
                session_id: None,
                frame_id: "REAL-MAIN".into(),
                backend_node_id: 4,
                mode: "selectSingle".into(),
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
    handle_transport_event(
        &browser,
        updated(Some("https://shop.test/"), "Shop", "loading"),
    );
    assert!(forgot_document(&browser));
    assert_eq!(generations(&browser), (doc + 1, surface + 1));

    // The same load goes on: a title arrives, then the page completes.
    remember_document(&browser);
    handle_transport_event(
        &browser,
        updated(Some("https://shop.test/"), "Shop!", "loading"),
    );
    handle_transport_event(
        &browser,
        updated(Some("https://shop.test/"), "Shop!", "complete"),
    );
    handle_transport_event(
        &browser,
        updated(Some("https://shop.test/#cart"), "Shop!", "complete"),
    );
    assert!(!forgot_document(&browser));
    assert_eq!(generations(&browser), (doc + 1, surface + 1));

    // A navigation whose loading update never came: the new address alone is enough.
    handle_transport_event(
        &browser,
        updated(Some("https://shop.test/pay"), "Pay", "complete"),
    );
    assert!(forgot_document(&browser));
    assert_eq!(generations(&browser), (doc + 2, surface + 2));
}

#[tokio::test]
async fn a_loaded_background_tab_takes_input_but_blank_unloaded_and_minimized_ones_do_not() {
    let (transport, browser, port) = external_tab().await;
    // After any navigation the tab is unpainted, and a background tab never reports a paint.
    let navigated = || {
        handle_transport_event(&browser, updated(None, "Shop", "loading"));
        handle_transport_event(&browser, updated(None, "Shop", "complete"));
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
                minimized,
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
        .acquire_shared_tab("thr-b", TAB)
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
    assert!(leases.acquire_shared_tab("thr-b", TAB).is_ok());
}

fn child_event(session: &str, method: &str, params: Value) -> TransportEvent {
    TransportEvent::Cdp {
        target: CdpTarget::chrome_tab(7, Some(session.to_owned())),
        method: method.to_owned(),
        params,
    }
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
    attach_child(
        &browser,
        "S-widget",
        "F-widget",
        "https://widget.test/embed",
    );
    attach_child(&browser, "S-pay", "F-pay", "https://js.stripe.com/v3");
    attach_child(&browser, "S-early", "F-early", "");
    let line = |text: &str| json!({"type": "log", "args": [{"type": "string", "value": text}]});
    for (session, text) in [
        ("S-widget", "widget ready"),
        ("S-pay", "card 4242"),
        ("S-early", "unknown address"),
    ] {
        handle_transport_event(
            &browser,
            child_event(session, "Runtime.consoleAPICalled", line(text)),
        );
    }
    handle_transport_event(
        &browser,
        child_event(
            "S-widget",
            "Runtime.exceptionThrown",
            json!({"exceptionDetails": {"text": "widget broke"}}),
        ),
    );
    for (method, params) in [
        (
            "Network.requestWillBeSent",
            json!({"requestId": "1", "request": {"method": "GET", "url": "https://widget.test/a.js"}}),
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
