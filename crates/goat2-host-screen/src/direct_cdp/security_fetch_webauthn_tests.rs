//! Fail-first security & mock-CDP tests for browser-level Fetch navigation fence
//! (`srcdoc` and cross-process OOPIF SSRF) and headless Virtual WebAuthn Authenticator.

use super::browser::{Browser, SessionRole};
use super::egress::AgentPolicy;
use super::fetch_fence::FetchFenceState;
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

fn evaluate_browser_paused(browser: &Browser, params: &Value) -> bool {
    let mut state = browser.state.lock().unwrap();
    super::fetch_fence::evaluate_browser_paused(browser, &mut state, params)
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

/// Chromium reports a document's first requests and its commit from different processes, in no fixed order. A loopback
/// page's request that comes first waits until its document is named and is judged by it. Nothing else gets in this way.
#[tokio::test(start_paused = true)]
async fn a_request_that_beats_its_pages_commit_is_judged_by_the_document_that_made_it() {
    const BLANK: &str = "about:blank";
    const LOCAL: &str = "http://127.0.0.1:3000/app";
    const PUBLIC: &str = "https://public.example/";
    const MAIN: &str = "main-frame-1";
    #[derive(Clone, Copy, Default)]
    struct Case {
        what: &'static str,
        /// The page before, whose loader is "before".
        before: &'static str,
        child: bool,
        redirected: bool,
        unnamed: bool,
        /// The document that made the request was named before the request was paused.
        known: bool,
        /// Documents (address, loader) the frame shows after the request was paused.
        commits: &'static [(&'static str, &'static str)],
        /// The loader of the document that made the request.
        sender: Option<&'static str>,
        waits: bool,
        goes_on: bool,
    }
    let early = Case {
        what: "a local page's own request",
        before: BLANK,
        commits: &[(LOCAL, "next")],
        sender: Some("next"),
        waits: true,
        goes_on: true,
        ..Case::default()
    };
    let refused = Case {
        goes_on: false,
        ..early
    };
    let at_once = Case {
        waits: false,
        ..refused
    };
    let cases = [
        early,
        Case {
            what: "after a public page",
            before: PUBLIC,
            ..early
        },
        Case {
            what: "a local frame in the page",
            child: true,
            ..early
        },
        Case {
            what: "a late request of the public page before",
            before: PUBLIC,
            sender: Some("before"),
            ..refused
        },
        Case {
            what: "a late preflight of the public page before",
            before: PUBLIC,
            sender: Some(""),
            ..refused
        },
        Case {
            what: "a late request of the blank page before",
            sender: Some("before"),
            ..refused
        },
        Case {
            what: "a public page's own request",
            commits: &[(PUBLIC, "next")],
            ..refused
        },
        Case {
            what: "a blank page after the local page",
            commits: &[(LOCAL, "next"), (BLANK, "last")],
            sender: Some("last"),
            ..refused
        },
        Case {
            what: "a local page that is gone",
            commits: &[(LOCAL, "next"), (PUBLIC, "last")],
            ..refused
        },
        Case {
            what: "a srcdoc frame",
            child: true,
            commits: &[("about:srcdoc", "next")],
            ..refused
        },
        Case {
            what: "a document that is never named",
            sender: None,
            ..refused
        },
        Case {
            what: "a redirect",
            redirected: true,
            ..at_once
        },
        Case {
            what: "no Network id",
            unnamed: true,
            ..at_once
        },
        Case {
            what: "a public page known before",
            before: PUBLIC,
            known: true,
            sender: Some("before"),
            ..at_once
        },
    ];
    let page = CdpTarget::session("sess-1");
    for target in [page.clone(), CdpTarget::browser()] {
        for case in cases {
            let what = case.what;
            let transport = Arc::new(RecordingTransport::new());
            let (browser, ctx, _tx) = make_test_browser(transport.clone(), vec![]).await;
            insert_tab(&browser, &ctx, PUBLIC);
            let emit = |target: &CdpTarget, method: &str, params: Value| {
                let (target, method) = (target.clone(), method.to_owned());
                let event = TransportEvent::Cdp {
                    target,
                    method,
                    params,
                };
                super::events::handle_transport_event(&browser, event);
            };
            let frame_id = if case.child { "child-1" } else { MAIN };
            let show = |(url, loader): (&str, &str)| {
                let mut frame = json!({"id": frame_id, "url": url, "loaderId": loader});
                if case.child {
                    frame["parentId"] = json!(MAIN);
                }
                emit(&page, "Page.frameNavigated", json!({"frame": frame}));
            };
            let name_sender = || {
                if let Some(loader) = case.sender {
                    let request = json!({"url": "http://127.0.0.1:3000/app.css", "method": "GET", "headers": {}});
                    let sent = json!({"requestId": "net-1", "loaderId": loader, "frameId": frame_id, "request": request});
                    emit(&page, "Network.requestWillBeSent", sent);
                }
            };
            let answer = || {
                let calls = transport.recorded().into_iter();
                let mut answers = calls.filter(|(_, _, p)| p["requestId"] == "early");
                answers.next().map(|(to, method, _)| (to, method))
            };
            show((case.before, "before"));
            if case.known {
                name_sender();
            }
            let mut paused = json!({
                "requestId": "early", "networkId": "net-1", "frameId": frame_id, "resourceType": "Stylesheet",
                "request": {"url": "http://127.0.0.1:3000/app.css", "headers": {}},
            });
            if case.unnamed {
                paused.as_object_mut().unwrap().remove("networkId");
            }
            if case.redirected {
                paused["redirectedRequestId"] = json!("forgotten-hop");
            }
            emit(&target, "Fetch.requestPaused", paused);
            // discipline-allow: test-fixed-sleep the paused clock moves on only when every other task waits, so the request was answered or waits by now
            tokio::time::sleep(Duration::from_millis(1)).await;
            assert_eq!(answer().is_none(), case.waits, "{what}: waits");
            for document in case.commits {
                show(*document);
            }
            // discipline-allow: test-fixed-sleep as above: a commit alone answers nothing
            tokio::time::sleep(Duration::from_millis(1)).await;
            assert_eq!(answer().is_none(), case.waits, "{what}: waits for the name");
            name_sender();
            let answered = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let notified = transport.notify.notified();
                    if let Some(answer) = answer() {
                        return answer;
                    }
                    notified.await;
                }
            });
            let expected = match case.goes_on {
                true => "Fetch.continueRequest",
                false => "Fetch.failRequest",
            };
            let answered = answered.await.expect("the paused request is answered");
            assert_eq!(answered, (target.clone(), expected.to_owned()), "{what}");
            let connects = ctx.grants.allows_endpoint("127.0.0.1", 3000);
            assert_eq!(connects, case.goes_on, "{what}: the proxy");
        }
    }
}

