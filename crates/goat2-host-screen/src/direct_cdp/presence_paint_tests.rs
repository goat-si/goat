//! End-to-end deterministic unit tests for `BrowserPresenceLeaseRegistry` and the Unpainted-Tab
//! Guard wired into `DirectCdpTabPort`, `ops`, `ops_screenshot`, `ops_live`, and `events_transport`.

use crate::direct_cdp::test_support::browser_policy;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{
    LiveViewInputEvent, LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton,
};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::browser::{Browser, SessionRole};
use super::egress::AgentPolicy;
use super::events::handle_transport_event;
use super::guard::LoopbackGrants;
use super::lifecycle::{ExternalTabSummary, HeadlessChromiumLifecycle};
use super::paint_guard::{PaintReadiness, TabPaintState, UNPAINTED_TAB_CODE};
use super::port::{DirectCdpConfig, DirectCdpTabPort};
use super::presence_lease::{LeaseOwnerKind, PRESENCE_LEASE_CONFLICT_CODE};
use super::scripts;
use super::socks::{EgressProxy, ProxyConfig};
use super::tab::{Context, Controller, PendingDialog, TabEntry};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};

struct RecordingTransport {
    calls: Arc<Mutex<Vec<String>>>,
    layout_viewport: Arc<Mutex<(u32, u32)>>,
    jpeg_b64: String,
    probe_result: Arc<Mutex<Option<Value>>>,
    /// The browser counts as gone once this is dropped.
    events: Mutex<Option<mpsc::UnboundedSender<TransportEvent>>>,
}

impl RecordingTransport {
    fn new(width: u32, height: u32) -> Self {
        let mut jpeg = Vec::new();
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([32, 64, 96]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
            .encode_image(&img)
            .expect("encode tiny jpeg");
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            layout_viewport: Arc::new(Mutex::new((width, height))),
            jpeg_b64: base64::engine::general_purpose::STANDARD.encode(jpeg),
            probe_result: Arc::new(Mutex::new(None)),
            events: Mutex::default(),
        }
    }
}

#[async_trait]
impl CdpTransport for RecordingTransport {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.calls.lock().expect("calls").push(method.to_owned());
        match method {
            "Page.captureScreenshot" => Ok(json!({ "data": self.jpeg_b64 })),
            "Page.getLayoutMetrics" => {
                let (w, h) = *self.layout_viewport.lock().expect("viewport");
                Ok(json!({
                    "cssLayoutViewport": { "clientWidth": w, "clientHeight": h },
                    "cssVisualViewport": { "clientWidth": w, "clientHeight": h, "offsetX": 0, "offsetY": 0, "scale": 1 }
                }))
            }
            "Page.createIsolatedWorld" => Ok(json!({ "executionContextId": 99 })),
            "Runtime.callFunctionOn" => {
                let decl = params
                    .get("functionDeclaration")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if decl.contains("performance.getEntriesByType('paint')")
                    && let Some(val) = self.probe_result.lock().expect("probe").clone()
                {
                    return Ok(json!({ "result": { "value": val } }));
                }
                // A page with nothing to hide.
                let value = match decl {
                    scripts::SENSITIVE_VALUES_FN => json!({"values": [], "complete": true}),
                    scripts::COLLECT_REDACTION_FN => json!({
                        "ok": true, "origin": "https://example.test", "dpr": 1.0,
                        "viewportWidth": 1280.0, "viewportHeight": 720.0, "scrollX": 0.0, "scrollY": 0.0,
                        "docWidth": 1280.0, "docHeight": 720.0, "fields": [], "texts": [], "opaque": [],
                        "overflow": false,
                    }),
                    _ => Value::Null,
                };
                Ok(json!({ "result": { "value": value } }))
            }
            "Network.getCookies" => Ok(json!({ "cookies": [] })),
            "DOM.getDocument" => Ok(json!({ "root": { "nodeType": 9, "nodeName": "#document" } })),
            "Page.getNavigationHistory" => {
                Ok(json!({ "currentIndex": 0, "entries": [{ "id": 1 }] }))
            }
            "Input.dispatchMouseEvent" | "Input.dispatchKeyEvent" | "Page.reload" => Ok(json!({})),
            _ => Ok(json!({})),
        }
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

async fn make_port_with_tab(
    transport: Arc<RecordingTransport>,
    paint_state: TabPaintState,
    nav_phase: &'static str,
    live_active: bool,
) -> (DirectCdpTabPort, Arc<Browser>, Value) {
    let (events, rx) = mpsc::unbounded_channel();
    *transport.events.lock().expect("events") = Some(events);
    let policy: Arc<dyn Fn() -> AgentPolicy + Send + Sync> = Arc::new(|| AgentPolicy {
        agent_access: true,
        ..AgentPolicy::default()
    });
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let browser = Browser::from_external_transport(
        transport,
        lifecycle,
        rx,
        policy.clone(),
        false,
        "chrome".to_owned(),
        (8, 32),
    );
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: false,
        authorize_loopback: None,
        policy,
        lookup: None,
    })
    .await
    .expect("proxy");
    let ctx = Arc::new(Context {
        id: "ctx-1".to_owned(),
        thread_key: "thr-1".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: Some(proxy),
    });
    let tab_ref = json!({"threadId": "thr-1", "tabId": "tab-1", "generation": 1});
    {
        let mut st = browser.state.lock().expect("state");
        st.sessions
            .insert("ext:77".to_owned(), SessionRole::Tab("tab-1".to_owned()));
        let mut live = super::ops_live::LiveState::default();
        live.active = live_active;
        st.tabs.insert(
            "tab-1".to_owned(),
            TabEntry {
                target_id: "ext:77".to_owned(),
                external_tab_id: Some(77),
                main_frame_id: "main".to_owned(),
                url: "https://example.test".to_owned(),
                title: "Example".to_owned(),
                nav_phase,
                controller: if live_active {
                    Controller::Human
                } else {
                    Controller::Agent
                },
                live,
                paint_state,
                load_fired: nav_phase != "loading",
                ..super::stability_transport_tests::attached_tab(ctx, "ext:77")
            },
        );
    }
    let port = DirectCdpTabPort::from_browser(
        browser.clone(),
        DirectCdpConfig::for_host(None, None),
        browser_policy(1, &[]),
    )
    .await;
    (port, browser, tab_ref)
}

