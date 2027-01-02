// discipline-allow: test-bloat-ratio end-to-end tests for chrome_live.rs, attached.rs, worker.rs, follow_cast.rs, and ops_live/attached.rs
//! The live view of a tab in the person's own Chrome, from the hub through the real broker to a scripted extension.

use super::*;
use crate::chrome_bridge::broker::ChromeBridgeBroker;
use crate::chrome_bridge::framing::{read_frame_async, write_frame_async};
use crate::chrome_bridge::ipc::IpcStream;
use crate::chrome_bridge::tests::{connect_fake_extension, short_temp_dir};
use crate::chrome_bridge::{MAX_HOST_FRAME_BYTES, PROTOCOL_VERSION};
use crate::screen::engines::chrome_authorizer::{
    ChromeAction, ChromeAuthContext, ChromeExecutionAuthorizer, TestChromeAuthorizer,
};
use crate::screen::engines::{ChromeExtensionEngine, EngineSelection, RoutingTabPort};
use crate::screen::relay::TabRelay;
use goat2_contracts::BrowserEngine;
use goat2_contracts::screen_relay::ScreenRelayTabId;
use serde_json::{Value, json};
use tokio::io::{ReadHalf, WriteHalf};

const SHOP: &str = "https://shop.test/";
const DOCS: &str = "https://docs.test/";

/// A page of 200x100 with a password field, in a window that can be minimized. Each picture of it is another red.
/// While somebody pinches it, its zoom is another one each time it is read.
struct Chrome {
    writer: tokio::sync::Mutex<WriteHalf<IpcStream>>,
    minimized: AtomicBool,
    pinched: AtomicBool,
    fail_next_unpainted: AtomicBool,
    active_tab_id: AtomicU64,
    reads: AtomicU64,
    shots: AtomicU64,
    asked: Mutex<Vec<Value>>,
    asked_notify: tokio::sync::Notify,
}

