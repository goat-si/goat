//! Fail-first security & mock-CDP tests for browser-level Fetch navigation fence
//! (`srcdoc` and cross-process OOPIF SSRF) and headless Virtual WebAuthn Authenticator.

use super::browser::{Browser, SessionRole};
use super::egress::AgentPolicy;
use super::fetch_fence::{FetchFenceState, evaluate_browser_paused};
use super::guard::LoopbackGrants;
use super::lifecycle::HeadlessChromiumLifecycle;
use super::socks::{EgressProxy, ProxyConfig};
use super::tab::{Context, Controller, TabEntry, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use super::webauthn::{install_headless_virtual_authenticator, virtual_authenticator_params};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

pub(super) struct RecordingTransport {
    calls: Arc<Mutex<Vec<(CdpTarget, String, Value)>>>,
    pub(super) fail_methods: Arc<Mutex<Vec<String>>>,
    notify: Arc<Notify>,
}

impl RecordingTransport {
    pub(super) fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            fail_methods: Arc::new(Mutex::new(Vec::new())),
            notify: Arc::new(Notify::new()),
        }
    }

    pub(super) fn recorded(&self) -> Vec<(CdpTarget, String, Value)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl CdpTransport for RecordingTransport {
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.calls
            .lock()
            .unwrap()
            .push((target.clone(), method.to_owned(), params));
        self.notify.notify_waiters();
        if self
            .fail_methods
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == method)
        {
            return Err(CdpError::Protocol {
                code: -32601,
                message: "Method not found".to_owned(),
            });
        }
        match method {
            "Page.getFrameTree" => Ok(json!({"frameTree": {"frame": {"id": "main-frame-1"}}})),
            "WebAuthn.addVirtualAuthenticator" => Ok(json!({"authenticatorId": "va-1"})),
            _ => Ok(json!({})),
        }
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

pub(super) async fn make_test_browser<T: CdpTransport + 'static>(
    transport: Arc<T>,
    blocked_hosts: Vec<String>,
) -> (
    Arc<Browser>,
    Arc<Context>,
    mpsc::UnboundedSender<TransportEvent>,
) {
    let policy_hosts = blocked_hosts.clone();
    let policy = Arc::new(move || AgentPolicy {
        agent_access: true,
        blocked_hosts: policy_hosts.clone(),
        capture_redaction: None,
    });
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (tx, rx) = mpsc::unbounded_channel();
    let browser = Browser::from_external_transport(
        transport,
        lifecycle,
        rx,
        policy.clone(),
        true,
        "t1".to_owned(),
        (8, 32),
    );
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: None,
        policy,
        lookup: None,
    })
    .await
    .unwrap();
    let ctx = Arc::new(Context {
        id: "ctx-1".to_owned(),
        thread_key: "thread-1".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: Some(proxy),
    });
    browser
        .state
        .lock()
        .unwrap()
        .contexts
        .insert(ctx.id.clone(), ctx.clone());
    (browser, ctx, tx)
}

pub(super) fn insert_tab(browser: &Browser, ctx: &Arc<Context>, main_url: &str) {
    let mut state = browser.state.lock().unwrap();
    state.frames.navigated("main-frame-1", main_url, None);
    state
        .sessions
        .insert("sess-1".to_owned(), SessionRole::Tab("tab-1".to_owned()));
    state.tabs.insert(
        "tab-1".to_owned(),
        TabEntry {
            tab_id: "tab-1".to_owned(),
            thread_key: "thread-1".to_owned(),
            generation: 1,
            target_id: "tgt-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            agent_owned: true,
            lifecycle_state: TabLifecycleState::Attached,
            must_look_again: false,
            frame_sessions: HashMap::new(),
            main_frame_id: "main-frame-1".to_owned(),
            context: ctx.clone(),
            url: main_url.to_owned(),
            title: String::new(),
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
            paint_state: Default::default(),
            changed: Arc::new(Notify::new()),
            load_fired: true,
        },
    );
}