async fn live_frame(
    port: &DirectCdpTabPort,
    tab_ref: &Value,
    id: &str,
    deadline: Instant,
) -> Value {
    let body = req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70}));
    port.dispatch_for_test("thr-1", "live_frame", id, &body, deadline)
        .await
}

fn req_map(v: Value) -> Map<String, Value> {
    v.as_object().expect("json object").clone()
}

#[tokio::test]
async fn presence_lease_blocks_all_effecting_ops_including_close_and_claim_until_released() {
    let transport = Arc::new(RecordingTransport::new(1280, 720));
    let mut painted = TabPaintState::default();
    painted.mark_painted();
    painted.mark_hidden(false);
    painted.record_viewport(1280, 720);
    let (port, _browser, tab_ref) =
        make_port_with_tab(transport.clone(), painted, "loaded", false).await;

    let deadline = Instant::now() + Duration::from_secs(5);
    let hold = |holder: &str, kind| {
        let time = Some(Duration::from_secs(30));
        let lease = port
            .presence_leases()
            .acquire("thr-1", "tab-1", holder, kind, time);
        lease.expect("lease").lease_id
    };
    let let_go = |lease, holder: &str| {
        let released = port
            .presence_leases()
            .release("thr-1", "tab-1", lease, holder);
        assert_eq!(released, Ok(true));
    };
    let ask = async |id: &str, op: &str, mut body: Value| {
        body["tabRef"] = tab_ref.clone();
        port.dispatch_for_test("thr-1", op, id, &req_map(body), deadline)
            .await
    };
    let click = json!({"target": {"kind": "point", "point": {"x": 10, "y": 10}}});

    // 1. Human lease blocks agent click, claim, navigate, and close with user_in_control.
    let human_lease = hold("viewer-1", LeaseOwnerKind::HumanLocal);
    for (op, body) in [
        ("click", click.clone()),
        ("claim", json!({})),
        ("navigate", json!({"url": "https://example.test/next"})),
        ("close", json!({})),
    ] {
        let out = ask("req-1", op, body).await;
        assert_eq!(out["kind"], "refused", "op={op} out={out}");
        assert_eq!(out["reason"], "user_in_control", "op={op} out={out}");
    }
    assert!(
        transport.calls.lock().expect("calls").is_empty(),
        "no CDP calls may be sent while a conflicting presence lease is live"
    );

    // 2. Release human lease; acquire conflicting second-agent lease -> presence_lease_conflict.
    let_go(human_lease, "viewer-1");
    let other_agent = hold("other-agent-session", LeaseOwnerKind::Agent);
    let click_conflict = ask("req-2", "click", click).await;
    assert_eq!(click_conflict["kind"], "refused");
    assert_eq!(click_conflict["reason"], PRESENCE_LEASE_CONFLICT_CODE);

    // 3. After releasing the conflicting lease, agent claim succeeds.
    let_go(other_agent, "other-agent-session");
    let claim_ok = ask("req-3", "claim", json!({})).await;
    assert_eq!(claim_ok["kind"], "ok", "{claim_ok}");
}