impl Chrome {
    fn serve(stream: IpcStream) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let (reader, writer) = tokio::io::split(stream);
        let chrome = Arc::new(Self {
            writer: tokio::sync::Mutex::new(writer),
            minimized: AtomicBool::new(false),
            pinched: AtomicBool::new(false),
            fail_next_unpainted: AtomicBool::new(false),
            active_tab_id: AtomicU64::new(7),
            reads: AtomicU64::new(0),
            shots: AtomicU64::new(0),
            asked: Mutex::default(),
            asked_notify: tokio::sync::Notify::new(),
        });
        let serving = tokio::spawn(chrome.clone().answer_all(reader));
        (chrome, serving)
    }

    async fn answer_all(self: Arc<Self>, mut reader: ReadHalf<IpcStream>) {
        while let Ok(bytes) = read_frame_async(&mut reader, MAX_HOST_FRAME_BYTES).await {
            let asked: Value = serde_json::from_slice(&bytes).expect("json");
            let answer = match asked["t"].as_str() {
                Some("lifecycle.req") => {
                    let result = self.lifecycle(&asked);
                    json!({"t": "lifecycle.res", "reqId": asked["reqId"], "ok": true, "result": result})
                }
                Some("cdp.call") => match self.cdp(&asked) {
                    Ok(result) => {
                        json!({"t": "cdp.res", "reqId": asked["reqId"], "ok": true, "result": result})
                    }
                    Err(code) => {
                        json!({"t": "cdp.res", "reqId": asked["reqId"], "ok": false, "error": {"code": code, "message": code, "nothingSent": true}})
                    }
                },
                _ => continue,
            };
            self.asked.lock().unwrap().push(asked);
            self.asked_notify.notify_waiters();
            self.tell(answer).await;
        }
    }

    async fn tell(&self, mut frame: Value) {
        frame["v"] = json!(PROTOCOL_VERSION);
        let bytes = serde_json::to_vec(&frame).unwrap();
        let mut writer = self.writer.lock().await;
        let _ = write_frame_async(&mut *writer, &bytes, MAX_HOST_FRAME_BYTES).await;
    }

    async fn show(&self, url: &str, minimized: bool) {
        self.show_tab(7, url, minimized).await;
    }

    async fn show_tab(&self, tab_id: u64, url: &str, minimized: bool) {
        self.minimized.store(minimized, Ordering::Release);
        let update = json!({"t": "tab.updated", "tabId": tab_id, "url": url, "status": "complete", "discarded": false, "minimized": minimized});
        self.tell(update).await;
    }

    async fn activate_tab(&self, tab_id: u64, url: &str, sensitive: bool) {
        self.active_tab_id.store(tab_id, Ordering::Release);
        let ev = json!({
            "t": "active_tab.changed",
            "tabId": tab_id,
            "windowId": 1,
            "url": url,
            "status": "complete",
            "sensitive": sensitive,
            "incognito": false,
        });
        self.tell(ev).await;
    }

    fn lifecycle(&self, asked: &Value) -> Value {
        let active_id = self.active_tab_id.load(Ordering::Acquire);
        let tab7 = json!({
            "externalTabId": 7, "windowId": 1, "url": SHOP, "title": "Shop", "active": active_id == 7, "pinned": false,
            "incognito": false, "discarded": false, "agentOwned": false,
            "windowMinimized": self.minimized.load(Ordering::Acquire),
        });
        let tab8 = json!({
            "externalTabId": 8, "windowId": 1, "url": DOCS, "title": "Docs", "active": active_id == 8, "pinned": false,
            "incognito": false, "discarded": false, "agentOwned": false,
            "windowMinimized": self.minimized.load(Ordering::Acquire),
        });
        match asked["op"].as_str() {
            Some("claim_user_tab") => tab7,
            Some("list_tabs") => json!({"tabs": [tab7, tab8]}),
            Some("preview.follow_active") => {
                if asked["payload"]["enabled"].as_bool() == Some(true) {
                    json!({
                        "enabled": true,
                        "activeTab": {
                            "tabId": active_id,
                            "windowId": 1,
                            "url": if active_id == 8 { DOCS } else { SHOP },
                            "status": "complete",
                            "sensitive": false,
                            "incognito": false,
                        }
                    })
                } else {
                    json!({"enabled": false})
                }
            }
            Some("preview.start") => json!({"started": true}),
            Some("preview.stop") => json!({"stopped": true}),
            _ => json!({}),
        }
    }

    fn cdp(&self, asked: &Value) -> Result<Value, &'static str> {
        let tab_url = if asked["tabId"].as_u64() == Some(8) {
            DOCS
        } else {
            SHOP
        };
        Ok(match asked["method"].as_str().unwrap() {
            "Page.getFrameTree" => json!({"frameTree": {"frame": {"id": "main", "url": tab_url}}}),
            "Page.createIsolatedWorld" => json!({"executionContextId": 5}),
            "Page.getLayoutMetrics" => {
                json!({"cssLayoutViewport": {"clientWidth": 200, "clientHeight": 100}})
            }
            "Network.getCookies" => json!({"cookies": []}),
            "DOM.getDocument" => json!({"root": {"nodeType": 9, "nodeName": "#document"}}),
            "Page.captureScreenshot" => {
                if self.fail_next_unpainted.swap(false, Ordering::AcqRel) {
                    return Err("unpainted_tab");
                }
                let shade = 150 + 10 * (self.shots.fetch_add(1, Ordering::AcqRel) % 10) as u8;
                let page = image::RgbImage::from_pixel(200, 100, image::Rgb([shade, 0, 0]));
                let mut jpeg = Vec::new();
                let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
                page.write_with_encoder(encoder).unwrap();
                json!({"data": base64::engine::general_purpose::STANDARD.encode(jpeg)})
            }
            "Runtime.callFunctionOn" => {
                let reads = self.reads.fetch_add(1, Ordering::AcqRel);
                let zoom = if self.pinched.load(Ordering::Acquire) {
                    1 + reads
                } else {
                    1
                };
                json!({"result": {"value": match asked["scriptId"].as_str() {
                    Some("sensitive_values") => json!({"values": ["hunter2-zebra"], "complete": true}),
                    Some("collect_redaction") => json!({
                        "ok": true, "origin": tab_url.trim_end_matches('/'), "dpr": 1.0, "pageScale": zoom, "viewportWidth": 200.0, "viewportHeight": 100.0,
                        "scrollX": 0.0, "scrollY": 0.0, "docWidth": 200.0, "docHeight": 100.0, "texts": [], "opaque": [], "overflow": false,
                        "fields": [{"index": 0, "type": "password", "autocomplete": null, "name": "pw", "id": null, "ariaLabel": null, "placeholder": null,
                            "title": null, "labelTexts": [], "value": "hunter2-zebra", "maskedByCss": false, "rects": [{"x": 0.0, "y": 0.0, "width": 60.0, "height": 40.0}]}],
                    }),
                    _ => json!({"visibilityState": "hidden", "readyState": "complete", "innerWidth": 200, "innerHeight": 100, "paintEntries": 0, "hasBody": true, "isBlank": false}),
                }}})
            }
            _ => json!({}),
        })
    }

    fn sent(&self, of: impl Fn(&Value) -> bool) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| of(a)).count()
    }
}

