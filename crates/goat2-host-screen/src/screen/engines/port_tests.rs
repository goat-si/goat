//! [RoutingTabPort] against a fake GOAT browser and fake external engines: the order, the local
//! rule, lazy readiness checks, recorded fallbacks and per-tab affinity.

use super::*;
use crate::screen::engines::chrome_authorizer::{
    ChromeAction, ChromeAuthContext, ChromeBotState, ChromeExecutionAuthorizer,
    ChromeInputProvenance, NoConsent, TestChromeAuthorizer,
};
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenRelayUrl, ScreenRelayValue, ScreenTabRef,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const THREAD: &str = "thr_a";

fn key(thread: &str) -> String {
    format!("goat2-local:{thread}")
}

fn op(request: &ScreenTabRequest) -> String {
    serde_json::to_value(request).unwrap()["op"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn tab_ref(thread: &str, id: &str) -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new(key(thread)),
        tab_id: ScreenRelayTabId::new(id).unwrap(),
        generation: 1,
    }
}

fn opened(thread_key: &str, id: &str) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(ScreenTabRef {
            thread_id: ThreadId::new(thread_key),
            tab_id: ScreenRelayTabId::new(id).unwrap(),
            generation: 1,
        }),
        value: ScreenRelayValue::new(serde_json::json!({"url": "x"})),
        truncated: false,
        receipt: None,
    })
}

fn ok() -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: None,
        value: None,
        truncated: false,
        receipt: None,
    })
}

fn open(url: &str) -> ScreenTabRequest {
    ScreenTabRequest::Open {
        url: ScreenRelayUrl::new(url).unwrap(),
    }
}

fn claim(engine: BrowserEngine, id: &str) -> ScreenTabRequest {
    ScreenTabRequest::ClaimExternalTab {
        engine,
        profile: None,
        tab_id: ScreenRelayTabId::new(id).unwrap(),
        expected_origin: None,
        expected_url: None,
        mention_id: None,
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[derive(Default)]
struct FakeBuiltin {
    ops: Mutex<Vec<String>>,
}

#[async_trait]
impl TabPort for FakeBuiltin {
    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        ScreenRelayThreadKey::new(key(thread.as_str()))
    }
    async fn send(&self, thread: &ThreadId, request: ScreenTabRequest, _: Instant) -> TabSend {
        self.ops.lock().unwrap().push(op(&request));
        match request {
            ScreenTabRequest::Open { .. } => opened(&key(thread.as_str()), "builtin-1"),
            _ => ok(),
        }
    }
    fn backend_of(&self, _: &ThreadId, _: Option<&str>) -> Option<goat2_contracts::EngineBackend> {
        Some(goat2_contracts::EngineBackend::Desktop)
    }
}

impl FakeBuiltin {
    fn ops(&self) -> Vec<String> {
        self.ops.lock().unwrap().clone()
    }
}

type SendScript = Box<dyn Fn(&ScreenTabRequest) -> TabSend + Send + Sync>;

struct FakeExternal {
    engine: BrowserEngine,
    state: Mutex<EngineDiagnosisState>,
    diagnoses: AtomicUsize,
    ops: Mutex<Vec<String>>,
    script: SendScript,
}

impl FakeExternal {
    fn new(engine: BrowserEngine, state: EngineDiagnosisState, script: SendScript) -> Arc<Self> {
        Arc::new(Self {
            engine,
            state: Mutex::new(state),
            diagnoses: AtomicUsize::new(0),
            ops: Mutex::new(Vec::new()),
            script,
        })
    }
    /// An engine that opens tabs named "<engine>-1" and answers every other call ok.
    fn serving(engine: BrowserEngine, state: EngineDiagnosisState) -> Arc<Self> {
        let prefix = engine.as_str().to_owned();
        Self::new(
            engine,
            state,
            Box::new(move |request| match request {
                ScreenTabRequest::Open { .. } => opened(&key(THREAD), &format!("{prefix}-1")),
                _ => ok(),
            }),
        )
    }
    fn ops(&self) -> Vec<String> {
        self.ops.lock().unwrap().clone()
    }
}

#[async_trait]
impl ExternalTabEngine for FakeExternal {
    fn engine(&self) -> BrowserEngine {
        self.engine.clone()
    }
    async fn diagnose(&self) -> EngineDiagnosis {
        self.diagnoses.fetch_add(1, Ordering::SeqCst);
        let state = self.state.lock().unwrap().clone();
        EngineDiagnosis {
            device: "mac".into(),
            engine: self.engine.clone(),
            next_step: (state != EngineDiagnosisState::Ready).then(|| "Fix it.".to_owned()),
            state,
            checked_at: "2026-12-09T00:00:00Z".into(),
        }
    }
    fn tab_profile(&self, tab_id: &str) -> Option<String> {
        Some(tab_id.split_once('@')?.1.to_owned())
    }
    async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        _: Instant,
    ) -> TabSend {
        assert_eq!(thread_key.as_str(), key(THREAD));
        self.ops.lock().unwrap().push(op(&request));
        (self.script)(&request)
    }
}

