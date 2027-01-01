//! Unit tests for E1 shared `direct_cdp` abstractions: `CdpTransport`, `TabLifecycleAdapter`,
//! COOP `Reattaching` vs permanent detach, `-32000` upload mapping, and fixed 8-char AX password masking.

use crate::direct_cdp::test_support::browser_policy;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::browser::{Browser, SessionRole};
use super::egress::AgentPolicy;
use super::events::handle_transport_event;
use super::guard::LoopbackGrants;
use super::lifecycle::{
    ExternalTabSummary, HeadlessChromiumLifecycle, LifecycleError, TabLifecycleAdapter,
};
use super::ops_upload::{is_file_access_not_enabled, run as run_upload};
use super::port::{DirectCdpConfig, DirectCdpTabPort};
use super::redact::{
    FIXED_PASSWORD_MASK, mask_password_bullets, redact_ax_tree_passwords, redact_observed_text,
};
use super::socks::{EgressProxy, ProxyConfig};
use super::tab::{Context, Controller, TabEntry, TabHandle, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportDetachReason, TransportEvent};

struct StubTransport;

#[async_trait]
impl CdpTransport for StubTransport {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        _params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        if method == "Target.createTarget" {
            return Ok(json!({ "targetId": "tgt-stub-1" }));
        }
        if method == "Target.getTargets" {
            return Ok(json!({
                "targetInfos": [{
                    "targetId": "tgt-stub-1",
                    "type": "page",
                    "url": "https://example.test",
                    "title": "Example",
                    "attached": true
                }]
            }));
        }
        Ok(json!({}))
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

#[test]
fn fixed_8_char_ax_password_masking_hides_password_length() {
    assert_eq!(FIXED_PASSWORD_MASK.chars().count(), 8);
    // 2, 3, 12 bullets, and 24 black circles all collapse to the exact same 8-bullet mask.
    assert_eq!(mask_password_bullets("••"), FIXED_PASSWORD_MASK);
    assert_eq!(mask_password_bullets("•••"), FIXED_PASSWORD_MASK);
    assert_eq!(mask_password_bullets("••••••••••••"), FIXED_PASSWORD_MASK);
    assert_eq!(
        mask_password_bullets(&"\u{25CF}".repeat(24)),
        FIXED_PASSWORD_MASK
    );
    assert_eq!(
        mask_password_bullets("Password: \u{25E6}\u{25E6} ok"),
        format!("Password: {FIXED_PASSWORD_MASK} ok")
    );
    // Single bullets in ordinary webpage text must NEVER be corrupted (R1 P1-5b).
    assert_eq!(mask_password_bullets("Home • Docs"), "Home • Docs");
    assert_eq!(
        redact_observed_text("3 min read • Dec 11 | ● Live"),
        "3 min read • Dec 11 | ● Live"
    );

    let mut ax = json!({
        "nodes": [
            {
                "nodeId": "1",
                "value": { "type": "string", "value": "●●●●●●●●●●●●●●●●" },
                "properties": [{ "name": "protected", "value": { "type": "boolean", "value": true } }]
            },
            {
                "nodeId": "2",
                "value": { "type": "string", "value": "plain-secret-value" },
                "properties": [{ "name": "protected", "value": { "type": "boolean", "value": true } }]
            },
            {
                "nodeId": "3",
                "value": { "type": "string", "value": "•" },
                "properties": [{ "name": "protected", "value": { "type": "boolean", "value": true } }]
            },
            {
                "nodeId": "4",
                "name": { "type": "string", "value": "Home • Docs" },
                "properties": []
            }
        ]
    });
    redact_ax_tree_passwords(&mut ax);
    assert_eq!(ax["nodes"][0]["value"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(ax["nodes"][1]["value"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(ax["nodes"][2]["value"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(ax["nodes"][3]["name"]["value"], "Home • Docs");
}

/// Every glyph Chromium masks a hidden password with (U+2219 too, as the desktop observation does)
/// collapses to the fixed mask, and `Accessibility.getRootAXNode`'s `{ "node" }` answer is masked
/// like a `{ "nodes" }` tree.
#[test]
fn every_mask_glyph_and_the_root_node_shape_are_masked() {
    for glyph in ['\u{2022}', '\u{2219}', '\u{25A0}', '\u{25CF}', '\u{25E6}'] {
        for length in [2usize, 7, 9, 31] {
            let run: String = std::iter::repeat_n(glyph, length).collect();
            assert_eq!(
                mask_password_bullets(&run),
                FIXED_PASSWORD_MASK,
                "{glyph:?} x{length}"
            );
        }
    }
    assert_eq!(mask_password_bullets("a \u{2219} b"), "a \u{2219} b");
    let mut root = json!({
        "node": {
            "nodeId": "1",
            "name": { "type": "computedString", "value": "\u{2219}".repeat(11) },
            "value": { "type": "string", "value": "hunter2" },
            "properties": [{ "name": "protected", "value": { "type": "boolean", "value": true } }]
        }
    });
    redact_ax_tree_passwords(&mut root);
    assert_eq!(root["node"]["value"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(root["node"]["name"]["value"], FIXED_PASSWORD_MASK);
    // A protected field holding a one-character password: every glyph run on it becomes the mask.
    let mut one = json!({
        "nodes": [
            {
                "nodeId": "7",
                "name": { "type": "computedString", "value": "\u{2022}" },
                "description": { "type": "computedString", "value": "Password \u{25CF}" },
                "value": { "type": "string", "value": "\u{2022}" },
                "properties": [
                    { "name": "protected", "value": { "type": "boolean", "value": true } },
                    { "name": "valuetext", "value": { "type": "string", "value": "\u{2022}" } }
                ]
            },
            { "nodeId": "8", "name": { "type": "computedString", "value": "Home \u{2022} Docs" }, "properties": [] }
        ]
    });
    redact_ax_tree_passwords(&mut one);
    assert_eq!(one["nodes"][0]["name"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(
        one["nodes"][0]["description"]["value"],
        format!("Password {FIXED_PASSWORD_MASK}")
    );
    assert_eq!(
        one["nodes"][0]["properties"][1]["value"]["value"],
        FIXED_PASSWORD_MASK
    );
    assert_eq!(one["nodes"][1]["name"]["value"], "Home \u{2022} Docs");
}

#[test]
fn upload_not_allowed_cdp_error_maps_to_file_access_not_enabled() {
    assert!(is_file_access_not_enabled(&CdpError::Protocol {
        code: -32000,
        message: "Not allowed".to_owned(),
    }));
    assert!(!is_file_access_not_enabled(&CdpError::Protocol {
        code: -32602,
        message: "Invalid parameters".to_owned(),
    }));
    assert!(!is_file_access_not_enabled(&CdpError::Timeout));
}

#[tokio::test]
async fn external_transport_events_drive_coop_reattaching_human_yield_and_devtools() {
    let transport: Arc<dyn CdpTransport> = Arc::new(StubTransport);
    let lifecycle: Arc<dyn TabLifecycleAdapter> =
        Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (browser, _tx) = make_external_test_browser(
        transport,
        lifecycle.clone(),
        ExternalTab {
            context_id: "ctx-ext",
            thread_key: "thr-1",
            tab_id: "tab-ext-1",
            agent_owned: true,
            register_session: false,
        },
    )
    .await;

    // 1) COOP detach enters Reattaching without dropping the tab, then completes reattach cleanly.
    handle_transport_event(
        &browser,
        TransportEvent::Detached {
            external_tab_id: Some(42),
            session_id: None,
            reason: TransportDetachReason::TargetClosed,
        },
    );
    let state_after_coop = browser
        .with_tab("tab-ext-1", |t| {
            (t.lifecycle_state.clone(), t.surface_generation)
        })
        .expect("tab survives COOP detach");
    assert!(matches!(
        state_after_coop.0,
        TabLifecycleState::Reattaching { .. }
    ));
    assert_eq!(state_after_coop.1, 2);

    browser.with_tab("tab-ext-1", |t| {
        t.finish_reattaching(Some("ext:42:gen2".to_owned()));
        t.frame_sessions
            .insert("oopif-1".to_owned(), "child-sess-1".to_owned());
    });
    let reattached = browser
        .with_tab("tab-ext-1", |t| {
            (
                t.lifecycle_state.clone(),
                t.must_look_again,
                t.session_id.clone(),
            )
        })
        .expect("tab present after reattach");
    assert_eq!(reattached.0, TabLifecycleState::Attached);
    assert!(reattached.1);
    assert_eq!(reattached.2, "ext:42:gen2");

    let handle = super::tab::TabHandle {
        browser: browser.clone(),
        tab_id: "tab-ext-1".to_owned(),
        session_id: "ext:42:gen2".to_owned(),
        external_tab_id: Some(42),
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + Duration::from_secs(2),
        frame: None,
    };
    assert_eq!(
        handle.frame_target("oopif-1"),
        Some(CdpTarget::chrome_tab(42, Some("child-sess-1".to_owned())))
    );
    // A frame without a session of its own never falls back to the tab's main document.
    assert_eq!(handle.frame_target("gone"), None);
    assert!(
        handle
            .cdp_frame("oopif-1", "DOM.getDocument", json!({}))
            .await
            .is_ok()
    );

    // 2) CanceledByUser transitions to UserInControl (never auto-reattached).
    handle_transport_event(
        &browser,
        TransportEvent::Detached {
            external_tab_id: Some(42),
            session_id: None,
            reason: TransportDetachReason::CanceledByUser,
        },
    );
    let after_cancel = browser
        .with_tab("tab-ext-1", |t| (t.controller, t.lifecycle_state.clone()))
        .expect("tab present");
    assert_eq!(after_cancel.0, Controller::Human);
    assert!(matches!(
        after_cancel.1,
        TabLifecycleState::UserInControl { .. }
    ));

    // 3) HumanResume sets must_look_again = true and returns controller to Agent.
    handle_transport_event(
        &browser,
        TransportEvent::HumanResume {
            external_tab_id: 42,
        },
    );
    let after_resume = browser
        .with_tab("tab-ext-1", |t| {
            (t.controller, t.must_look_again, t.needs_fresh_observe)
        })
        .expect("tab present");
    assert_eq!(after_resume, (Controller::Agent, true, true));

    // 4) ReplacedWithDevtools transitions to DevtoolsOpen.
    handle_transport_event(
        &browser,
        TransportEvent::Detached {
            external_tab_id: Some(42),
            session_id: None,
            reason: TransportDetachReason::ReplacedWithDevtools,
        },
    );
    assert_eq!(
        browser.with_tab("tab-ext-1", |t| t.lifecycle_state.clone()),
        Some(TabLifecycleState::DevtoolsOpen)
    );

    // 5) TabRemoved drops the tab permanently.
    handle_transport_event(
        &browser,
        TransportEvent::TabRemoved {
            external_tab_id: 42,
        },
    );
    assert!(browser.with_tab("tab-ext-1", |_| ()).is_none());

    // Verify HeadlessChromiumLifecycle open_tab and list_tabs work over StubTransport.
    let deadline = Instant::now() + Duration::from_secs(2);
    let opened: ExternalTabSummary = lifecycle
        .open_tab("thr-1", "https://example.test", deadline)
        .await
        .expect("open_tab");
    assert!(opened.agent_owned);
    let listed = lifecycle.list_tabs(deadline).await.expect("list_tabs");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].url, "https://example.test");
    assert!(matches!(
        lifecycle
            .claim_user_tab("thr-1", 1, None, None, deadline)
            .await,
        Err(LifecycleError::Protocol(_))
    ));
}

struct RecordingTransport {
    calls: Mutex<Vec<(CdpTarget, String, Value)>>,
    notify: Notify,
    /// How many screenshots fail before one does not.
    stalled_captures: std::sync::atomic::AtomicUsize,
    /// What the extension says about those. Empty: they get no answer in time.
    capture_refusal: Mutex<&'static str>,
    /// How many changes the page counts during each screenshot.
    changes_per_capture: std::sync::atomic::AtomicUsize,
}

impl RecordingTransport {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            notify: Notify::new(),
            stalled_captures: Default::default(),
            capture_refusal: Default::default(),
            changes_per_capture: Default::default(),
        }
    }

    fn snapshot(&self) -> Vec<(CdpTarget, String, Value)> {
        self.calls.lock().expect("calls lock").clone()
    }
}

#[async_trait]
impl CdpTransport for RecordingTransport {
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError> {
        // Mirror NativeMessagingCdpTransport's strict external_tab_id check.
        if target.external_tab_id.is_none() {
            return Err(CdpError::Protocol {
                code: -32602,
                message: "external_tab_id required".to_owned(),
            });
        }
        self.calls.lock().expect("calls lock").push((
            target.clone(),
            method.to_owned(),
            params.clone(),
        ));
        self.notify.notify_waiters();
        if method == "Page.createIsolatedWorld" {
            return Ok(json!({ "executionContextId": 7 }));
        }
        if method == "Page.getFrameTree" {
            return Ok(json!({
                "frameTree": {
                    "frame": {
                        "id": "main",
                        "url": "https://example.test",
                        "securityOrigin": "https://example.test",
                        "loaderId": "loader-1"
                    }
                }
            }));
        }
        if method == "Network.getCookies" {
            return Ok(json!({ "cookies": [] }));
        }
        if method == "Runtime.callFunctionOn" {
            let fn_decl = params
                .get("functionDeclaration")
                .and_then(Value::as_str)
                .unwrap_or("");
            if [super::ops::WATCH_START_FN, super::script_effect::STILL_FN].contains(&fn_decl) {
                return Ok(json!({ "result": { "type": "boolean", "value": true } }));
            }
            if fn_decl == super::ops::WATCH_STOP_FN {
                let changes = self
                    .changes_per_capture
                    .load(std::sync::atomic::Ordering::SeqCst);
                return Ok(json!({ "result": { "type": "number", "value": changes } }));
            }
            if fn_decl == super::scripts::SENSITIVE_BLANK_FN {
                return Ok(json!({
                    "result": {
                        "type": "object",
                        "value": {
                            "ok": true,
                            "timeOrigin": 1_700_000_000_000.0,
                            "paintedTimestamp": 1_700_000_000_050.0,
                            "holdCount": 1
                        }
                    }
                }));
            }
            if fn_decl == super::scripts::SENSITIVE_VALUES_FN {
                return Ok(json!({
                    "result": {
                        "type": "object",
                        "value": { "complete": true, "values": [], "overflow": false }
                    }
                }));
            }
            return Ok(json!({
                "result": {
                    "type": "object",
                    "value": {
                        "ok": true,
                        "dpr": 1.0,
                        "viewportWidth": 100.0,
                        "viewportHeight": 100.0,
                        "scrollX": 0.0,
                        "scrollY": 0.0,
                        "docWidth": 100.0,
                        "docHeight": 100.0,
                        "fields": [],
                        "texts": [],
                        "opaque": [],
                        "overflow": false
                    }
                }
            }));
        }
        if method == "DOM.getDocument" {
            return Ok(json!({
                "root": { "nodeId": 1, "backendNodeId": 1, "nodeType": 9, "nodeName": "#document", "children": [] }
            }));
        }
        if method == "Page.captureScreenshot" {
            use std::sync::atomic::Ordering::SeqCst;
            let stalled = self
                .stalled_captures
                .fetch_update(SeqCst, SeqCst, |left| left.checked_sub(1));
            if stalled.is_ok() {
                let refusal = *self.capture_refusal.lock().unwrap();
                if refusal.is_empty() || refusal.contains("time") {
                    tokio::time::sleep_until(deadline).await;
                }
                return Err(match refusal {
                    "" => CdpError::Timeout,
                    message => CdpError::Protocol {
                        code: -32000,
                        message: message.to_owned(),
                    },
                });
            }
            // Minimal valid 1x1 PNG base64.
            return Ok(json!({
                "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            }));
        }
        if method == "Page.getLayoutMetrics" {
            return Ok(json!({
                "cssLayoutViewport": { "clientWidth": 100, "clientHeight": 100 },
                "cssVisualViewport": { "pageX": 0, "pageY": 0, "clientWidth": 100, "clientHeight": 100, "scale": 1 }
            }));
        }
        Ok(json!({}))
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

struct RefusingCloseLifecycle;

#[async_trait]
impl TabLifecycleAdapter for RefusingCloseLifecycle {
    async fn open_tab(
        &self,
        _thread_id: &str,
        _url: &str,
        _deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        Err(LifecycleError::Protocol("unused".into()))
    }

    async fn list_tabs(
        &self,
        _deadline: Instant,
    ) -> Result<Vec<ExternalTabSummary>, LifecycleError> {
        Ok(Vec::new())
    }

    async fn claim_user_tab(
        &self,
        _thread_id: &str,
        _external_tab_id: i64,
        _expected_origin: Option<&str>,
        _expected_url: Option<&str>,
        _deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        Err(LifecycleError::Protocol("unused".into()))
    }

    async fn attach_tab(
        &self,
        external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<CdpTarget, LifecycleError> {
        Ok(CdpTarget::chrome_tab(external_tab_id, None))
    }

    async fn detach_tab(
        &self,
        _external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn close_tab(
        &self,
        _external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Err(LifecycleError::UserOwnedTab)
    }

    async fn arm_download_guard(
        &self,
        _external_tab_id: i64,
        _session_slug: &str,
        _duration_ms: u64,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn notify_turn_ended(
        &self,
        _thread_id: &str,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn sync_blocked_hosts(
        &self,
        _hosts: &[String],
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }
}

struct ExternalTab {
    context_id: &'static str,
    thread_key: &'static str,
    tab_id: &'static str,
    agent_owned: bool,
    register_session: bool,
}

impl ExternalTab {
    fn review_fixture(agent_owned: bool) -> Self {
        Self {
            context_id: "ctx-ext-r1",
            thread_key: "thr-r1",
            tab_id: "tab-ext-r1",
            agent_owned,
            register_session: true,
        }
    }
}

async fn make_external_test_browser(
    transport: Arc<dyn CdpTransport>,
    lifecycle: Arc<dyn TabLifecycleAdapter>,
    tab: ExternalTab,
) -> (Arc<Browser>, mpsc::UnboundedSender<TransportEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let policy = Arc::new(AgentPolicy::default);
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
        id: tab.context_id.to_owned(),
        thread_key: tab.thread_key.to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: Some(proxy),
    });
    {
        let mut st = browser.state.lock().expect("lock");
        st.tabs.insert(
            tab.tab_id.to_owned(),
            TabEntry {
                tab_id: tab.tab_id.to_owned(),
                thread_key: tab.thread_key.to_owned(),
                generation: 1,
                target_id: "ext:42".to_owned(),
                session_id: "ext:42".to_owned(),
                external_tab_id: Some(42),
                agent_owned: tab.agent_owned,
                lifecycle_state: TabLifecycleState::Attached,
                must_look_again: false,
                frame_sessions: HashMap::new(),
                main_frame_id: "main".to_owned(),
                context: ctx,
                url: "https://example.test".to_owned(),
                title: "Example".to_owned(),
                loader_id: None,
                nav_phase: "loaded",
                surface_generation: 1,
                doc_generation: 1,
                controller: Controller::Agent,
                live: Default::default(),
                logs: Default::default(),
                network: Default::default(),
                routes: Default::default(),
                downloads: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: Default::default(),
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                dialog_seq: 0,
                emulation: None,
                world: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                paint_state: Default::default(),
                changed: Arc::new(Notify::new()),
                load_fired: true,
                pierced_closed_nodes: Default::default(),
                oopif: Default::default(),
                pending_file_chooser: None,
                screenshot_scale: None,
            },
        );
        if tab.register_session {
            st.sessions
                .insert("ext:42".to_owned(), SessionRole::Tab(tab.tab_id.to_owned()));
        }
    }
    (browser, tx)
}

#[tokio::test]
async fn review_r1_p1_1_transport_events_preserve_external_tab_id_for_fetch_and_oopif() {
    let recorder = Arc::new(RecordingTransport::new());
    let transport: Arc<dyn CdpTransport> = recorder.clone();
    let lifecycle: Arc<dyn TabLifecycleAdapter> = Arc::new(RefusingCloseLifecycle);
    let (browser, _tx) =
        make_external_test_browser(transport, lifecycle, ExternalTab::review_fixture(true)).await;

    // 1) Main-tab Fetch.requestPaused on MV3 must reply to CdpTarget::chrome_tab(42, None).
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(42, None),
            method: "Fetch.requestPaused".to_owned(),
            params: json!({
                "requestId": "req-main-1",
                "frameId": "main",
                "resourceType": "Document",
                "request": { "url": "https://example.test/page" }
            }),
        },
    );

    // 2) Child OOPIF Target.attachedToTarget must record frame_sessions and configure child with
    //    CdpTarget::chrome_tab(42, Some("child-oopif-1")).
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(42, None),
            method: "Target.attachedToTarget".to_owned(),
            params: json!({
                "sessionId": "child-oopif-1",
                "targetInfo": {
                    "targetId": "frame-oopif-1",
                    "type": "iframe",
                    "url": "https://sub.example.test/"
                }
            }),
        },
    );

    // Wait boundedly for both spawned tasks to send their CDP calls.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let calls = recorder.snapshot();
        let has_fetch = calls.iter().any(|(t, m, _)| {
            *t == CdpTarget::chrome_tab(42, None)
                && (m == "Fetch.continueRequest" || m == "Fetch.failRequest")
        });
        let has_child_resume = calls.iter().any(|(t, m, _)| {
            *t == CdpTarget::chrome_tab(42, Some("child-oopif-1".to_owned()))
                && m == "Runtime.runIfWaitingForDebugger"
        });
        if has_fetch && has_child_resume {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for MV3 CDP event replies; saw: {calls:?}"
        );
        let _ = tokio::time::timeout(Duration::from_millis(20), recorder.notify.notified()).await;
    }

    assert_eq!(
        browser.with_tab("tab-ext-r1", |t| t
            .frame_sessions
            .get("frame-oopif-1")
            .cloned()),
        Some(Some("child-oopif-1".to_owned()))
    );

    // 3) Child OOPIF Fetch.requestPaused replies to CdpTarget::chrome_tab(42, Some("child-oopif-1")).
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(42, Some("child-oopif-1".to_owned())),
            method: "Fetch.requestPaused".to_owned(),
            params: json!({
                "requestId": "req-child-1",
                "frameId": "frame-oopif-1",
                "resourceType": "Fetch",
                "request": { "url": "https://sub.example.test/api" }
            }),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let calls = recorder.snapshot();
        if calls.iter().any(|(t, m, p)| {
            *t == CdpTarget::chrome_tab(42, Some("child-oopif-1".to_owned()))
                && (m == "Fetch.continueRequest" || m == "Fetch.failRequest")
                && p.get("requestId").and_then(Value::as_str) == Some("req-child-1")
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for child Fetch reply"
        );
        let _ = tokio::time::timeout(Duration::from_millis(20), recorder.notify.notified()).await;
    }
}

#[tokio::test]
async fn review_r1_p1_2_3_4_5a_user_in_control_user_owned_close_oopif_upload_and_screenshot_clear()
{
    let recorder = Arc::new(RecordingTransport::new());
    let transport: Arc<dyn CdpTransport> = recorder.clone();
    let lifecycle: Arc<dyn TabLifecycleAdapter> = Arc::new(RefusingCloseLifecycle);
    // Start with a claimed user tab (agent_owned = false).
    let (browser, _tx) =
        make_external_test_browser(transport, lifecycle, ExternalTab::review_fixture(false)).await;
    let port = DirectCdpTabPort::from_browser(
        browser.clone(),
        DirectCdpConfig::for_host(None, None),
        browser_policy(1, &[]),
    )
    .await;

    let send_op = |op: &'static str, req_id: &'static str| {
        let port = port.clone();
        async move {
            let mut map = serde_json::Map::new();
            map.insert("op".into(), json!(op));
            map.insert(
                "tabRef".into(),
                json!({ "threadId": "thr-r1", "tabId": "tab-ext-r1", "generation": 1 }),
            );
            port.dispatch_for_test(
                "thr-r1",
                op,
                req_id,
                &map,
                Instant::now() + Duration::from_secs(2),
            )
            .await
        }
    };

    // P1-3: closing a claimed user tab (!agent_owned) returns refused/user_owned_tab and keeps tab tracked.
    let close_user = send_op("close", "req-close-user").await;
    assert_eq!(close_user["kind"], "refused");
    assert_eq!(close_user["reason"], "user_owned_tab");
    assert!(browser.with_tab("tab-ext-r1", |_| ()).is_some());

    // P1-2: UserInControl blocks ALL ops (read, claim, close) until HumanResume.
    handle_transport_event(
        &browser,
        TransportEvent::HumanYield {
            external_tab_id: 42,
            reason: "trusted_click".to_owned(),
        },
    );
    for (op, req_id) in [
        ("observe", "req-uic-obs"),
        ("claim", "req-uic-claim"),
        ("close", "req-uic-close"),
    ] {
        let res = send_op(op, req_id).await;
        assert_eq!(res["kind"], "refused", "op={op} must be refused");
        assert_eq!(res["reason"], "user_in_control", "op={op} reason");
    }

    // P1-5a: HumanResume sets must_look_again + needs_fresh_observe; screenshot clears BOTH.
    handle_transport_event(
        &browser,
        TransportEvent::HumanResume {
            external_tab_id: 42,
        },
    );
    let flags_before = browser
        .with_tab("tab-ext-r1", |t| (t.must_look_again, t.needs_fresh_observe))
        .expect("tab present");
    assert_eq!(flags_before, (true, true));
    let shot = send_op("screenshot", "req-shot-clear").await;
    assert_eq!(shot["kind"], "ok", "screenshot outcome: {shot:?}");
    let flags_after = browser
        .with_tab("tab-ext-r1", |t| (t.must_look_again, t.needs_fresh_observe))
        .expect("tab present");
    assert_eq!(flags_after, (false, false));

    // P1-4: OOPIF upload guard reads target.elementRef.frameId before staging.
    browser.with_tab("tab-ext-r1", |t| {
        t.frame_sessions
            .insert("oopif-frame-9".to_owned(), "child-sess-9".to_owned());
    });
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: "tab-ext-r1".to_owned(),
        session_id: "ext:42".to_owned(),
        external_tab_id: Some(42),
        request_id: "req-upload-oopif".to_owned(),
        deadline: Instant::now() + Duration::from_secs(2),
        frame: None,
    };
    let mut upload_req = serde_json::Map::new();
    upload_req.insert(
        "target".into(),
        json!({
            "kind": "ref",
            "elementRef": { "backendNodeId": 77, "frameId": "oopif-frame-9" }
        }),
    );
    upload_req.insert("files".into(), json!(["/nonexistent/file.txt"]));
    let upload_res = run_upload(&handle, &upload_req, &[]).await;
    assert_eq!(upload_res["kind"], "refused");
    assert_eq!(upload_res["reason"], "unsupported_oopif_upload");
}

/// A screenshot the browser does not answer in time is asked for once more, with the page read again.
#[tokio::test(start_paused = true)]
async fn a_screenshot_that_times_out_is_tried_twice_at_most() {
    use std::sync::atomic::Ordering::SeqCst;
    let late = "capture_surface_unavailable: Screenshot capture timed out after 4800ms.";
    let over = "timeout: CDP exceeded budget.";
    let minimized = "capture_surface_unavailable: Browser window is minimized.";
    for (seconds, stalls, changes, refusal, answer, tries) in [
        (30, 0, 0, "", "ok", 1),
        (30, 1, 0, "", "ok", 2),
        (30, 2, 0, "", "capture_timeout", 2),
        (30, 9, 0, "", "capture_timeout", 2),
        // The second try is the last one, also when the page changed during it.
        (30, 1, 1, "", "transient_frame_navigation", 2),
        // An attached Chrome says so itself, and names what else kept it from a picture.
        (30, 1, 0, late, "ok", 2),
        (30, 9, 0, over, "capture_timeout", 2),
        (30, 1, 0, "stale_generation: The page changed.", "ok", 2),
        (30, 9, 0, minimized, "capture_surface_unavailable", 1),
        (30, 9, 0, "user_in_control: Tab 42.", "user_in_control", 1),
        (30, 9, 0, "attach_failed: No.", "unavailable", 1),
        // With 6 seconds for the request there is no time for a second try, and with 4 not for the whole first one.
        (6, 9, 0, late, "capture_timeout", 1),
        (4, 9, 0, late, "expired", 1),
    ] {
        let recorder = Arc::new(RecordingTransport::new());
        recorder.stalled_captures.store(stalls, SeqCst);
        recorder.changes_per_capture.store(changes, SeqCst);
        *recorder.capture_refusal.lock().unwrap() = refusal;
        let (browser, _tx) = make_external_test_browser(
            recorder.clone(),
            Arc::new(RefusingCloseLifecycle),
            ExternalTab::review_fixture(true),
        )
        .await;
        let policy = browser_policy(1, &[]);
        let config = DirectCdpConfig::for_host(None, None);
        let port = DirectCdpTabPort::from_browser(browser, config, policy).await;
        let request = json!({"op": "screenshot", "tabRef": {"threadId": "thr-r1", "tabId": "tab-ext-r1", "generation": 1}});
        let shot = port
            .dispatch_for_test(
                "thr-r1",
                "screenshot",
                "req-shot",
                request.as_object().unwrap(),
                Instant::now() + Duration::from_secs(seconds),
            )
            .await;
        let case = format!("{seconds} s, {stalls} stalls, {refusal}");
        let answered = shot["reason"].as_str().or(shot["kind"].as_str());
        assert_eq!(answered, Some(answer), "{case}: {shot}");
        let calls = recorder.snapshot();
        let count = |method: &str| calls.iter().filter(|(_, m, _)| m == method).count();
        assert_eq!(count("Page.captureScreenshot"), tries, "{case}");
        // The page runs again whatever happened.
        let scripts: Vec<&Value> = calls
            .iter()
            .filter(|(_, m, _)| m == "Emulation.setScriptExecutionDisabled")
            .map(|(_, _, params)| &params["value"])
            .collect();
        assert_eq!(scripts, [&json!(true), &json!(false)], "{case}");
    }
}
