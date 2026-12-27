//! Opening tabs at the same time (one shared context per thread, exact tab limits) and the emulation a
//! tab keeps when its session is attached again.

use super::*;
use crate::direct_cdp::egress::AgentPolicy;
use crate::direct_cdp::port::{DirectCdpConfig, DirectCdpTabPort};
use crate::direct_cdp::stability::reattach_session_once;
use crate::direct_cdp::test_support::*;
use async_trait::async_trait;
use goat2_contracts::screen_relay::ScreenBrowserPolicy;

/// A browser that answers every call, creates pages that never attach, and may refuse one method.
#[derive(Default)]
struct FakeCdp {
    calls: Mutex<Vec<(String, Value)>>,
    refuses: Option<&'static str>,
    /// How many times closing a page gets no answer.
    unanswered_closes: AtomicU64,
    next: AtomicU64,
}

impl FakeCdp {
    fn count(&self, method: &str) -> usize {
        self.params(method).len()
    }

    fn params(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let named = calls.iter().filter(|(name, _)| name == method);
        named.map(|(_, params)| params.clone()).collect()
    }
}

#[async_trait]
impl CdpTransport for FakeCdp {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.calls.lock().unwrap().push((method.to_owned(), params));
        if self.refuses == Some(method) {
            return Err(CdpError::Protocol {
                code: -32000,
                message: "refused".to_owned(),
            });
        }
        if method == "Target.closeTarget"
            && self
                .unanswered_closes
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
        {
            return Err(CdpError::Timeout);
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        Ok(match method {
            "Target.createBrowserContext" => {
                // Long enough for every open of the test to ask for its context meanwhile.
                // discipline-allow: test-fixed-sleep the fake browser's answer time; nothing is read back after it
                tokio::time::sleep(Duration::from_millis(100)).await;
                json!({"browserContextId": format!("ctx-{id}")})
            }
            "Target.createTarget" => json!({"targetId": "page-made"}),
            "Target.attachToTarget" => json!({"sessionId": "attached-again"}),
            "Page.getFrameTree" => json!({"frameTree": {"frame": {"id": "main"}}}),
            _ => json!({}),
        })
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

fn browser_on(cdp: &Arc<FakeCdp>) -> Arc<Browser> {
    let (_events, receiver) = mpsc::unbounded_channel();
    Browser::from_external_transport(
        cdp.clone(),
        Arc::new(HeadlessChromiumLifecycle::new(cdp.clone())),
        receiver,
        Arc::new(|| AgentPolicy {
            agent_access: true,
            blocked_hosts: Vec::new(),
            capture_redaction: None,
        }),
        true,
        "fake".to_owned(),
        (8, 32),
    )
}

async fn port_on(cdp: &Arc<FakeCdp>, per_thread: usize) -> DirectCdpTabPort {
    let mut config = DirectCdpConfig::for_host(None, None);
    config.max_tabs_per_thread = per_thread;
    let policy = ScreenBrowserPolicy {
        generation: 1,
        agent_access: true,
        blocked_browser_hosts: Vec::new(),
        capture_redaction: None,
    };
    DirectCdpTabPort::from_browser(browser_on(cdp), config, policy).await
}

/// Opens `count` tabs at once; answers the reason each open was refused with.
async fn open_at_once(port: &DirectCdpTabPort, count: usize, op: &Value) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_millis(700);
    let opens = (0..count).map(|_| send_by(port, op.clone(), deadline));
    let outcomes = futures_util::future::join_all(opens).await;
    outcomes.into_iter().map(refusal).collect()
}

#[tokio::test]
async fn tabs_opened_at_once_share_one_context_that_is_disposed_once() {
    let cdp = Arc::new(FakeCdp::default());
    let port = port_on(&cdp, 8).await;
    let open = json!({"op": "open", "url": "http://127.0.0.1:20001/"});
    // No page ever attaches, so every open runs into its deadline and gives its context back.
    assert_eq!(open_at_once(&port, 5, &open).await, ["expired"; 5]);
    assert_eq!(cdp.count("Target.createBrowserContext"), 1);
    assert_eq!(cdp.count("Target.createTarget"), 5);
    assert_eq!(cdp.count("Target.disposeBrowserContext"), 1);
    // An incognito tab still gets a context of its own.
    let incognito = json!({"op": "open_with_profile", "url": "http://127.0.0.1:20001/", "profile": {"incognito": true}});
    assert_eq!(open_at_once(&port, 2, &incognito).await, ["expired"; 2]);
    assert_eq!(cdp.count("Target.createBrowserContext"), 3);
}

#[tokio::test]
async fn tabs_opened_at_once_never_pass_the_tab_limit_together() {
    let cdp = Arc::new(FakeCdp::default());
    let port = port_on(&cdp, 2).await;
    let open = json!({"op": "open", "url": "http://127.0.0.1:20001/"});
    // The second round shows that an open that failed gave its place back.
    for round in 1..=2 {
        let mut refusals = open_at_once(&port, 6, &open).await;
        refusals.sort_unstable();
        assert_eq!(
            refusals,
            [
                "expired",
                "expired",
                "tab_limit",
                "tab_limit",
                "tab_limit",
                "tab_limit"
            ]
        );
        assert_eq!(cdp.count("Target.createTarget"), 2 * round);
    }
}

/// Nothing of an open that ended without its tab is left: no tab, no place, no page and no context.
async fn left_nothing_behind(cdp: &FakeCdp, browser: &Browser) -> bool {
    eventually(|| async {
        let state = browser.state.lock().unwrap();
        let kept = state.tab_counts(thread().as_str()) != (0, 0)
            || !state.contexts.is_empty()
            || !state.thread_contexts.is_empty();
        !kept
            && cdp.count("Target.closeTarget") == 1
            && cdp.count("Target.disposeBrowserContext") == 1
    })
    .await
}

#[tokio::test]
async fn an_open_nobody_waits_for_any_more_leaves_nothing_behind() {
    let cdp = Arc::new(FakeCdp::default());
    let port = port_on(&cdp, 8).await;
    let browser = port.running_browser().await.unwrap();
    let open = send(
        &port,
        json!({"op": "open", "url": "http://127.0.0.1:20001/"}),
    );
    let page_made = eventually(|| async { cdp.count("Target.createTarget") == 1 });
    tokio::select! {
        outcome = open => panic!("its page never attaches: {outcome:?}"),
        made = page_made => assert!(made),
    }
    assert!(left_nothing_behind(&cdp, &browser).await);
}

/// Another tab keeps the shared context, so only closing the page itself ends it.
#[tokio::test]
async fn a_page_whose_close_got_no_answer_is_closed_again() {
    let cdp = Arc::new(FakeCdp {
        unanswered_closes: AtomicU64::new(2),
        ..FakeCdp::default()
    });
    let browser = browser_on(&cdp);
    let mut opening = browser.reserve_tab("thread", (8, 32)).unwrap();
    browser
        .context_for(&mut opening, false, soon())
        .await
        .unwrap();
    opening.created("page-made");
    let mut other = browser.reserve_tab("thread", (8, 32)).unwrap();
    browser
        .context_for(&mut other, false, soon())
        .await
        .unwrap();
    opening.undo().await;
    assert!(eventually(|| async { cdp.count("Target.closeTarget") == 3 }).await);
    assert_eq!(cdp.count("Target.disposeBrowserContext"), 0);
}

/// A real page that still waits for the debugger when nobody wants it any more.
#[tokio::test]
async fn a_paused_page_of_an_open_given_up_is_closed_beside_another_tab() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body>stays</body></html>")).await;
    let tab = open(&port, &server.url("/")).await;
    let browser = port.running_browser().await.unwrap();
    let mut opening = browser.reserve_tab(thread().as_str(), (8, 32)).unwrap();
    let context = browser
        .context_for(&mut opening, false, soon())
        .await
        .unwrap();
    let creating = CreateInFlight::start(&browser, &context.id);
    let params = json!({"url": "about:blank", "browserContextId": context.id});
    let made = browser
        .call_session(None, "Target.createTarget", params, soon())
        .await
        .unwrap();
    let page = made["targetId"].as_str().unwrap().to_owned();
    opening.created(&page);
    creating.created(&page);
    let waits = eventually(|| async { browser.state.lock().unwrap().new_pages.uses(&context.id) });
    assert!(waits.await);
    drop(opening);
    let gone = eventually(|| async {
        let targets = browser
            .call_session(None, "Target.getTargets", json!({}), soon())
            .await
            .unwrap();
        let targets = targets["targetInfos"].as_array().unwrap().clone();
        !targets.iter().any(|t| t["targetId"] == page.as_str())
    });
    assert!(gone.await, "the page nobody opened is still there");
    ok_parts(send(&port, json!({"op": "status", "tabRef": tab})).await);
    port.shutdown().await;
}