fn routing_port(
    selection: EngineSelection,
    externals: Vec<Arc<FakeExternal>>,
) -> (RoutingTabPort, Arc<FakeBuiltin>) {
    let builtin = Arc::new(FakeBuiltin::default());
    let externals = externals
        .into_iter()
        .map(|e| e as Arc<dyn ExternalTabEngine>)
        .collect();
    let port = RoutingTabPort::new(builtin.clone(), externals, selection, "mac");
    port.set_chrome_authorizer(Arc::new(TestChromeAuthorizer));
    (port, builtin)
}

fn thread() -> ThreadId {
    ThreadId::new(THREAD)
}

#[tokio::test]
async fn the_persons_browsers_are_skipped_without_consent() {
    let chrome = FakeExternal::serving(BrowserEngine::Chrome, EngineDiagnosisState::Ready);
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let externals = vec![aside.clone(), chrome.clone()];
    let (port, builtin) = routing_port(EngineSelection::Auto, externals);
    port.set_chrome_authorizer(Arc::new(NoConsent));
    let mark = port.choice_mark();
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    assert!(chrome.ops().is_empty() && aside.ops().is_empty());
    assert_eq!(builtin.ops(), ["open"]);
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert!(
        choice
            .attempts
            .iter()
            .any(|attempt| attempt.engine == BrowserEngine::Chrome && !attempt.ok)
    );
}

#[tokio::test]
async fn consent_that_ends_during_the_readiness_check_opens_nothing_there() {
    struct UntilChecked(Arc<FakeExternal>);
    impl ChromeExecutionAuthorizer for UntilChecked {
        fn context(
            &self,
            thread: &ThreadId,
            profile: Option<&str>,
            action: ChromeAction,
        ) -> Option<ChromeAuthContext> {
            let checked = self.0.diagnoses.load(Ordering::SeqCst) > 0;
            (!checked).then(|| TestChromeAuthorizer.context(thread, profile, action))?
        }
    }
    let named = ScreenTabRequest::OpenInEngine {
        url: ScreenRelayUrl::new("https://example.com/").unwrap(),
        engine: BrowserEngine::Aside,
        profile: None,
    };
    let plain = open("https://example.com/");
    let only_chrome = EngineSelection::Explicit(BrowserEngine::Chrome);
    for (selection, engine, request, elsewhere) in [
        (
            EngineSelection::Auto,
            BrowserEngine::Aside,
            plain.clone(),
            1,
        ),
        (EngineSelection::Auto, BrowserEngine::Aside, named, 0),
        (only_chrome, BrowserEngine::Chrome, plain, 0),
    ] {
        let external = FakeExternal::serving(engine, EngineDiagnosisState::Ready);
        let (port, builtin) = routing_port(selection, vec![external.clone()]);
        port.set_chrome_authorizer(Arc::new(UntilChecked(external.clone())));
        let sent = port.send(&thread(), request, soon()).await;
        assert_eq!(external.diagnoses.load(Ordering::SeqCst), 1);
        assert!(external.ops().is_empty(), "{sent:?}");
        assert_eq!(builtin.ops().len(), elsewhere, "{sent:?}");
    }
}