/// Requests over the cap are refused at once, and a wait that ended makes room.
#[tokio::test(start_paused = true)]
async fn only_so_many_requests_wait_for_their_document() {
    use super::network_record::MAX_UNNAMED;
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), vec![]).await;
    insert_tab(&browser, &ctx, "about:blank");
    let pause = async |from: usize, count: usize| {
        for n in from..from + count {
            let params = json!({
                "requestId": format!("early-{n}"), "networkId": format!("net-{n}"), "frameId": "main-frame-1",
                "resourceType": "Image", "request": {"url": "http://127.0.0.1:3000/a.png", "headers": {}},
            });
            let event = TransportEvent::Cdp {
                target: CdpTarget::session("sess-1"),
                method: "Fetch.requestPaused".to_owned(),
                params,
            };
            super::events::handle_transport_event(&browser, event);
        }
        // discipline-allow: test-fixed-sleep the paused clock moves on only when every other task waits
        tokio::time::sleep(Duration::from_millis(1)).await;
        let calls = transport.recorded().into_iter();
        calls.filter(|(_, m, _)| m == "Fetch.failRequest").count()
    };
    assert_eq!(pause(0, MAX_UNNAMED).await, 0);
    assert_eq!(pause(1_000, 3).await, 3);
    // discipline-allow: test-fixed-sleep moves the paused clock past every wait
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(pause(2_000, 1).await, MAX_UNNAMED + 3);
}