#[tokio::test]
async fn headless_virtual_webauthn_authenticator_installs_before_navigation() {
    let transport = Arc::new(RecordingTransport::new());
    let deadline = Instant::now() + Duration::from_secs(5);

    let params = virtual_authenticator_params();
    assert_eq!(params["options"]["isUserVerified"], json!(false));
    assert_eq!(
        params["options"]["automaticPresenceSimulation"],
        json!(true)
    );

    let id = install_headless_virtual_authenticator(
        transport.as_ref(),
        &CdpTarget::session("sess-1"),
        deadline,
    )
    .await
    .unwrap();
    assert_eq!(id.as_deref(), Some("va-1"));

    let calls = transport.recorded();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1, "WebAuthn.enable");
    assert_eq!(calls[0].2, json!({"enableUI": false}));
    assert_eq!(calls[1].1, "WebAuthn.addVirtualAuthenticator");
    assert_eq!(calls[1].2["options"]["isUserVerified"], json!(false));
    assert_eq!(
        calls[1].2["options"]["automaticPresenceSimulation"],
        json!(true)
    );

    // Also verify setup_session installs WebAuthn BEFORE Runtime.runIfWaitingForDebugger.
    let setup_transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(setup_transport.clone(), vec![]).await;
    let tab_id = browser
        .setup_session(
            "thread-1",
            &ctx,
            "tgt-1",
            "sess-1",
            "tab-1".to_owned(),
            None,
            deadline,
        )
        .await
        .unwrap();
    assert_eq!(tab_id, "tab-1");
    let methods: Vec<String> = setup_transport
        .recorded()
        .into_iter()
        .filter(|(t, _, _)| t.session_id.as_deref() == Some("sess-1"))
        .map(|(_, m, _)| m)
        .collect();
    let webauthn_enable_idx = methods
        .iter()
        .position(|m| m == "WebAuthn.enable")
        .expect("WebAuthn.enable must run in setup_session");
    let add_auth_idx = methods
        .iter()
        .position(|m| m == "WebAuthn.addVirtualAuthenticator")
        .expect("WebAuthn.addVirtualAuthenticator must run in setup_session");
    let run_idx = methods
        .iter()
        .position(|m| m == "Runtime.runIfWaitingForDebugger")
        .expect("Runtime.runIfWaitingForDebugger must run");
    assert!(webauthn_enable_idx < add_auth_idx);
    assert!(add_auth_idx < run_idx);
}

#[tokio::test]
async fn browser_level_fetch_fence_blocks_srcdoc_and_oopif_ssrf() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) =
        make_test_browser(transport.clone(), vec!["blocked.internal".to_owned()]).await;
    insert_tab(&browser, &ctx, "https://public.example/");

    // Register a sandboxed srcdoc iframe and an OOPIF under the public main frame.
    {
        let mut state = browser.state.lock().unwrap();
        state
            .frames
            .navigated("srcdoc-frame", "about:srcdoc", Some("main-frame-1"));
        state.frames.navigated(
            "oopif-frame",
            "https://third-party.example/",
            Some("main-frame-1"),
        );
    }

    // 1. srcdoc iframe attempting cloud metadata SSRF MUST be blocked.
    assert!(
        !evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-srcdoc-meta",
                "frameId": "srcdoc-frame",
                "resourceType": "Fetch",
                "request": {"url": "http://169.254.169.254/latest/meta-data/"}
            })
        ),
        "srcdoc metadata SSRF must be blocked"
    );

    // 2. srcdoc iframe attempting loopback SSRF from a public parent MUST be blocked.
    assert!(
        !evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-srcdoc-loopback",
                "frameId": "srcdoc-frame",
                "resourceType": "Document",
                "request": {"url": "http://127.0.0.1:9222/json"}
            })
        ),
        "srcdoc loopback SSRF must be blocked"
    );

    // 3. Cross-process iframe (OOPIF) attempting private network & blocked host MUST be blocked.
    assert!(
        !evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-oopif-private",
                "frameId": "oopif-frame",
                "resourceType": "Document",
                "request": {"url": "http://10.0.0.5/admin"}
            })
        ),
        "OOPIF private IP SSRF must be blocked"
    );
    assert!(
        !evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-oopif-blocked",
                "frameId": "oopif-frame",
                "resourceType": "Document",
                "request": {"url": "https://blocked.internal/secret"}
            })
        ),
        "OOPIF blocked host must be blocked"
    );

    // 4. Untracked early OOPIF (before frameAttached) attempting file:// or metadata MUST fail closed.
    assert!(
        !evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-early-file",
                "frameId": "unseen-oopif",
                "resourceType": "Document",
                "request": {"url": "file:///etc/passwd"}
            })
        ),
        "early OOPIF file:// must be blocked"
    );

    // 5. Normal public HTTPS navigation from OOPIF is allowed.
    assert!(
        evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-oopif-ok",
                "frameId": "oopif-frame",
                "resourceType": "Document",
                "request": {"url": "https://cdn.example.com/embed"}
            })
        ),
        "public OOPIF URL should be allowed"
    );
}