#[tokio::test]
async fn explicit_chrome_operations_are_refused_without_an_authorizer() {
    let chrome = FakeExternal::serving(BrowserEngine::Chrome, EngineDiagnosisState::Ready);
    let builtin = Arc::new(FakeBuiltin::default());
    let externals: Vec<Arc<dyn ExternalTabEngine>> = vec![chrome.clone()];
    let port = RoutingTabPort::new(builtin.clone(), externals, EngineSelection::Default, "mac");
    let requests = [
        ScreenTabRequest::OpenInEngine {
            url: ScreenRelayUrl::new("https://example.com/").unwrap(),
            engine: BrowserEngine::Chrome,
            profile: None,
        },
        ScreenTabRequest::ListEngineTabs {
            engine: BrowserEngine::Chrome,
            profile: None,
        },
        claim(BrowserEngine::Chrome, "tab-1"),
    ];
    for request in requests {
        let result = port.send(&thread(), request, soon()).await;
        assert!(
            matches!(result, TabSend::Answered(ScreenTabOutcome::Refused { reason: ScreenTabRefusalReason::Unknown(ref code), .. }) if code == "chrome_access_refused")
        );
    }
    assert!(chrome.ops().is_empty());
    assert!(builtin.ops().is_empty());
}

#[tokio::test]
async fn chrome_handle_is_reauthorized_after_run_changes() {
    struct Changing(AtomicUsize);
    impl ChromeExecutionAuthorizer for Changing {
        fn context(
            &self,
            thread: &ThreadId,
            profile: Option<&str>,
            action: ChromeAction,
        ) -> Option<ChromeAuthContext> {
            let run = self.0.load(Ordering::SeqCst);
            let mut ctx = TestChromeAuthorizer.context(thread, profile, action)?;
            ctx.run_id = goat2_contracts::RunId::new(format!("run-{run}"));
            if run >= 2 {
                ctx.provenance = ChromeInputProvenance::Other;
            }
            if run == 3 {
                ctx.bot = ChromeBotState::Refused;
            }
            Some(ctx)
        }
    }
    let chrome = FakeExternal::new(
        BrowserEngine::Chrome,
        EngineDiagnosisState::Ready,
        Box::new(|request| match request {
            ScreenTabRequest::ClaimExternalTab { .. } => opened(&key(THREAD), "chrome-1"),
            _ => ok(),
        }),
    );
    let (port, _) = routing_port(EngineSelection::Default, vec![chrome.clone()]);
    let authorizer = Arc::new(Changing(AtomicUsize::new(1)));
    port.set_chrome_authorizer(authorizer.clone());
    let open = claim(BrowserEngine::Chrome, "chrome-1");
    assert!(is_ok(&port.send(&thread(), open, soon()).await));
    authorizer.0.store(2, Ordering::SeqCst);
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref(THREAD, "chrome-1"),
    };
    assert!(is_ok(&port.send(&thread(), status, soon()).await));
    authorizer.0.store(3, Ordering::SeqCst);
    let result = port
        .send(
            &thread(),
            ScreenTabRequest::Close {
                tab_ref: tab_ref(THREAD, "chrome-1"),
                by_person: None,
            },
            soon(),
        )
        .await;
    assert!(
        matches!(result, TabSend::Answered(ScreenTabOutcome::Refused { reason: ScreenTabRefusalReason::Unknown(ref code), .. }) if code == "chrome_access_refused")
    );
    assert_eq!(chrome.ops(), ["claim_external_tab", "status"]);
}