#[tokio::test]
async fn a_tab_whose_page_cannot_be_resumed_leaves_nothing_behind() {
    use crate::direct_cdp::new_pages::WaitingPage;
    let cdp = Arc::new(FakeCdp {
        refuses: Some("Runtime.runIfWaitingForDebugger"),
        ..FakeCdp::default()
    });
    let port = port_on(&cdp, 8).await;
    let browser = port.running_browser().await.unwrap();
    // The page attaches once it was asked for (what events.rs does in a real browser).
    let attach = async {
        assert!(eventually(|| async { cdp.count("Target.createTarget") == 1 }).await);
        let context_id = cdp.params("Target.createTarget")[0]["browserContextId"].clone();
        let page = WaitingPage {
            target_id: "page-made".to_owned(),
            session: "session".to_owned(),
            context_id: context_id.as_str().unwrap().to_owned(),
            blank: true,
        };
        let mut state = browser.state.lock().unwrap();
        state.new_pages.attached(page, Instant::now());
        drop(state);
        browser.attached.notify_waiters();
    };
    let open = send(
        &port,
        json!({"op": "open", "url": "http://127.0.0.1:20001/"}),
    );
    let (outcome, ()) = tokio::join!(open, attach);
    assert_eq!(refusal(outcome), "unavailable");
    assert_eq!(cdp.count("Runtime.runIfWaitingForDebugger"), 1);
    assert!(left_nothing_behind(&cdp, &browser).await);
}