/// A frame can show a localhost page while requests of another page come: the first ones of the next page, and the last
/// ones of the page before. None of them may pass as the localhost page's, and that page's own requests still go on.
#[tokio::test(start_paused = true)]
async fn a_public_page_never_asks_as_the_local_page_the_frame_shows() {
    const LOCAL: &str = "http://127.0.0.1:3000/app";
    const PUBLIC: &str = "https://public.example/";
    const API: &str = "http://127.0.0.1:9222/json";
    const MAIN: &str = "main-frame-1";
    #[derive(Clone, Copy)]
    enum Name {
        /// The tab's session names this document: address, loader.
        Is(&'static str, &'static str),
        /// It names no document.
        Nobody,
        /// It reports a worker's script, under its own address.
        Script,
        /// It reports a preflight, and before it the request of this document that needs it.
        Preflight(&'static str, &'static str),
        /// The same the other way round.
        PreflightFirst(&'static str, &'static str),
        /// It never reports the request.
        Never,
        /// The request has no Network id (a worker's own requests).
        NoId,
    }
    #[derive(Clone, Copy)]
    struct Case {
        what: &'static str,
        kind: &'static str,
        /// How the browser announces that the frame is being left: the type of the navigation, "Document" for its
        /// paused request alone, or nothing.
        leaves: &'static str,
        /// The navigation ends without a new document.
        aborted: bool,
        name: Name,
        /// The name comes before the paused request.
        named_first: bool,
        referer: Option<&'static str>,
        attached: bool,
        /// The request loads an empty frame in the page.
        child: bool,
        goes_on: bool,
    }
    let public = Case {
        what: "a request named late",
        kind: "Stylesheet",
        leaves: "differentDocument",
        aborted: false,
        name: Name::Is(PUBLIC, "next"),
        named_first: false,
        referer: Some(PUBLIC),
        attached: false,
        child: false,
        goes_on: false,
    };
    let local = Case {
        what: "the local page's own request",
        name: Name::Is(LOCAL, "local"),
        referer: None,
        goes_on: true,
        ..public
    };
    let cases = [
        public,
        Case {
            what: "a request named first",
            named_first: true,
            ..public
        },
        Case {
            what: "no referrer",
            referer: None,
            ..public
        },
        Case {
            what: "back to a public page",
            leaves: "historyDifferentDocument",
            ..public
        },
        Case {
            what: "back, named first",
            leaves: "historyDifferentDocument",
            named_first: true,
            ..public
        },
        Case {
            what: "a browser that announces nothing",
            leaves: "",
            ..public
        },
        Case {
            what: "a request that is never named",
            name: Name::Never,
            referer: None,
            ..public
        },
        Case {
            what: "a report without a document",
            name: Name::Nobody,
            named_first: true,
            referer: None,
            ..public
        },
        Case {
            what: "a preflight",
            name: Name::Preflight(PUBLIC, "next"),
            named_first: true,
            referer: None,
            ..public
        },
        Case {
            what: "a late preflight",
            name: Name::Preflight(PUBLIC, "next"),
            referer: None,
            ..public
        },
        Case {
            what: "a preflight reported before its request",
            name: Name::PreflightFirst(PUBLIC, "next"),
            referer: None,
            ..public
        },
        Case {
            what: "a request reported under its own address",
            name: Name::Is(API, "net-1"),
            named_first: true,
            referer: None,
            ..public
        },
        Case {
            what: "a worker",
            name: Name::NoId,
            ..public
        },
        Case {
            what: "the last request of the page before",
            leaves: "",
            name: Name::NoId,
            ..public
        },
        Case {
            what: "the same without a referrer",
            leaves: "",
            name: Name::NoId,
            referer: None,
            ..public
        },
        Case {
            what: "its preflight, which nothing reports",
            leaves: "",
            name: Name::Never,
            referer: None,
            ..public
        },
        Case {
            what: "a page of an attached Chrome tab",
            name: Name::Never,
            referer: None,
            attached: true,
            ..public
        },
        Case {
            what: "an attached tab of an older Chrome",
            leaves: "Document",
            name: Name::Never,
            referer: None,
            attached: true,
            ..public
        },
        Case {
            what: "the last request of the page before in an attached tab",
            leaves: "",
            name: Name::NoId,
            referer: None,
            attached: true,
            ..public
        },
        Case {
            what: "the page before in an attached tab",
            leaves: "",
            name: Name::Never,
            attached: true,
            ..public
        },
        Case {
            what: "its own next page",
            kind: "Document",
            name: Name::Never,
            ..public
        },
        Case {
            what: "its own next page without a referrer",
            kind: "Document",
            name: Name::Never,
            referer: None,
            ..public
        },
        Case {
            what: "a frame in it",
            kind: "Document",
            name: Name::Never,
            referer: None,
            child: true,
            ..public
        },
        local,
        Case {
            what: "the local page's request named first",
            named_first: true,
            ..local
        },
        Case {
            what: "the local page's request, never named",
            name: Name::Never,
            referer: Some(LOCAL),
            ..local
        },
        Case {
            what: "the local page's style sheet from elsewhere",
            referer: Some("https://cdn.example/a.css"),
            ..local
        },
        Case {
            what: "the local page's preflight",
            name: Name::Preflight(LOCAL, "local"),
            named_first: true,
            ..local
        },
        Case {
            what: "the local page's late preflight",
            name: Name::Preflight(LOCAL, "local"),
            ..local
        },
        Case {
            what: "the local page's preflight reported before its request",
            name: Name::PreflightFirst(LOCAL, "local"),
            ..local
        },
        Case {
            what: "the local page's worker's script",
            name: Name::Script,
            ..local
        },
        Case {
            what: "the local page's worker",
            name: Name::NoId,
            referer: Some("http://127.0.0.1:3000/w.js"),
            ..local
        },
        Case {
            what: "an attached Chrome tab's local page",
            leaves: "",
            name: Name::Never,
            attached: true,
            ..local
        },
        Case {
            what: "the same after it moved within itself",
            leaves: "historySameDocument",
            name: Name::Never,
            attached: true,
            ..local
        },
        Case {
            what: "the same after a download",
            aborted: true,
            name: Name::Never,
            attached: true,
            ..local
        },
        Case {
            what: "the same while it is left",
            name: Name::Never,
            referer: Some(LOCAL),
            attached: true,
            ..local
        },
        Case {
            what: "the local page's own next page",
            kind: "Document",
            name: Name::Never,
            referer: Some(LOCAL),
            ..local
        },
        Case {
            what: "a frame in the local page",
            kind: "Document",
            leaves: "",
            name: Name::Never,
            child: true,
            ..local
        },
    ];
    let page = CdpTarget::session("sess-1");
    for target in [page.clone(), CdpTarget::browser()] {
        for case in cases {
            // The browser-level guard serves headless tabs only.
            if case.attached && target == CdpTarget::browser() {
                continue;
            }
            let what = case.what;
            let transport = Arc::new(RecordingTransport::new());
            let (browser, ctx, _tx) = make_test_browser(transport.clone(), vec![]).await;
            insert_tab(&browser, &ctx, LOCAL);
            if case.attached {
                browser.with_tab("tab-1", |t| t.external_tab_id = Some(7));
            }
            let emit = |target: &CdpTarget, method: &str, params: Value| {
                let (target, method) = (target.clone(), method.to_owned());
                let event = TransportEvent::Cdp {
                    target,
                    method,
                    params,
                };
                super::events::handle_transport_event(&browser, event);
            };
            let report = |id: &str, document: &str, loader: &str, kind: &str| {
                let initiator = match kind {
                    "Preflight" => json!({"type": "preflight", "requestId": "net-0"}),
                    _ => json!({"type": "script"}),
                };
                let request = json!({"url": API, "method": "GET", "headers": {}});
                let sent = json!({"requestId": id, "loaderId": loader, "documentURL": document, "frameId": MAIN, "type": kind, "request": request, "initiator": initiator});
                emit(&page, "Network.requestWillBeSent", sent);
            };
            let name = || match case.name {
                Name::Is(document, loader) => report("net-1", document, loader, "Fetch"),
                Name::Nobody => report("net-1", API, "", "Fetch"),
                Name::Script => report("net-1", API, "", "Script"),
                Name::Preflight(document, loader) => {
                    report("net-0", document, loader, "Fetch");
                    report("net-1", API, "", "Preflight");
                }
                Name::PreflightFirst(..) => report("net-1", API, "", "Preflight"),
                Name::Never | Name::NoId => {}
            };
            let shown = json!({"id": MAIN, "url": LOCAL, "loaderId": "local"});
            emit(&page, "Page.frameNavigated", json!({"frame": shown}));
            match case.leaves {
                "" => {}
                "Document" => {
                    let request = json!({"url": PUBLIC, "headers": {}});
                    let paused = json!({"requestId": "nav", "networkId": "next", "frameId": MAIN, "resourceType": "Document", "request": request});
                    emit(&target, "Fetch.requestPaused", paused);
                }
                kind => {
                    let started = json!({"frameId": MAIN, "url": PUBLIC, "loaderId": "next", "navigationType": kind});
                    emit(&page, "Page.frameStartedNavigating", started);
                }
            }
            if case.aborted {
                let failed =
                    json!({"requestId": "next", "errorText": "net::ERR_ABORTED", "canceled": true});
                emit(&page, "Network.loadingFailed", failed);
            }
            if case.named_first {
                name();
            }
            let frame_id = if case.child { "child-1" } else { MAIN };
            if case.child {
                let attached = json!({"frameId": frame_id, "parentFrameId": MAIN});
                emit(&page, "Page.frameAttached", attached);
            }
            let mut paused = json!({
                "requestId": "early", "networkId": "net-1", "frameId": frame_id, "resourceType": case.kind,
                "request": {"url": API, "headers": {}},
            });
            if let Some(referer) = case.referer {
                paused["request"]["headers"]["Referer"] = json!(referer);
            }
            if matches!(case.name, Name::NoId) {
                paused.as_object_mut().unwrap().remove("networkId");
            }
            emit(&target, "Fetch.requestPaused", paused);
            if !case.named_first {
                name();
            }
            if let Name::PreflightFirst(document, loader) = case.name {
                // discipline-allow: test-fixed-sleep the paused clock moves on only when every other task waits
                tokio::time::sleep(Duration::from_millis(1)).await;
                report("net-0", document, loader, "Fetch");
            }
            let answered = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let notified = transport.notify.notified();
                    let calls = transport.recorded().into_iter();
                    let mut answers = calls.filter(|(_, _, p)| p["requestId"] == "early");
                    if let Some((_, method, _)) = answers.next() {
                        return method;
                    }
                    notified.await;
                }
            });
            let answered = answered.await.expect("the paused request is answered");
            let expected = match case.goes_on {
                true => "Fetch.continueRequest",
                false => "Fetch.failRequest",
            };
            assert_eq!(answered, expected, "{what}, asked by {target:?}");
            let connects = ctx.grants.allows_endpoint("127.0.0.1", 9222);
            assert_eq!(connects, case.goes_on, "{what}: the proxy");
        }
    }
}