/// A page that did not load is the answer: no second engine opens it, and the record does not speak of a tab.
#[tokio::test]
async fn a_page_that_did_not_load_is_not_opened_in_another_engine() {
    let aside = FakeExternal::new(
        BrowserEngine::Aside,
        EngineDiagnosisState::Ready,
        Box::new(|_| {
            TabSend::Answered(ScreenTabOutcome::Unknown {
                reason: serde_json::from_value(serde_json::json!("navigation_failed")).unwrap(),
            })
        }),
    );
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside]);
    let mark = port.choice_mark();
    port.send(&thread(), open("https://example.com/"), soon())
        .await;
    assert!(builtin.ops().is_empty());
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(
        choice.attempts[0].reason.as_deref(),
        Some("the page did not load")
    );
}

#[tokio::test]
async fn the_default_opens_in_goat_browser_without_checking_any_engine() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(EngineSelection::Default, vec![aside.clone()]);
    let mark = port.choice_mark();
    let sent = port
        .send(&thread(), open("https://example.com/"), soon())
        .await;
    assert!(is_ok(&sent));
    assert_eq!(builtin.ops(), ["open"]);
    assert_eq!(
        aside.diagnoses.load(Ordering::SeqCst),
        0,
        "no readiness check at all"
    );
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Builtin);
    assert_eq!(choice.device, "mac");
    assert_eq!(choice.attempts.len(), 1);
    assert!(choice.attempts[0].ok);
}

#[tokio::test]
async fn automatic_routing_opens_in_aside_when_it_is_ready() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    let mark = port.choice_mark();
    let sent = port
        .send(&thread(), open("https://example.com/"), soon())
        .await;
    assert!(is_ok(&sent));
    assert_eq!(aside.ops(), ["open"]);
    assert!(builtin.ops().is_empty());
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Aside);
    assert_eq!(
        choice.attempts,
        vec![EngineAttempt {
            engine: BrowserEngine::Aside,
            ok: true,
            reason: None
        }]
    );
    assert!(
        choice.reason.starts_with("Aside is the first ready engine"),
        "{}",
        choice.reason
    );
}

#[tokio::test]
async fn local_pages_open_in_goat_browser_and_aside_is_never_asked() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    for url in [
        "http://localhost:3000/",
        "http://127.0.0.1:8080/",
        "http://[::1]/",
        "https://app.test/",
        "http://nas.local/",
    ] {
        let mark = port.choice_mark();
        assert!(
            is_ok(&port.send(&thread(), open(url), soon()).await),
            "{url}"
        );
        let choice = port.choice_since(&thread(), mark).unwrap();
        assert_eq!(choice.engine, BrowserEngine::Builtin, "{url}");
        assert!(choice.reason.starts_with("Local development page"), "{url}");
    }
    assert_eq!(builtin.ops().len(), 5);
    assert_eq!(aside.diagnoses.load(Ordering::SeqCst), 0);
    assert!(aside.ops().is_empty());
}

#[tokio::test]
async fn a_named_engine_wins_over_the_local_rule() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(
        EngineSelection::Explicit(BrowserEngine::Aside),
        vec![aside.clone()],
    );
    let mark = port.choice_mark();
    assert!(is_ok(
        &port
            .send(&thread(), open("http://localhost:3000/"), soon())
            .await
    ));
    assert_eq!(aside.ops(), ["open"]);
    assert!(builtin.ops().is_empty());
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert!(
        choice
            .reason
            .contains("console and network logs are only in GOAT browser"),
        "{}",
        choice.reason
    );
}