/// The owner's consent, until it is taken back.
struct Consent(AtomicBool);

impl ChromeExecutionAuthorizer for Consent {
    fn context(
        &self,
        thread: &ThreadId,
        profile: Option<&str>,
        action: ChromeAction,
    ) -> Option<ChromeAuthContext> {
        let given = self.0.load(Ordering::Acquire);
        given
            .then(|| TestChromeAuthorizer.context(thread, profile, action))
            .flatten()
    }
}

/// The next event that is a picture (None), or that says why there is none.
async fn until(viewer: &mut BrowserLiveFramesRx, wanted: Option<PreviewFrameNoPicture>) -> String {
    let seen = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some((event, ..)) = viewer.next_stamped().await {
            match event {
                PreviewFrameEvent::Frame { data, .. } if wanted.is_none() => return data,
                PreviewFrameEvent::Unavailable { reason } if wanted == Some(reason) => {
                    return String::new();
                }
                _ => {}
            }
        }
        panic!("the live view ended");
    });
    seen.await
        .unwrap_or_else(|_| panic!("never saw {wanted:?}"))
}

fn pixels(data: &str) -> ([u8; 3], [u8; 3]) {
    let jpeg = base64::engine::general_purpose::STANDARD.decode(data);
    let picture = image::load_from_memory(&jpeg.unwrap()).unwrap().to_rgb8();
    assert_eq!(picture.dimensions(), (200, 100));
    (picture.get_pixel(30, 20).0, picture.get_pixel(150, 80).0)
}