/// A page the back button shows again opens its sockets before its commit is reported.
#[tokio::test]
async fn a_public_pages_early_socket_is_not_the_local_pages() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport, vec![]).await;
    insert_tab(&browser, &ctx, "http://127.0.0.1:3000/app");
    let emit = |method: &str, params: Value| {
        let (target, method) = (CdpTarget::session("sess-1"), method.to_owned());
        let event = TransportEvent::Cdp {
            target,
            method,
            params,
        };
        super::events::handle_transport_event(&browser, event);
    };
    let open_socket = |port: u16| {
        let frames = json!([{"url": "https://cdn.example/socket.js"}]);
        let url = format!("ws://127.0.0.1:{port}/");
        let created = json!({"requestId": format!("ws-{port}"), "url": url, "initiator": {"stack": {"callFrames": frames}}});
        emit("Network.webSocketCreated", created);
        ctx.grants.allows_endpoint("127.0.0.1", port)
    };
    let show = |url: &str, loader: &str, kind: &str| {
        let frame = json!({"id": "main-frame-1", "url": url, "loaderId": loader});
        emit("Page.frameNavigated", json!({"frame": frame, "type": kind}));
    };
    let leave = |loader: &str, kind: &str| {
        let started = json!({"frameId": "main-frame-1", "url": "https://public.example/", "loaderId": loader, "navigationType": kind});
        emit("Page.frameStartedNavigating", started);
    };
    assert!(open_socket(3001), "the local page's own socket");
    leave("back", "historyDifferentDocument");
    assert!(!open_socket(3002), "the page that comes back");
    // The restored document has its own loader, and a navigation that began after it is still under way.
    leave("later", "differentDocument");
    show(
        "http://127.0.0.1:3000/app",
        "restored",
        "BackForwardCacheRestore",
    );
    assert!(!open_socket(3003), "a later navigation is under way");
    show("http://127.0.0.1:3000/next", "later", "Navigation");
    assert!(open_socket(3004), "the local page that came");
}