#[tokio::test]
async fn every_skipped_engine_is_recorded_with_its_diagnosis() {
    for (state, reason) in [
        (EngineDiagnosisState::NotInstalled, "not installed: Fix it."),
        (EngineDiagnosisState::NotRunning, "not running: Fix it."),
        (EngineDiagnosisState::NotSignedIn, "not signed in: Fix it."),
        (EngineDiagnosisState::Busy, "busy: Fix it."),
    ] {
        let aside = FakeExternal::serving(BrowserEngine::Aside, state.clone());
        let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
        let mark = port.choice_mark();
        assert!(is_ok(
            &port
                .send(&thread(), open("https://example.com/"), soon())
                .await
        ));
        assert!(
            aside.ops().is_empty(),
            "{state:?}: a not-ready engine gets no request"
        );
        assert_eq!(builtin.ops(), ["open"]);
        let choice = port.choice_since(&thread(), mark).unwrap();
        assert_eq!(choice.engine, BrowserEngine::Builtin);
        let engines: Vec<_> = choice
            .attempts
            .iter()
            .map(|a| (a.engine.clone(), a.ok))
            .collect();
        assert_eq!(
            engines,
            vec![
                (BrowserEngine::Aside, false),
                (BrowserEngine::Chrome, false),
                (BrowserEngine::Ego, false),
                (BrowserEngine::Builtin, true)
            ],
            "{state:?}"
        );
        assert_eq!(choice.attempts[0].reason.as_deref(), Some(reason));
        assert_eq!(
            choice.attempts[1].reason.as_deref(),
            Some(routing::NO_ADAPTER_REASON)
        );
        assert!(
            choice
                .reason
                .contains("No engine before GOAT browser was ready"),
            "{}",
            choice.reason
        );
    }
}

#[tokio::test]
async fn a_named_engine_that_is_not_ready_falls_back_visibly() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::NotSignedIn);
    let (port, builtin) =
        routing_port(EngineSelection::Explicit(BrowserEngine::Aside), vec![aside]);
    let mark = port.choice_mark();
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    assert_eq!(builtin.ops(), ["open"]);
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Builtin);
    assert!(
        choice
            .reason
            .starts_with("Aside was requested but is not ready"),
        "{}",
        choice.reason
    );
    assert_eq!(
        choice.attempts[0].reason.as_deref(),
        Some("not signed in: Fix it.")
    );
}

#[tokio::test]
async fn an_open_that_may_have_landed_is_never_repeated_elsewhere() {
    let aside = FakeExternal::new(
        BrowserEngine::Aside,
        EngineDiagnosisState::Ready,
        Box::new(|_| TabSend::NoAnswer),
    );
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    let mark = port.choice_mark();
    let sent = port
        .send(&thread(), open("https://example.com/"), soon())
        .await;
    assert!(matches!(sent, TabSend::NoAnswer));
    assert!(
        builtin.ops().is_empty(),
        "GOAT browser must not open a second tab"
    );
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Aside);
    assert_eq!(
        choice.attempts[0].reason.as_deref(),
        Some("no answer; the tab may have opened")
    );

    // An open the engine refused reached no page: the next engine may open it, on the record.
    let refusing = FakeExternal::new(
        BrowserEngine::Aside,
        EngineDiagnosisState::Ready,
        Box::new(|_| refused(ScreenTabRefusalReason::Unavailable)),
    );
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![refusing]);
    let mark = port.choice_mark();
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    assert_eq!(builtin.ops(), ["open"]);
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(
        choice.attempts[0].reason.as_deref(),
        Some("refused the tab (unavailable)")
    );
}

#[tokio::test]
async fn calls_stay_on_the_engine_that_opened_the_tab_even_when_it_stops() {
    let aside = FakeExternal::new(
        BrowserEngine::Aside,
        EngineDiagnosisState::Ready,
        Box::new(|request| match request {
            ScreenTabRequest::Open { .. } => opened(&key(THREAD), "aside-1"),
            _ => refused(ScreenTabRefusalReason::Disconnected),
        }),
    );
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    let mark = port.choice_mark();
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref(THREAD, "aside-1"),
    };
    let sent = port.send(&thread(), status, soon()).await;
    assert!(matches!(
        sent,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            ..
        })
    ));
    assert_eq!(aside.ops(), ["open", "status"]);
    assert!(
        builtin.ops().is_empty(),
        "the call never moves to GOAT browser"
    );
    // The cell that only used the tab still reports the tab's engine.
    assert_eq!(
        port.choice_since(&thread(), mark).unwrap().engine,
        BrowserEngine::Aside
    );
}

