//! End-to-end deterministic unit tests for `BrowserPresenceLeaseRegistry` and the Unpainted-Tab
//! Guard wired into `DirectCdpTabPort`, `ops`, `ops_screenshot`, `ops_live`, and `events_transport`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{
    LiveViewInputEvent, LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton,
    screen_relay::ScreenBrowserPolicy,
};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::browser::{Browser, SessionRole};
use super::egress::AgentPolicy;
use super::events::handle_transport_event;
use super::guard::LoopbackGrants;
use super::lifecycle::{ExternalTabSummary, HeadlessChromiumLifecycle};
use super::paint_guard::{PaintReadiness, TabPaintState, UNPAINTED_TAB_CODE};
use super::port::{DirectCdpConfig, DirectCdpTabPort};
use super::presence_lease::{LeaseOwnerKind, PRESENCE_LEASE_CONFLICT_CODE};
use super::socks::{EgressProxy, ProxyConfig};
use super::tab::{Context, Controller, PendingDialog, TabEntry, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};

struct RecordingTransport {
    calls: Arc<Mutex<Vec<String>>>,
    layout_viewport: Arc<Mutex<(u32, u32)>>,
    jpeg_b64: String,
    probe_result: Arc<Mutex<Option<Value>>>,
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
                Ok(json!({ "result": { "value": null } }))
            }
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
    let (_tx, rx) = mpsc::unbounded_channel();
    let policy: Arc<dyn Fn() -> AgentPolicy + Send + Sync> = Arc::new(AgentPolicy::default);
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
                tab_id: "tab-1".to_owned(),
                thread_key: "thr-1".to_owned(),
                generation: 1,
                target_id: "ext:77".to_owned(),
                session_id: "ext:77".to_owned(),
                external_tab_id: Some(77),
                agent_owned: true,
                lifecycle_state: TabLifecycleState::Attached,
                must_look_again: false,
                frame_sessions: HashMap::new(),
                main_frame_id: "main".to_owned(),
                context: ctx,
                url: "https://example.test".to_owned(),
                title: "Example".to_owned(),
                loader_id: None,
                nav_phase,
                surface_generation: 1,
                doc_generation: 1,
                controller: if live_active {
                    Controller::Human
                } else {
                    Controller::Agent
                },
                live,
                logs: Default::default(),
                network: Default::default(),
                routes: Default::default(),
                downloads: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: Vec::new(),
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                dialog_seq: 0,
                emulation: None,
                world: None,
                pierced_closed_nodes: Default::default(),
                oopif: Default::default(),
                pending_file_chooser: None,
                screenshot_scale: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                paint_state,
                changed: Arc::new(Notify::new()),
                load_fired: nav_phase != "loading",
            },
        );
    }
    let port = DirectCdpTabPort::from_browser(
        browser.clone(),
        DirectCdpConfig::for_host(None, None),
        ScreenBrowserPolicy {
            generation: 1,
            agent_access: true,
            blocked_browser_hosts: Vec::new(),
            capture_redaction: None,
        },
    )
    .await;
    (port, browser, tab_ref)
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

    // 1. Human lease blocks agent click, claim, navigate, and close with user_in_control.
    let human_lease = port
        .presence_leases()
        .acquire(
            "thr-1",
            "tab-1",
            "viewer-1",
            LeaseOwnerKind::HumanLocal,
            Some(Duration::from_secs(30)),
        )
        .expect("human lease");

    let deadline = Instant::now() + Duration::from_secs(5);
    for (op, body) in [
        (
            "click",
            json!({"tabRef": tab_ref, "target": {"kind": "point", "point": {"x": 10, "y": 10}}}),
        ),
        ("claim", json!({"tabRef": tab_ref})),
        (
            "navigate",
            json!({"tabRef": tab_ref, "url": "https://example.test/next"}),
        ),
        ("close", json!({"tabRef": tab_ref})),
    ] {
        let out = port
            .dispatch_for_test("thr-1", op, "req-1", &req_map(body), deadline)
            .await;
        assert_eq!(out["kind"], "refused", "op={op} out={out}");
        assert_eq!(out["reason"], "user_in_control", "op={op} out={out}");
    }
    assert!(
        transport.calls.lock().expect("calls").is_empty(),
        "no CDP calls may be sent while a conflicting presence lease is live"
    );

    // 2. Release human lease; acquire conflicting second-agent lease -> presence_lease_conflict.
    assert_eq!(
        port.presence_leases()
            .release("thr-1", "tab-1", human_lease.lease_id, "viewer-1"),
        Ok(true)
    );
    let other_agent = port
        .presence_leases()
        .acquire(
            "thr-1",
            "tab-1",
            "other-agent-session",
            LeaseOwnerKind::Agent,
            Some(Duration::from_secs(30)),
        )
        .expect("other agent lease");
    let click_conflict = port
        .dispatch_for_test(
            "thr-1",
            "click",
            "req-2",
            &req_map(
                json!({"tabRef": tab_ref, "target": {"kind": "point", "point": {"x": 10, "y": 10}}}),
            ),
            deadline,
        )
        .await;
    assert_eq!(click_conflict["kind"], "refused");
    assert_eq!(click_conflict["reason"], PRESENCE_LEASE_CONFLICT_CODE);

    // 3. After releasing the conflicting lease, agent claim succeeds.
    assert_eq!(
        port.presence_leases().release(
            "thr-1",
            "tab-1",
            other_agent.lease_id,
            "other-agent-session",
        ),
        Ok(true)
    );
    let claim_ok = port
        .dispatch_for_test(
            "thr-1",
            "claim",
            "req-3",
            &req_map(json!({"tabRef": tab_ref})),
            deadline,
        )
        .await;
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

    // 2. Mark painted via backend state -> live_frame passes through cleanly!
    browser.with_tab("tab-1", |t| {
        t.nav_phase = "loaded";
        t.paint_state.mark_painted();
    });
    let frame_ok = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-painted",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(frame_ok["kind"], "ok", "{frame_ok}");

    // 3. Live TabUpdated marking minimized -> fails closed with unpainted_tab!
    handle_transport_event(
        &browser,
        TransportEvent::TabUpdated {
            external_tab_id: 77,
            url: None,
            title: None,
            status: Some("complete".to_owned()),
            discarded: false,
            minimized: true,
        },
    );
    let min_refused = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-min",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(min_refused["kind"], "refused");
    assert_eq!(min_refused["reason"], UNPAINTED_TAB_CODE);

    // 4. Unminimize, then zero-size layout viewport -> live_frame rejects with unpainted_tab!
    handle_transport_event(
        &browser,
        TransportEvent::TabUpdated {
            external_tab_id: 77,
            url: None,
            title: None,
            status: Some("complete".to_owned()),
            discarded: false,
            minimized: false,
        },
    );
    *transport.layout_viewport.lock().expect("viewport") = (0, 720);
    let zero_vp = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-zero-vp",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(zero_vp["kind"], "refused");
    assert_eq!(zero_vp["reason"], UNPAINTED_TAB_CODE);

    // 5. Recovering viewport to non-zero unblocks live_frame cleanly (transient 0x0 does not brick tab).
    *transport.layout_viewport.lock().expect("viewport") = (1280, 720);
    let recovered_vp = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-recovered-vp",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(recovered_vp["kind"], "ok", "{recovered_vp}");

    // 6. A hidden document that is still loading fails closed, then recovers once it is visible. (A
    // loaded one is a usable background tab: external_tab_tests.rs.)
    browser.with_tab("tab-1", |t| {
        t.paint_state.mark_hidden(true);
    });
    *transport.probe_result.lock().expect("probe") = Some(json!({
        "visibilityState": "hidden",
        "readyState": "loading",
        "innerWidth": 1280,
        "innerHeight": 720,
        "paintEntries": 1,
        "hasBody": true
    }));
    let still_hidden = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-dom-hidden",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(still_hidden["kind"], "refused");
    assert_eq!(still_hidden["reason"], UNPAINTED_TAB_CODE);

    *transport.probe_result.lock().expect("probe") = Some(json!({
        "visibilityState": "visible",
        "readyState": "complete",
        "innerWidth": 1280,
        "innerHeight": 720,
        "paintEntries": 1,
        "hasBody": true
    }));
    let recovered_vis = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-dom-visible",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(recovered_vis["kind"], "ok", "{recovered_vis}");
}