/// The same against a real browser, which keeps the public page alive and reports it after its first requests, and
/// the localhost page before the last ones of the public page: none of them reaches this computer.
#[tokio::test]
async fn a_public_page_shown_again_reaches_nothing_on_this_computer() {
    let explicit = std::env::var_os("GOAT2_DIRECT_CDP_TEST_BROWSER").map(std::path::PathBuf::from);
    let Some(browser) = super::process::resolve_browser(explicit.as_deref(), None) else {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    };
    let kept_alive = show_a_public_page_again(&browser).await;
    if !is_headless_shell(&browser) {
        assert!(
            kept_alive > 0,
            "the browser never kept the public page alive"
        );
        return;
    }
    // The shell loads the page anew, so only a full browser covers the page that comes back alive. Without one,
    // [a_public_pages_early_socket_is_not_the_local_pages] still covers the order of its events.
    let full = goat2_host_kit::chromium::system_browser().filter(|path| !is_headless_shell(path));
    let Some(full) = full.filter(|_| explicit.is_none()) else {
        // Past the test harness, which hides the output of a test that passes.
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "NOT RUN: a page kept alive, the headless shell never keeps one"
        );
        return;
    };
    assert!(
        show_a_public_page_again(&full).await > 0,
        "the browser never kept the public page alive"
    );
}