#[tokio::test]
async fn a_later_tab_in_another_engine_names_the_switch() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, _builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    *aside.state.lock().unwrap() = EngineDiagnosisState::NotRunning;
    let mark = port.choice_mark();
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.org/"), soon())
            .await
    ));
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Builtin);
    assert!(
        choice.reason.ends_with("; this thread used Aside before"),
        "{}",
        choice.reason
    );
}

#[tokio::test]
async fn closing_an_external_tab_forgets_it_and_unknown_tabs_go_to_goat_browser() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    let close = ScreenTabRequest::Close {
        tab_ref: tab_ref(THREAD, "aside-1"),
        by_person: None,
    };
    assert!(is_ok(&port.send(&thread(), close, soon()).await));
    // The id is forgotten: a stale call no longer reaches Aside.
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref(THREAD, "aside-1"),
    };
    let _ = port.send(&thread(), status, soon()).await;
    assert_eq!(aside.ops(), ["open", "close"]);
    assert_eq!(builtin.ops(), ["status"]);

    // A tab GOAT browser holds (a person's tab, or one opened before routing) reports GOAT browser.
    let mark = port.choice_mark();
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref(THREAD, "desk-9"),
    };
    assert!(is_ok(&port.send(&thread(), status, soon()).await));
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Builtin);
    assert_eq!(choice.reason, "This tab is open in GOAT browser");
}

#[tokio::test]
async fn another_threads_external_tab_never_reaches_that_engine() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    let other = ThreadId::new("thr_b");
    let mark = port.choice_mark();
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref(THREAD, "aside-1"),
    };
    let _ = port.send(&other, status, soon()).await;
    assert_eq!(aside.ops(), ["open"]);
    assert_eq!(
        builtin.ops(),
        ["status"],
        "GOAT browser's own owner check refuses it"
    );
    assert!(port.choice_since(&other, mark).is_none());
}

#[tokio::test]
async fn choices_are_per_thread_and_only_after_the_mark() {
    let (port, _) = routing_port(EngineSelection::Default, vec![]);
    assert!(is_ok(
        &port
            .send(&thread(), open("https://example.com/"), soon())
            .await
    ));
    let mark = port.choice_mark();
    assert!(port.choice_since(&thread(), mark).is_none());
    let other = ThreadId::new("thr_b");
    assert!(is_ok(
        &port
            .send(&other, open("https://example.com/"), soon())
            .await
    ));
    assert!(port.choice_since(&thread(), mark).is_none());
    assert!(port.choice_since(&other, mark).is_some());
}