#[tokio::test]
async fn browser_fetch_fence_arms_lazily_on_first_fenced_tab_and_keeps_per_tab_fallback() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), vec![]).await;
    assert_eq!(browser.fetch_fence_state(), FetchFenceState::Idle);

    let deadline = Instant::now() + Duration::from_secs(5);
    browser
        .setup_session(
            "thread-1",
            &ctx,
            "tgt-1",
            "sess-1",
            "tab-1".to_owned(),
            None,
            deadline,
        )
        .await
        .unwrap();

    // Wait briefly for the non-blocking browser-level Fetch.enable task to finish.
    let wait_until = Instant::now() + Duration::from_secs(2);
    loop {
        if browser.fetch_fence_state() == FetchFenceState::Active {
            break;
        }
        let notified = transport.notify.notified();
        if browser.fetch_fence_state() == FetchFenceState::Active {
            break;
        }
        tokio::time::timeout_at(wait_until, notified)
            .await
            .expect("browser Fetch.enable should arm asynchronously");
    }

    let calls = transport.recorded();
    assert!(
        calls
            .iter()
            .any(|(t, m, _)| t == &CdpTarget::browser() && m == "Fetch.enable"),
        "browser-level Fetch.enable must be sent on CdpTarget::browser()"
    );
    assert!(
        calls
            .iter()
            .any(|(t, m, _)| t == &CdpTarget::session("sess-1") && m == "Fetch.enable"),
        "per-tab Fetch.enable fallback must remain intact"
    );
}

#[tokio::test]
async fn browser_level_request_paused_event_replies_fail_and_continue_on_browser_target() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) =
        make_test_browser(transport.clone(), vec!["blocked.internal".to_owned()]).await;
    insert_tab(&browser, &ctx, "https://public.example/");
    {
        let mut state = browser.state.lock().unwrap();
        state
            .frames
            .navigated("srcdoc-1", "about:srcdoc", Some("main-frame-1"));
    }

    super::events::handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::browser(),
            method: "Fetch.requestPaused".to_owned(),
            params: json!({
                "requestId": "req-ssrf",
                "frameId": "srcdoc-1",
                "resourceType": "Fetch",
                "request": {"url": "http://169.254.169.254/latest/meta-data/"}
            }),
        },
    );
    super::events::handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::browser(),
            method: "Fetch.requestPaused".to_owned(),
            params: json!({
                "requestId": "req-ok",
                "frameId": "srcdoc-1",
                "resourceType": "Fetch",
                "request": {"url": "https://cdn.example.com/a.js"}
            }),
        },
    );

    let wait_until = Instant::now() + Duration::from_secs(2);
    loop {
        let calls = transport.recorded();
        let has_fail = calls.iter().any(|(t, m, p)| {
            t == &CdpTarget::browser()
                && m == "Fetch.failRequest"
                && p["requestId"] == "req-ssrf"
                && p["errorReason"] == "BlockedByClient"
        });
        let has_cont = calls.iter().any(|(t, m, p)| {
            t == &CdpTarget::browser() && m == "Fetch.continueRequest" && p["requestId"] == "req-ok"
        });
        if has_fail && has_cont {
            break;
        }
        let notified = transport.notify.notified();
        tokio::time::timeout_at(wait_until, notified)
            .await
            .expect("browser-level Fetch replies should be dispatched");
    }
}