#[tokio::test]
async fn unpainted_tab_guard_rejects_unpainted_hidden_discarded_and_zero_viewport_then_passes_when_painted()
 {
    let transport = Arc::new(RecordingTransport::new(1280, 720));
    let mut state = TabPaintState::default();
    state.mark_unpainted();
    let (port, browser, tab_ref) =
        make_port_with_tab(transport.clone(), state, "loading", false).await;
    let deadline = Instant::now() + Duration::from_secs(5);

    // 1. Unpainted loading tab rejects click, screenshot, and live_frame with unpainted_tab.
    for (op, body) in [
        (
            "click",
            json!({"tabRef": tab_ref, "target": {"kind": "point", "point": {"x": 10, "y": 10}}}),
        ),
        ("screenshot", json!({"tabRef": tab_ref})),
        (
            "live_frame",
            json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70}),
        ),
    ] {
        let out = port
            .dispatch_for_test("thr-1", op, "req-unpainted", &req_map(body), deadline)
            .await;
        assert_eq!(out["kind"], "refused", "op={op} out={out}");
        assert_eq!(out["reason"], UNPAINTED_TAB_CODE, "op={op} out={out}");
    }
    let sent_calls = transport.calls.lock().expect("calls").clone();
    assert!(
        !sent_calls
            .iter()
            .any(|m| m.starts_with("Input.") || m == "Page.captureScreenshot"),
        "unpainted guard must reject before sending CDP input or capture; saw {sent_calls:?}"
    );

    // 2. A click sent while the page loads waits for its first paint, then everything passes.
    let point = json!({"kind": "point", "point": {"x": 10, "y": 10}});
    let click = req_map(json!({"tabRef": tab_ref, "target": point}));
    let paints = async {
        browser.with_tab("tab-1", |t| {
            t.paint_state.mark_painted();
            t.changed.notify_waiters();
        })
    };
    let clicks = port.dispatch_for_test("thr-1", "click", "req-early", &click, deadline);
    let (clicked, _) = tokio::join!(clicks, paints);
    assert_ne!(clicked["reason"], UNPAINTED_TAB_CODE, "{clicked}");
    browser.with_tab("tab-1", |t| t.nav_phase = "loaded");
    let frame_ok = live_frame(&port, &tab_ref, "req-painted", deadline).await;
    assert_eq!(frame_ok["kind"], "ok", "{frame_ok}");

    // 3. Live TabUpdated marking minimized -> fails closed with unpainted_tab!
    let set_minimized = |minimized: bool| {
        let event = TransportEvent::TabUpdated {
            external_tab_id: 77,
            url: None,
            title: None,
            status: Some("complete".to_owned()),
            discarded: false,
            minimized: Some(minimized),
        };
        handle_transport_event(&browser, event);
    };
    set_minimized(true);
    let min_refused = live_frame(&port, &tab_ref, "req-min", deadline).await;
    assert_eq!(min_refused["kind"], "refused");
    assert_eq!(min_refused["reason"], UNPAINTED_TAB_CODE);

    // 4. Unminimize, then zero-size layout viewport -> live_frame rejects with unpainted_tab!
    set_minimized(false);
    *transport.layout_viewport.lock().expect("viewport") = (0, 720);
    let zero_vp = live_frame(&port, &tab_ref, "req-zero-vp", deadline).await;
    assert_eq!(zero_vp["kind"], "refused");
    assert_eq!(zero_vp["reason"], UNPAINTED_TAB_CODE);

    // 5. Recovering viewport to non-zero unblocks live_frame cleanly (transient 0x0 does not brick tab).
    *transport.layout_viewport.lock().expect("viewport") = (1280, 720);
    let recovered_vp = live_frame(&port, &tab_ref, "req-recovered-vp", deadline).await;
    assert_eq!(recovered_vp["kind"], "ok", "{recovered_vp}");

    // 6. A hidden document that is still loading fails closed, then recovers once it is visible. (A
    // loaded one is a usable background tab: external_tab_tests.rs.)
    browser.with_tab("tab-1", |t| {
        t.paint_state.mark_hidden(true);
    });
    let set_probe = |visibility: &str, ready: &str| {
        *transport.probe_result.lock().expect("probe") = Some(json!({
            "visibilityState": visibility, "readyState": ready, "innerWidth": 1280, "innerHeight": 720,
            "paintEntries": 1, "hasBody": true,
        }));
    };
    set_probe("hidden", "loading");
    let still_hidden = live_frame(&port, &tab_ref, "req-dom-hidden", deadline).await;
    assert_eq!(still_hidden["kind"], "refused");
    assert_eq!(still_hidden["reason"], UNPAINTED_TAB_CODE);

    set_probe("visible", "complete");
    let recovered_vis = live_frame(&port, &tab_ref, "req-dom-visible", deadline).await;
    assert_eq!(recovered_vis["kind"], "ok", "{recovered_vis}");

    // 7. Another document that takes over while a click waits never gets it, however ready it is.
    transport.calls.lock().expect("calls").clear();
    let deadline = Instant::now() + Duration::from_secs(5);
    for in_one_event in [true, false] {
        browser.with_tab("tab-1", |t| {
            t.nav_phase = "loading";
            t.paint_state.mark_unpainted();
        });
        let takes_over = async {
            if in_one_event {
                let event = TransportEvent::TabUpdated {
                    external_tab_id: 77,
                    url: Some("https://example.test/other".to_owned()),
                    title: None,
                    status: Some("complete".to_owned()),
                    discarded: false,
                    minimized: Some(false),
                };
                return handle_transport_event(&browser, event);
            }
            browser.with_tab("tab-1", |t| {
                t.invalidate_document();
                t.paint_state.mark_painted();
                t.changed.notify_waiters();
            });
        };
        let clicks = port.dispatch_for_test("thr-1", "click", "req-late", &click, deadline);
        let (clicked, ()) = tokio::join!(clicks, takes_over);
        assert_eq!(clicked["reason"], UNPAINTED_TAB_CODE, "{clicked}");
    }
    let sent = transport.calls.lock().expect("calls").clone();
    assert!(!sent.iter().any(|m| m.starts_with("Input.")), "{sent:?}");
}