#[tokio::test]
async fn only_an_engine_that_could_not_serve_falls_through() {
    use goat2_contracts::screen_relay::{
        ScreenRelayRequestId, ScreenTabReceipt, ScreenTabReceiptKind,
    };
    let dispatched = || ScreenTabReceipt {
        kind: ScreenTabReceiptKind::Dispatched,
        request_id: ScreenRelayRequestId::new(
            "0123456789abcdef0123456789abcdef.host0123456789abcdef-1:1",
        )
        .unwrap(),
    };
    // A refusal that contradicts itself (dispatched) may have landed; a page refusal is the answer.
    let outcomes: Vec<(TabSend, bool)> = vec![
        (
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unavailable,
                receipt: Some(dispatched()),
                diagnostic: None,
            }),
            false,
        ),
        (refused(ScreenTabRefusalReason::NotAuthorized), false),
        (refused(ScreenTabRefusalReason::MethodNotAllowed), false),
        (refused(ScreenTabRefusalReason::Disconnected), true),
        (refused(ScreenTabRefusalReason::TabLimit), true),
        (refused(ScreenTabRefusalReason::ExtensionNotConnected), true),
        (
            refused(ScreenTabRefusalReason::ProfileSelectionRequired),
            true,
        ),
        (TabSend::NotSent, true),
        (TabSend::Unavailable, true),
    ];
    for (outcome, falls_through) in outcomes {
        let answer = Arc::new(Mutex::new(Some(outcome)));
        let script = {
            let answer = answer.clone();
            Box::new(move |_: &ScreenTabRequest| answer.lock().unwrap().take().unwrap())
                as SendScript
        };
        let aside = FakeExternal::new(BrowserEngine::Aside, EngineDiagnosisState::Ready, script);
        let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside]);
        let sent = port
            .send(&thread(), open("https://example.com/"), soon())
            .await;
        assert_eq!(builtin.ops().len(), usize::from(falls_through), "{sent:?}");
        assert_eq!(is_ok(&sent), falls_through, "{sent:?}");
    }
}

fn listing(tabs: serde_json::Value) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: None,
        value: ScreenRelayValue::new(json!({ "tabs": tabs })),
        truncated: false,
        receipt: None,
    })
}

/// One listing covers every engine the thread has tabs in. An engine that cannot list still has its tab named, and
/// another thread's listing holds none of them.
#[tokio::test]
async fn a_listing_merges_the_threads_tabs_of_every_engine() {
    let aside = FakeExternal::new(
        BrowserEngine::Aside,
        EngineDiagnosisState::Ready,
        Box::new(|request| match request {
            ScreenTabRequest::Open { .. } => opened(&key(THREAD), "aside-1"),
            _ => refused(ScreenTabRefusalReason::UnsupportedOp),
        }),
    );
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    port.send(&thread(), open("https://example.com/"), soon())
        .await;
    let listed = port
        .send(&thread(), ScreenTabRequest::ListTabs {}, soon())
        .await;
    assert_eq!(
        listed_tabs(&listed),
        [json!({"tabId": "aside-1", "engine": "aside"})]
    );
    assert_eq!(builtin.ops(), ["list_tabs"]);
    let other = port
        .send(
            &ThreadId::new("thr_b"),
            ScreenTabRequest::ListTabs {},
            soon(),
        )
        .await;
    assert!(listed_tabs(&other).is_empty(), "{other:?}");
}

/// An engine that shows all of the person's tabs answers with this thread's own ones only.
#[tokio::test]
async fn a_merged_listing_leaves_out_the_persons_other_tabs() {
    let ego = FakeExternal::new(
        BrowserEngine::Ego,
        EngineDiagnosisState::Ready,
        Box::new(|request| match request {
            ScreenTabRequest::Open { .. } => opened(&key(THREAD), "ego-1"),
            _ => listing(json!([
                {"tabId": "ego-1", "title": "Mine"},
                {"tabId": "ego-2", "title": "The person's mail"}
            ])),
        }),
    );
    let (port, _) = routing_port(EngineSelection::Auto, vec![ego]);
    port.send(&thread(), open("https://example.com/"), soon())
        .await;
    let listed = port
        .send(&thread(), ScreenTabRequest::ListTabs {}, soon())
        .await;
    assert_eq!(
        listed_tabs(&listed),
        [json!({"tabId": "ego-1", "title": "Mine", "engine": "ego"})]
    );
}