#[tokio::test]
async fn a_tab_in_the_persons_chrome_moves_in_the_live_view_masked_and_only_while_it_may() {
    use PreviewFrameNoPicture::{CaptureFailed, Paused, Private, WindowGone};
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("broker");
    let (stream, _, _) =
        connect_fake_extension(tmp.path(), "chrome", &"1".repeat(32), "Work", None).await;
    let (chrome, serving) = Chrome::serve(stream);

    let relay = Arc::new(TabRelay::new());
    relay.set_environment("env".into());
    let builtin = Arc::new(FallbackTabPort::new(relay, None));
    let engine = Arc::new(ChromeExtensionEngine::new(
        "mac",
        Some(broker.handle()),
        None,
    ));
    let external = vec![engine.clone() as _];
    let router = RoutingTabPort::new(builtin.clone(), external, EngineSelection::Default, "mac");
    let router = Arc::new(router);
    let consent = Arc::new(Consent(AtomicBool::new(true)));
    router.set_chrome_authorizer(consent.clone());
    let hub = BrowserLiveFramesHub::from_tabs(builtin);
    hub.show_attached(router.clone(), engine);

    let thread = ThreadId::new("t-1");
    let claim = ScreenTabRequest::ClaimExternalTab {
        engine: BrowserEngine::Chrome,
        tab_id: ScreenRelayTabId::new("7").unwrap(),
        profile: None,
        expected_origin: None,
        expected_url: None,
        mention_id: None,
    };
    let soon = Instant::now() + Duration::from_secs(5);
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab), ..
    }) = router.send(&thread, claim, soon).await
    else {
        panic!("the claim was not served");
    };
    let mark = router.choice_mark();
    let watch = |thread: &str, tab_id: Option<&str>| {
        hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new(thread),
            tab_id: tab_id.map(str::to_owned),
            ask: BrowserViewerAsk::clamped(Some(200), Some(100)),
            local_owner: false,
        })
    };

    // The picture moves, and the password field is covered in it. "The newest tab" is the same one.
    let mut viewer = watch("t-1", Some(tab.tab_id.as_str()));
    let (first, second) = (
        until(&mut viewer, None).await,
        until(&mut viewer, None).await,
    );
    assert_ne!(first, second);
    let (field, page) = pixels(&first);
    assert!(field.iter().all(|c| c.abs_diff(128) < 12), "{field:?}");
    assert!(page[0] > 130 && page[1] < 40, "{page:?}");
    until(&mut watch("t-1", None), None).await;

    // Another thread may neither see the tab nor can anybody drive it from a live view.
    until(
        &mut watch("t-2", Some(tab.tab_id.as_str())),
        Some(WindowGone),
    )
    .await;
    let alive = Arc::new(AtomicBool::new(true));
    let taken = hub.take_control(1, alive, &thread, Some(tab.tab_id.as_str()), None);
    assert!(taken.await.is_err());

    // An older extension tells nobody that the window is back.
    chrome.show(SHOP, true).await;
    until(&mut viewer, Some(CaptureFailed)).await;
    chrome.minimized.store(false, Ordering::Release);
    until(&mut viewer, None).await;

    // The covers are placed by the zoom, so there is no picture of a page whose zoom changed meanwhile.
    chrome.pinched.store(true, Ordering::Release);
    until(&mut viewer, Some(CaptureFailed)).await;
    chrome.pinched.store(false, Ordering::Release);
    until(&mut viewer, None).await;

    for hidden in [
        "checkout/pay",
        "oauth/authorize",
        "?client_id=a&response_type=b",
    ] {
        chrome.show(&format!("{SHOP}{hidden}"), false).await;
        until(&mut viewer, Some(Private)).await;
        chrome.show(SHOP, false).await;
        until(&mut viewer, None).await;
    }

    let taken = json!({"t": "human.yield", "tabId": 7, "reason": "take_over_button", "atMs": 1});
    chrome.tell(taken).await;
    until(&mut viewer, Some(Paused)).await;
    chrome.tell(json!({"t": "human.resume", "tabId": 7})).await;
    until(&mut viewer, None).await;

    // The end of the turn ends the view with the consent, and nothing goes to the browser for it any more.
    consent.0.store(false, Ordering::Release);
    router.notify_turn_ended(&thread).await;
    until(&mut viewer, Some(WindowGone)).await;
    let shots = || chrome.sent(|asked| asked["method"] == "Page.captureScreenshot");
    let before = shots();
    until(
        &mut watch("t-1", Some(tab.tab_id.as_str())),
        Some(WindowGone),
    )
    .await;
    assert_eq!(shots(), before);

    // Watching is no act and no look of the agent's, and never moves a tab or window to the front.
    let is_marked = |a: &Value| a["method"] == "Page.captureScreenshot" && a["effect"] == "read";
    assert_eq!(chrome.sent(is_marked), before);
    assert_eq!(chrome.sent(|a| a["method"] == "Page.bringToFront"), 0);
    assert_eq!(chrome.sent(|a| a["op"] == "claim_user_tab"), 1);
    assert!(router.choice_since(&thread, mark).is_none());
    serving.abort();
    broker.shutdown().await;
}