#[tokio::test]
async fn human_input_allows_recovery_reload_and_key_release_on_discarded_tab_but_gates_clicks() {
    let transport = Arc::new(RecordingTransport::new(1280, 720));
    let discarded = TabPaintState::from_external_summary(&ExternalTabSummary {
        external_tab_id: 77,
        window_id: 1,
        url: "https://example.test".into(),
        pending_url: None,
        status: Some("unloaded".into()),
        title: "Example".into(),
        active: true,
        pinned: false,
        incognito: false,
        discarded: true,
        window_minimized: Some(false),
        group_id: None,
        agent_owned: true,
    });
    let (port, _browser, tab_ref) =
        make_port_with_tab(transport.clone(), discarded, "loaded", true).await;
    let deadline = Instant::now() + Duration::from_secs(5);

    let human_input = async |id: &str, event: Value, deadline: Instant| {
        let body = req_map(json!({ "tabRef": tab_ref, "event": event }));
        port.dispatch_for_test("thr-1", "human_input", id, &body, deadline)
            .await
    };

    // Interactive mouse down on discarded tab is rejected with unpainted_tab.
    let down_ev = serde_json::to_value(LiveViewInputEvent::Mouse {
        action: LiveViewMouseAction::Down,
        x: 10,
        y: 10,
        button: LiveViewMouseButton::Left,
        buttons: 1,
        click_count: 1,
        modifiers: 0,
    })
    .expect("serialize mouse down");
    let down = human_input("req-down", down_ev, deadline).await;
    assert_eq!(down["kind"], "refused", "{down}");
    assert_eq!(down["reason"], UNPAINTED_TAB_CODE);

    // Key up release is exempt so held keys never stick down.
    let key_up_ev = serde_json::to_value(LiveViewInputEvent::Key {
        action: LiveViewKeyAction::Up,
        key: "Shift".into(),
        code: "ShiftLeft".into(),
        key_code: None,
        text: None,
        modifiers: 0,
    })
    .expect("serialize key up");
    let key_up = human_input("req-up", key_up_ev, deadline).await;
    assert_eq!(key_up["kind"], "ok", "{key_up}");

    // History navigation is exempt so the user can navigate back out of an unpainted/discarded tab.
    let history_ev = serde_json::to_value(LiveViewInputEvent::History {
        direction: goat2_contracts::LiveViewHistoryDirection::Back,
    })
    .expect("serialize history");
    let history = human_input("req-history", history_ev, deadline).await;
    assert_eq!(history["kind"], "ok", "{history}");

    // Reload is exempt so the user can recover a discarded/unpainted tab (passes guard & dispatches Page.reload).
    let reload_ev = serde_json::to_value(LiveViewInputEvent::Reload {
        ignore_cache: Some(false),
    })
    .expect("serialize reload");
    let reload = human_input(
        "req-reload",
        reload_ev,
        Instant::now() + Duration::from_millis(300),
    )
    .await;
    assert_ne!(
        reload.get("reason").and_then(Value::as_str),
        Some(UNPAINTED_TAB_CODE),
        "reload must not be blocked by unpainted_tab guard: {reload}"
    );
    assert!(
        transport
            .calls
            .lock()
            .expect("calls")
            .iter()
            .any(|m| m == "Page.reload"),
        "reload must dispatch Page.reload through CDP"
    );
}