#[tokio::test]
async fn human_input_allows_recovery_reload_and_key_release_on_discarded_tab_but_gates_clicks() {
    let transport = Arc::new(RecordingTransport::new(1280, 720));
    let discarded = TabPaintState::from_external_summary(&ExternalTabSummary {
        external_tab_id: 77,
        window_id: 1,
        url: "https://example.test".into(),
        title: "Example".into(),
        active: true,
        pinned: false,
        incognito: false,
        discarded: true,
        window_minimized: false,
        group_id: None,
        agent_owned: true,
    });
    let (port, _browser, tab_ref) =
        make_port_with_tab(transport.clone(), discarded, "loaded", true).await;
    let deadline = Instant::now() + Duration::from_secs(5);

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
    let down = port
        .dispatch_for_test(
            "thr-1",
            "human_input",
            "req-down",
            &req_map(json!({ "tabRef": tab_ref, "event": down_ev })),
            deadline,
        )
        .await;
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
    let key_up = port
        .dispatch_for_test(
            "thr-1",
            "human_input",
            "req-up",
            &req_map(json!({ "tabRef": tab_ref, "event": key_up_ev })),
            deadline,
        )
        .await;
    assert_eq!(key_up["kind"], "ok", "{key_up}");

    // History navigation is exempt so the user can navigate back out of an unpainted/discarded tab.
    let history_ev = serde_json::to_value(LiveViewInputEvent::History {
        direction: goat2_contracts::LiveViewHistoryDirection::Back,
    })
    .expect("serialize history");
    let history = port
        .dispatch_for_test(
            "thr-1",
            "human_input",
            "req-history",
            &req_map(json!({ "tabRef": tab_ref, "event": history_ev })),
            deadline,
        )
        .await;
    assert_eq!(history["kind"], "ok", "{history}");

    // Reload is exempt so the user can recover a discarded/unpainted tab (passes guard & dispatches Page.reload).
    let reload_ev = serde_json::to_value(LiveViewInputEvent::Reload {
        ignore_cache: Some(false),
    })
    .expect("serialize reload");
    let reload = port
        .dispatch_for_test(
            "thr-1",
            "human_input",
            "req-reload",
            &req_map(json!({ "tabRef": tab_ref, "event": reload_ev })),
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
    let mut state = TabPaintState::default();
    state.mark_unpainted();
    let (port, browser, tab_ref) = make_port_with_tab(transport, state, "loaded", false).await;

    let deadline = Instant::now() + Duration::from_secs(5);
    let out = port
        .dispatch_for_test(
            "thr-1",
            "live_frame",
            "req-probe-pass",
            &req_map(json!({"tabRef": tab_ref, "maxWidth": 640, "quality": 70})),
            deadline,
        )
        .await;
    assert_eq!(out["kind"], "ok", "{out}");
    assert_eq!(
        browser.with_tab("tab-1", |t| t.paint_state.readiness),
        Some(PaintReadiness::Painted)
    );
}