/// Chromium's headless shell keeps no page alive for Back: its answer in Page.backForwardCacheNotUsed is
/// BackForwardCacheDisabledForDelegate, for every page.
fn is_headless_shell(browser: &std::path::Path) -> bool {
    let target = browser.canonicalize().unwrap_or_else(|_| browser.into());
    let name = target.file_stem().and_then(std::ffi::OsStr::to_str);
    matches!(name, Some("chrome-headless-shell" | "headless_shell"))
}

/// Goes back to a public page and on to the localhost page before it, 12 times. Nothing may reach this computer.
/// Returns how often the browser had kept the public page alive.
async fn show_a_public_page_again(browser: &std::path::Path) -> u32 {
    use super::test_support::*;
    use goat2_contracts::screen_relay::ScreenTabOutcome;
    const PUBLIC: &str = "https://public.example/";
    let config = super::DirectCdpConfig::for_host(Some(browser.to_path_buf()), None);
    let port = super::DirectCdpTabPort::new(config);
    let server = Server::start(html("<title>local</title><script>fetch('/own')</script>")).await;
    // The agent never opens this one. The proxy lets every page of the tab reach the origins it opened.
    let other = Server::start(html("other")).await;
    let stolen = other.url("/stolen");
    let sockets = stolen.replace("http", "ws");
    let body = format!(
        "<title>public</title><script>window.shown = 0; addEventListener('pageshow', () => {{ shown++;
        fetch('{stolen}', {{mode: 'no-cors'}}).catch(() => 0); new Image().src = '{stolen}-image'; new WebSocket('{sockets}-socket');
        fetch('{stolen}-preflight', {{headers: {{'x-a': '1'}}}}).catch(() => 0); }}); addEventListener('pagehide', () =>
        fetch('{stolen}-last', {{keepalive: true, mode: 'no-cors'}}).catch(() => 0))</script>"
    );
    let tab = open(&port, &server.url("/")).await;
    let act = async |mut request: Value| {
        request["tabRef"] = tab.clone();
        ok_parts(send(&port, request).await).1
    };
    // Null while the page changes; the tab then asks to be observed before it goes on.
    let evaluate = async |expression: &str| {
        let read = json!({"op": "evaluate", "tabRef": tab, "expression": expression});
        match send(&port, read).await {
            ScreenTabOutcome::Ok { value: Some(v), .. } => v.as_value()["result"].clone(),
            _ => {
                send(&port, json!({"op": "observe", "tabRef": tab})).await;
                Value::Null
            }
        }
    };
    let action =
        json!({"kind": "fulfill", "status": 200, "body": body, "contentType": "text/html"});
    act(json!({"op": "route", "route": {"pattern": PUBLIC, "action": action}})).await;
    let mut kept_alive = 0;
    for _ in 0..12 {
        act(json!({"op": "navigate", "url": PUBLIC})).await;
        act(json!({"op": "navigate", "url": server.url("/")})).await;
        evaluate("history.back()").await;
        let back = eventually(|| async { evaluate("document.title").await == "public" }).await;
        assert!(back, "the public page is shown again");
        kept_alive += u32::from(evaluate("window.shown").await == 2);
        evaluate("history.back()").await;
        let local = eventually(|| async { evaluate("document.title").await == "local" }).await;
        assert!(local, "the localhost page before it is shown again");
    }
    assert!(other.hits().is_empty(), "{:?}", other.hits());
    let own = server
        .hits()
        .into_iter()
        .filter(|(path, _)| path == "/own")
        .count();
    assert!(own >= 12, "the localhost page's own requests: {own}");
    port.shutdown().await;
    kept_alive
}