#[tokio::test]
async fn unpainted_guard_fails_closed_without_stalling_when_modal_dialog_is_open() {
    let transport = Arc::new(RecordingTransport::new(1280, 720));
    let mut state = TabPaintState::default();
    state.mark_unpainted();
    let (port, browser, tab_ref) =
        make_port_with_tab(transport.clone(), state, "loaded", false).await;
    browser.with_tab("tab-1", |t| {
        t.dialog = Some(PendingDialog {
            seq: 1,
            kind: "alert".into(),
            message: "[redacted]".into(),
            origin: None,
            url: None,
        });
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let out = port
        .dispatch_for_test(
            "thr-1",
            "click",
            "req-dialog",
            &req_map(
                json!({"tabRef": tab_ref, "target": {"kind": "point", "point": {"x": 5, "y": 5}}}),
            ),
            deadline,
        )
        .await;
    assert_eq!(out["kind"], "refused", "{out}");
    assert_eq!(out["reason"], UNPAINTED_TAB_CODE);
    assert!(
        transport.calls.lock().expect("calls").is_empty(),
        "must not invoke Runtime.callFunctionOn while a modal dialog pauses the renderer"
    );
}

#[tokio::test]
async fn unpainted_loaded_tab_promotes_via_probe_when_actually_painted() {
    let transport = Arc::new(RecordingTransport::new(1280, 720));
    *transport.probe_result.lock().expect("probe") = Some(json!({
        "visibilityState": "visible",
        "readyState": "complete",
        "innerWidth": 1280,
        "innerHeight": 720,
        "paintEntries": 1,
        "hasBody": true
    }));
    // A tab in the person's Chrome, and one of GOAT browser.
    for external_tab_id in [Some(77), None] {
        let mut state = TabPaintState::default();
        state.mark_unpainted();
        let (port, browser, tab_ref) =
            make_port_with_tab(transport.clone(), state, "loaded", false).await;
        browser.with_tab("tab-1", |t| t.external_tab_id = external_tab_id);

        let deadline = Instant::now() + Duration::from_secs(5);
        let out = live_frame(&port, &tab_ref, "req-probe-pass", deadline).await;
        assert_eq!(out["kind"], "ok", "{external_tab_id:?} {out}");
        assert_eq!(
            browser.with_tab("tab-1", |t| t.paint_state.readiness),
            Some(PaintReadiness::Painted)
        );
    }
}