#[tokio::test]
async fn local_owner_continuous_preview_survives_turn_end_follows_active_tab_and_wipes_private() {
    use PreviewFrameNoPicture::{CaptureFailed, Private, WindowGone};
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("broker");
    let (stream, _, _) =
        connect_fake_extension(tmp.path(), "chrome", &"2".repeat(32), "Work", None).await;
    let (chrome, serving) = Chrome::serve(stream);

    let relay = Arc::new(TabRelay::new());
    relay.set_environment("env".into());
    let builtin = Arc::new(FallbackTabPort::new(relay, None));
    let engine = Arc::new(ChromeExtensionEngine::new(
        "mac",
        Some(broker.handle()),
        None,
    ));
    let external = vec![engine.clone() as _];
    let router = Arc::new(RoutingTabPort::new(
        builtin.clone(),
        external,
        EngineSelection::Default,
        "mac",
    ));
    // No active_run consent at all — local owner sidebar preview is decoupled from active_run.
    let consent = Arc::new(Consent(AtomicBool::new(false)));
    router.set_chrome_authorizer(consent);
    let hub = BrowserLiveFramesHub::from_tabs(builtin);
    hub.show_attached(router.clone(), engine);

    let thread = ThreadId::new("t-owner");
    // Unscoped local-owner subscription (tab_id: None) MUST NOT enable Follow-Active on the user's browser.
    let unscoped = hub.subscribe(BrowserPreviewWatch {
        thread_id: thread.clone(),
        tab_id: None,
        ask: BrowserViewerAsk::clamped(Some(200), Some(100)),
        local_owner: true,
    });
    drop(unscoped);
    assert_eq!(
        chrome.sent(|a| a["op"] == "preview.follow_active"),
        0,
        "unscoped tab_id: None must never enable Follow-Active"
    );

    let mut viewer = hub.subscribe(BrowserPreviewWatch {
        thread_id: thread.clone(),
        tab_id: Some(FOLLOW_ACTIVE_TAB_ID.to_owned()),
        ask: BrowserViewerAsk::clamped(Some(200), Some(100)),
        local_owner: true,
    });

    // 1. Streams live frames while idle (no active_run) and requests preview.follow_active(true).
    let first = until(&mut viewer, None).await;
    assert!(!first.is_empty());
    assert!(
        chrome.sent(|a| a["op"] == "preview.follow_active" && a["payload"]["enabled"] == true) >= 1
    );
    // Local-owner self-view skips the ~10-CDP collect_redaction double-pass.
    assert_eq!(
        chrome.sent(|a| a["scriptId"] == "collect_redaction"),
        0,
        "local-owner self-view should skip redundant DOM redaction pass"
    );

    // 2. Continuous preview across notify_turn_ended without emitting WindowGone.
    router.notify_turn_ended(&thread).await;
    let after_turn_end = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some((event, ..)) = viewer.next_stamped().await {
            match event {
                PreviewFrameEvent::Frame { data, .. } => return data,
                PreviewFrameEvent::Unavailable { reason } => {
                    assert_ne!(
                        reason, WindowGone,
                        "local-owner preview must survive notify_turn_ended"
                    );
                }
            }
        }
        panic!("stream ended");
    })
    .await
    .expect("frame after notify_turn_ended");
    assert!(!after_turn_end.is_empty());

    // 3. Follow-Active tab switches across >8 tabs (8..=17) never hit the 8-tab agent limit or emit WindowGone.
    for next_id in 8u64..=17 {
        chrome.activate_tab(next_id, DOCS, false).await;
    }
    let switched = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some((event, ..)) = viewer.next_stamped().await {
            match event {
                PreviewFrameEvent::Frame { .. } => {
                    if chrome.sent(|a| a["tabId"] == 17 && a["method"] == "Page.captureScreenshot")
                        > 0
                    {
                        return true;
                    }
                }
                PreviewFrameEvent::Unavailable { reason } => {
                    assert_ne!(
                        reason, WindowGone,
                        "follow-active tab switch must not emit WindowGone"
                    );
                }
            }
        }
        false
    })
    .await
    .expect("switched past 8-tab limit to tab 17");
    assert!(switched);

    // 4. Single transient unpainted_tab skip does NOT emit CaptureFailed.
    chrome.fail_next_unpainted.store(true, Ordering::Release);
    let recovered = tokio::time::timeout(Duration::from_secs(5), async {
        let mut saw_frame_after_skip = false;
        while let Some((event, ..)) = viewer.next_stamped().await {
            match event {
                PreviewFrameEvent::Frame { .. } => {
                    if !chrome.fail_next_unpainted.load(Ordering::Acquire) {
                        saw_frame_after_skip = true;
                        break;
                    }
                }
                PreviewFrameEvent::Unavailable { reason } => {
                    assert_ne!(
                        reason, CaptureFailed,
                        "single transient unpainted_tab skip must not emit CaptureFailed"
                    );
                }
            }
        }
        saw_frame_after_skip
    })
    .await
    .expect("recovered from transient unpainted_tab skip");
    assert!(recovered);

    // 5. Navigating active tab to a sensitive payment URL immediately wipes with Private.
    chrome
        .show_tab(17, "https://docs.test/checkout/pay", false)
        .await;
    until(&mut viewer, Some(Private)).await;

    // 6. Dropping the last viewer stops follow-active preview on the extension.
    drop(viewer);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let notified = chrome.asked_notify.notified();
            if chrome
                .sent(|a| a["op"] == "preview.follow_active" && a["payload"]["enabled"] == false)
                > 0
            {
                break;
            }
            notified.await;
        }
    })
    .await
    .expect("preview.follow_active(false) sent when last viewer closed");

    serving.abort();
    broker.shutdown().await;
}