/// A localhost page that sends no referrer keeps its requests to its API on another port, the preflight too.
#[tokio::test]
async fn a_localhost_page_without_a_referrer_keeps_its_requests() {
    use super::test_support::*;
    let Some(port) = port_or_skip() else { return };
    let api = Server::start(Arc::new(|_: &str| {
        let any = |name: &str| (format!("Access-Control-Allow-{name}"), "*".to_owned());
        let headers = vec![any("Origin"), any("Headers")];
        ("text/css".to_owned(), headers, String::new())
    }))
    .await;
    let to = api.url("");
    let page = format!(
        "<meta name=referrer content=no-referrer><link rel=stylesheet href='{to}/style'><img src='{to}/image'>
        <script>window.done = 0; fetch('{to}/fetch').then(() => done++);
        fetch('{to}/preflight', {{headers: {{'x-a': '1'}}}}).then(() => done++)</script>"
    );
    let route: Route = Arc::new(move |_| ("text/html".to_owned(), Vec::new(), page.clone()));
    let server = Server::start(route).await;
    let tab = open(&port, "about:blank").await;
    let loads = 10;
    for _ in 0..loads {
        let go = json!({"op": "navigate", "tabRef": tab, "url": server.url("/")});
        ok_parts(send(&port, go).await);
        let done = eventually(|| async {
            let read = json!({"op": "evaluate", "tabRef": tab, "expression": "window.done"});
            ok_parts(send(&port, read).await).1.unwrap()["result"] == 2
        });
        assert!(done.await, "a request was refused: {:?}", api.hits());
    }
    let hits = api.hits();
    for path in ["/style", "/image", "/preflight", "/fetch"] {
        let count = hits.iter().filter(|(hit, _)| hit == path).count();
        assert!(count >= loads, "{path}: {count}");
    }
    port.shutdown().await;
}