#[tokio::test]
async fn malformed_request_paused_without_url_replies_fail_and_untracked_or_oopif_loopback_blocked()
{
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), vec![]).await;
    // Tab on a loopback origin with a grant for 127.0.0.1:3000.
    ctx.grants
        .begin("http://127.0.0.1:3000/")
        .expect("a loopback origin")
        .commit();
    insert_tab(&browser, &ctx, "http://127.0.0.1:3000/");
    {
        let mut state = browser.state.lock().unwrap();
        state
            .frames
            .navigated("srcdoc-in-lb", "about:srcdoc", Some("main-frame-1"));
        state.frames.navigated(
            "oopif-in-lb",
            "https://untrusted.example/",
            Some("main-frame-1"),
        );
    }

    // P0 #2a: Untracked frame attempting public URL MUST fail closed at browser level.
    assert!(
        !evaluate_browser_paused(
            &browser,
            &json!({
                "requestId": "req-untracked-public",
                "frameId": "foreign-frame-99",
                "resourceType": "Document",
                "request": {"url": "https://public.example/"}
            })
        ),
        "untracked frame must fail closed even on public URLs"
    );

    // P0 #2b: Cross-origin OOPIF & srcdoc inside loopback parent MUST NOT escalate to loopback.
    for (fid, req_id) in [
        ("oopif-in-lb", "req-oopif-lb"),
        ("srcdoc-in-lb", "req-srcdoc-lb"),
    ] {
        assert!(
            !evaluate_browser_paused(
                &browser,
                &json!({
                    "requestId": req_id,
                    "frameId": fid,
                    "resourceType": "Document",
                    "request": {"url": "http://127.0.0.1:9222/json/list"}
                })
            ),
            "{fid} inside loopback parent must not navigate to loopback"
        );
    }

    // P0 #1 + #2b per-tab path: malformed request without /request/url AND per-tab srcdoc loopback
    // escalation both reply Fetch.failRequest (never hang or fail open).
    super::events::handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::browser(),
            method: "Fetch.requestPaused".to_owned(),
            params: json!({"requestId": "req-missing-url", "request": {}}),
        },
    );
    super::events::handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::session("sess-1"),
            method: "Fetch.requestPaused".to_owned(),
            params: json!({
                "requestId": "req-pertab-srcdoc-lb",
                "frameId": "srcdoc-in-lb",
                "resourceType": "Document",
                "request": {"url": "http://127.0.0.1:9222/json/list"}
            }),
        },
    );

    let wait_until = Instant::now() + Duration::from_secs(2);
    loop {
        let calls = transport.recorded();
        let failed_missing = calls.iter().any(|(t, m, p)| {
            t == &CdpTarget::browser()
                && m == "Fetch.failRequest"
                && p["requestId"] == "req-missing-url"
        });
        let failed_pertab = calls.iter().any(|(t, m, p)| {
            t == &CdpTarget::session("sess-1")
                && m == "Fetch.failRequest"
                && p["requestId"] == "req-pertab-srcdoc-lb"
        });
        if failed_missing && failed_pertab {
            break;
        }
        let notified = transport.notify.notified();
        tokio::time::timeout_at(wait_until, notified)
            .await
            .expect("malformed and per-tab SSRF Fetch.failRequest should be dispatched");
    }
}