/// A browser with the tab "t" in session "old", emulating `emulation`.
fn emulating(cdp: &Arc<FakeCdp>, emulation: &Value) -> Arc<Browser> {
    let browser = browser_on(cdp);
    let context = Arc::new(Context {
        id: "ctx".to_owned(),
        thread_key: "thread".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: None,
    });
    browser.register_tab(new_tab_entry(NewTab {
        thread_key: "thread",
        context: &context,
        target_id: "page",
        session: "old",
        tab_id: "t".to_owned(),
        main_frame_id: "page".to_owned(),
        popup: None,
    }));
    browser.with_tab("t", |t| t.emulation = emulation.as_object().cloned());
    browser
}

#[tokio::test]
async fn a_session_attached_again_gets_the_emulation_the_tab_had() {
    let cdp = Arc::new(FakeCdp::default());
    let emulation = json!({"viewport": {"width": 390, "height": 844, "deviceScaleFactor": 3.0, "isMobile": true, "hasTouch": true}, "colorScheme": "dark", "offline": true});
    let browser = emulating(&cdp, &emulation);
    reattach_session_once(&browser, "t", "old", soon())
        .await
        .unwrap();
    let last = |method: &str| cdp.params(method).pop().unwrap_or_default();
    let metrics = last("Emulation.setDeviceMetricsOverride");
    assert_eq!(
        (&metrics["width"], &metrics["height"], &metrics["mobile"]),
        (&json!(390), &json!(844), &json!(true))
    );
    assert_eq!(
        last("Emulation.setTouchEmulationEnabled")["enabled"],
        json!(true)
    );
    assert_eq!(
        last("Emulation.setEmulatedMedia")["features"][0]["value"],
        json!("dark")
    );
    assert_eq!(
        last("Network.emulateNetworkConditions")["offline"],
        json!(true)
    );
    let kept = browser.with_tab("t", |t| t.emulation.clone()).flatten();
    assert_eq!(kept.map(Value::Object), Some(emulation));
}

#[tokio::test]
async fn emulation_that_cannot_be_restored_is_forgotten() {
    let cdp = Arc::new(FakeCdp {
        refuses: Some("Emulation.setTouchEmulationEnabled"),
        ..FakeCdp::default()
    });
    let browser = emulating(
        &cdp,
        &json!({"viewport": {"width": 390, "height": 844, "hasTouch": true}}),
    );
    reattach_session_once(&browser, "t", "old", soon())
        .await
        .unwrap();
    assert_eq!(
        browser.with_tab("t", |t| t.emulation.clone()),
        Some(None),
        "the tab must not claim an emulation its page does not have"
    );
    // The part that did land is taken back: the page has the default viewport again.
    let metrics = cdp
        .params("Emulation.setDeviceMetricsOverride")
        .pop()
        .unwrap();
    assert_eq!(metrics["width"], json!(DEFAULT_VIEWPORT.0));
}

#[tokio::test]
async fn a_real_page_keeps_its_emulation_when_its_session_is_attached_again() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body>wide</body></html>")).await;
    let tab = open(&port, &server.url("/")).await;
    let emulation = json!({"viewport": {"width": 800, "height": 600}, "colorScheme": "dark"});
    ok_parts(
        send(
            &port,
            json!({"op": "emulate", "tabRef": tab, "emulation": emulation}),
        )
        .await,
    );
    let browser = port.running_browser().await.unwrap();
    let id = tab["tabId"].as_str().unwrap();
    let old = browser.with_tab(id, |t| t.session_id.clone()).unwrap();
    let new = reattach_session_once(&browser, id, &old, soon())
        .await
        .unwrap();
    let expression =
        "[innerWidth, innerHeight, matchMedia('(prefers-color-scheme: dark)').matches].join()";
    let shown = browser
        .call_session(
            Some(&new),
            "Runtime.evaluate",
            json!({"expression": expression}),
            soon(),
        )
        .await
        .unwrap();
    assert_eq!(shown["result"]["value"], "800,600,true");
    port.shutdown().await;
}