/// Each connected profile is asked for its own tabs, so a second profile does not empty the listing.
#[tokio::test]
async fn a_merged_listing_asks_every_profile_the_thread_has_tabs_in() {
    let next = AtomicUsize::new(0);
    let ego = FakeExternal::new(
        BrowserEngine::Ego,
        EngineDiagnosisState::Ready,
        Box::new(move |request| match request {
            ScreenTabRequest::Open { .. } => {
                let id = ["1@work", "2@home"][next.fetch_add(1, Ordering::SeqCst)];
                opened(&key(THREAD), id)
            }
            ScreenTabRequest::ListEngineTabs {
                profile: Some(p), ..
            } => listing(
                json!([{"tabId": if p.as_str() == "work" { "1@work" } else { "2@home" }, "title": p.as_str()}]),
            ),
            _ => refused(ScreenTabRefusalReason::ProfileSelectionRequired),
        }),
    );
    let (port, _) = routing_port(EngineSelection::Auto, vec![ego]);
    for _ in 0..2 {
        port.send(&thread(), open("https://example.com/"), soon())
            .await;
    }
    let listed = port
        .send(&thread(), ScreenTabRequest::ListTabs {}, soon())
        .await;
    let titles: Vec<_> = listed_tabs(&listed)
        .iter()
        .map(|t| t["title"].clone())
        .collect();
    assert_eq!(titles, ["home", "work"]);
}

/// GOAT browser serves its own claims; it is not reached through an extension. The choice names the backend.
#[tokio::test]
async fn a_builtin_claim_goes_to_goat_browser_and_reports_its_backend() {
    let (port, builtin) = routing_port(EngineSelection::Default, vec![]);
    let mark = port.choice_mark();
    let sent = port
        .send(&thread(), claim(BrowserEngine::Builtin, "mine"), soon())
        .await;
    assert!(is_ok(&sent), "{sent:?}");
    assert_eq!(builtin.ops(), ["claim_external_tab"]);
    let choice = port.choice_since(&thread(), mark).unwrap();
    assert_eq!(choice.engine, BrowserEngine::Builtin);
    assert_eq!(
        choice.backend,
        Some(goat2_contracts::EngineBackend::Desktop)
    );
    port.set_chrome_authorizer(Arc::new(NoConsent));
    for engine in [BrowserEngine::Chrome, BrowserEngine::Aside] {
        let sent = port.send(&thread(), claim(engine, "mine"), soon()).await;
        assert!(
            format!("{sent:?}").contains("chrome_access_refused"),
            "{sent:?}"
        );
    }
}

/// Without a connected Aside its CLI serves a named open, behind the same consent, and it has no named profiles.
#[tokio::test]
async fn a_named_aside_open_falls_back_to_its_cli() {
    let aside = FakeExternal::serving(BrowserEngine::Aside, EngineDiagnosisState::Ready);
    let (port, builtin) = routing_port(EngineSelection::Auto, vec![aside.clone()]);
    let named = |profile: Option<&str>| ScreenTabRequest::OpenInEngine {
        url: ScreenRelayUrl::new("https://example.com/").unwrap(),
        engine: BrowserEngine::Aside,
        profile: profile.and_then(ScreenRelayShortText::new),
    };
    port.set_chrome_authorizer(Arc::new(NoConsent));
    assert!(!is_ok(&port.send(&thread(), named(None), soon()).await));
    port.set_chrome_authorizer(Arc::new(TestChromeAuthorizer));
    assert!(!is_ok(
        &port.send(&thread(), named(Some("Work")), soon()).await
    ));
    assert!(aside.ops().is_empty() && builtin.ops().is_empty());
    let sent = port.send(&thread(), named(None), soon()).await;
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab_ref),
        ..
    }) = sent
    else {
        panic!("not opened: {sent:?}");
    };
    let status = ScreenTabRequest::Status { tab_ref };
    assert!(is_ok(&port.send(&thread(), status.clone(), soon()).await));
    // A later run of the thread without consent cannot use the tab it finds open.
    port.set_chrome_authorizer(Arc::new(NoConsent));
    let refused = port.send(&thread(), status, soon()).await;
    assert!(
        format!("{refused:?}").contains("chrome_access_refused"),
        "{refused:?}"
    );
    assert_eq!(aside.ops(), ["open", "status"]);
}
