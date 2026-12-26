use super::*;
use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenRelayValue};
use serde_json::json;
use std::sync::atomic::AtomicUsize;

type OutcomeHandler = Box<dyn Fn(&ScreenTabRequest) -> TabSend + Send + Sync>;

struct FakeBrowserPort {
    enabled: AtomicBool,
    tab: Mutex<Option<ScreenTabRef>>,
    outcome: Mutex<OutcomeHandler>,
    calls: AtomicUsize,
    owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
}

impl FakeBrowserPort {
    fn new(
        tab: Option<ScreenTabRef>,
        handler: impl Fn(&ScreenTabRequest) -> TabSend + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(true),
            tab: Mutex::new(tab),
            outcome: Mutex::new(Box::new(handler)),
            calls: AtomicUsize::new(0),
            owners_tx: tokio::sync::broadcast::channel(32).0,
        })
    }
}

#[async_trait]
impl BrowserLiveFramePort for FakeBrowserPort {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(
        &self,
        _thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Option<ScreenTabRef> {
        let guard = self.tab.lock().unwrap();
        let current = guard.as_ref()?;
        if let Some(wanted) = tab_id
            && current.tab_id.as_str() != wanted
        {
            return None;
        }
        Some(current.clone())
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, tab_id: &str) {
        let mut guard = self.tab.lock().unwrap();
        if guard.as_ref().is_some_and(|t| t.tab_id.as_str() == tab_id) {
            *guard = None;
        }
    }

    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        self.calls.fetch_add(1, Ordering::AcqRel);
        let handler = self.outcome.lock().unwrap();
        handler(&request)
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(self.owners_tx.subscribe())
    }
}

fn sample_tab() -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new("goat2-local:t-1"),
        tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
        generation: 1,
    }
}

fn valid_jpeg_b64() -> String {
    base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9])
}

#[tokio::test]
async fn delivers_redacted_jpeg_frame_and_stops_when_viewer_drops() {
    let jpeg_b64 = valid_jpeg_b64();
    let expected_b64 = jpeg_b64.clone();
    let port = FakeBrowserPort::new(Some(sample_tab()), move |req| {
        assert!(matches!(
            req,
            ScreenTabRequest::LiveFrame {
                max_width: Some(720),
                allow_human_owner: Some(false),
                ..
            }
        ));
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg",
                "base64": jpeg_b64,
                "width": 720,
                "height": 450,
                "capturedAt": 12345
            })),
            receipt: None,
            truncated: false,
        })
    });
    let hub = BrowserLiveFramesHub::new(port.clone());
    let mut rx = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-1"),
        tab_id: None,
        ask: BrowserViewerAsk::clamped(Some(720), Some(100)),
    });

    let (event, _gen, carry_private) =
        tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
            .await
            .expect("frame timeout")
            .expect("stream ended");
    assert!(!carry_private);
    match event {
        PreviewFrameEvent::Frame {
            seq,
            mime,
            width,
            height,
            data,
            captured_at,
            age_ms,
            ..
        } => {
            assert_eq!(seq, 1);
            assert_eq!(mime, PreviewFrameMime::ImageJpeg);
            assert_eq!(width, 720);
            assert_eq!(height, 450);
            assert_eq!(data, expected_b64);
            assert_eq!(captured_at, Some(12345));
            assert!(age_ms.is_some());
        }
        other => panic!("expected frame, got {other:?}"),
    }

    drop(rx);
    tokio::time::sleep(Duration::from_millis(40)).await;
    let calls_after_drop = port.calls.load(Ordering::Acquire);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        port.calls.load(Ordering::Acquire),
        calls_after_drop,
        "zero viewers must stop all frame captures"
    );
}

#[tokio::test]
async fn redaction_refused_bumps_generation_and_emits_sticky_private() {
    let port = FakeBrowserPort::new(Some(sample_tab()), |_| {
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::RedactionRefused,
            receipt: None,
            diagnostic: None,
        })
    });
    let hub = BrowserLiveFramesHub::new(port);
    let gen0 = hub.state_signal().generation();
    let mut rx = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-1"),
        tab_id: Some("tab-1".into()),
        ask: BrowserViewerAsk::clamped(None, Some(100)),
    });

    let (event, gen1, carry_private) =
        tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
            .await
            .expect("timeout")
            .expect("ended");
    assert_eq!(
        event,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Private
        }
    );
    assert!(carry_private);
    assert!(gen1 > gen0);
}

#[tokio::test]
async fn user_in_control_pauses_until_human_takeover_lease_enabled() {
    let jpeg_b64 = valid_jpeg_b64();
    let port = FakeBrowserPort::new(Some(sample_tab()), move |req| match req {
        ScreenTabRequest::LiveFrame {
            allow_human_owner: Some(true),
            ..
        } => TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg",
                "base64": jpeg_b64,
                "width": 640,
                "height": 400,
                "capturedAt": 99
            })),
            receipt: None,
            truncated: false,
        }),
        _ => TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::UserInControl,
            receipt: None,
            diagnostic: None,
        }),
    });
    let hub = BrowserLiveFramesHub::new(port);
    let mut rx = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-1"),
        tab_id: Some("tab-1".into()),
        ask: BrowserViewerAsk::clamped(Some(640), Some(100)),
    });

    let (ev1, _, _) = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
        .await
        .expect("timeout")
        .expect("ended");
    assert_eq!(
        ev1,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Paused
        }
    );

    hub.set_human_takeover(&ThreadId::new("t-1"), Some("tab-1"), true);
    let (ev2, _, _) = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
        .await
        .expect("timeout")
        .expect("ended");
    assert!(matches!(ev2, PreviewFrameEvent::Frame { width: 640, .. }));
}

#[tokio::test]
async fn rejects_oversized_non_jpeg_and_out_of_bounds_dimensions_fail_closed() {
    let mut huge = vec![0xAAu8; limits::PREVIEW_FRAME_MAX_BYTES + 1];
    huge[0] = 0xFF;
    huge[1] = 0xD8;
    let huge_b64 = base64::engine::general_purpose::STANDARD.encode(&huge);
    assert!(
        validate_live_frame_value(
            &json!({
                "mimeType": "image/jpeg",
                "base64": huge_b64,
                "width": 720,
                "height": 450,
                "capturedAt": 1
            }),
            1,
            0,
            960,
        )
        .is_none()
    );

    let png_b64 = base64::engine::general_purpose::STANDARD.encode([0x89, 0x50, 0x4E, 0x47]);
    assert!(
        validate_live_frame_value(
            &json!({
                "mimeType": "image/jpeg",
                "base64": png_b64,
                "width": 720,
                "height": 450,
                "capturedAt": 1
            }),
            1,
            0,
            960,
        )
        .is_none()
    );

    assert!(
        validate_live_frame_value(
            &json!({
                "mimeType": "image/jpeg",
                "base64": valid_jpeg_b64(),
                "width": limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH + 1,
                "height": 450,
                "capturedAt": 1
            }),
            1,
            0,
            960,
        )
        .is_none()
    );

    // Width exceeding the subscribed target max_width fails closed.
    assert!(
        validate_live_frame_value(
            &json!({
                "mimeType": "image/jpeg",
                "base64": valid_jpeg_b64(),
                "width": 720,
                "height": 450,
                "capturedAt": 1
            }),
            1,
            0,
            480,
        )
        .is_none()
    );

    // capturedAt above MAX_SAFE_WIRE_INTEGER fails closed so safe_u64_nonnull never drops it.
    assert!(
        validate_live_frame_value(
            &json!({
                "mimeType": "image/jpeg",
                "base64": valid_jpeg_b64(),
                "width": 480,
                "height": 300,
                "capturedAt": limits::MAX_SAFE_WIRE_INTEGER + 1
            }),
            1,
            0,
            480,
        )
        .is_none()
    );
}

#[tokio::test]
async fn desktop_tab_close_owner_event_bumps_generation_and_emits_window_gone() {
    let port = FakeBrowserPort::new(Some(sample_tab()), |_| {
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::CaptureTimeout,
            receipt: None,
            diagnostic: None,
        })
    });
    let hub = BrowserLiveFramesHub::new(port.clone());
    let mut rx = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-1"),
        tab_id: Some("tab-1".into()),
        ask: BrowserViewerAsk::clamped(None, Some(5_000)),
    });
    // Consume initial CaptureFailed.
    let _ = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
        .await
        .expect("timeout");
    let gen_before = hub.state_signal().generation();

    let _ = port.owners_tx.send(TabOwner::for_test(
        sample_tab(),
        BrowserTabOwner::Indeterminate,
        2,
        true,
    ));

    let (ev, gen_after, _) = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
        .await
        .expect("timeout")
        .expect("ended");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::WindowGone
        }
    );
    assert!(gen_after > gen_before);
}

struct BlockingBrowserPort {
    tab: Mutex<Option<ScreenTabRef>>,
    capture_started: Notify,
    release_capture: Notify,
    owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
}

#[async_trait]
impl BrowserLiveFramePort for BlockingBrowserPort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(
        &self,
        _thread_id: &ThreadId,
        _tab_id: Option<&str>,
    ) -> Option<ScreenTabRef> {
        self.tab.lock().unwrap().clone()
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {
        *self.tab.lock().unwrap() = None;
    }

    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        _request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        self.capture_started.notify_waiters();
        self.release_capture.notified().await;
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg",
                "base64": valid_jpeg_b64(),
                "width": 640,
                "height": 400,
                "capturedAt": 1_700_000_000_000u64
            })),
            receipt: None,
            truncated: false,
        })
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(self.owners_tx.subscribe())
    }
}

#[tokio::test]
async fn mid_flight_desktop_owner_events_fence_immediately_and_discard_late_jpeg() {
    for (case_name, owner_kind, closed, expected_reason) in [
        (
            "local_person_takeover",
            BrowserTabOwner::Person,
            false,
            PreviewFrameNoPicture::Paused,
        ),
        (
            "tab_closed",
            BrowserTabOwner::Indeterminate,
            true,
            PreviewFrameNoPicture::WindowGone,
        ),
        (
            "indeterminate_fail_closed",
            BrowserTabOwner::Indeterminate,
            false,
            PreviewFrameNoPicture::Paused,
        ),
    ] {
        let (owners_tx, _) = tokio::sync::broadcast::channel(16);
        let port = Arc::new(BlockingBrowserPort {
            tab: Mutex::new(Some(sample_tab())),
            capture_started: Notify::new(),
            release_capture: Notify::new(),
            owners_tx,
        });
        let hub = BrowserLiveFramesHub::new(port.clone());
        let started = port.capture_started.notified();
        tokio::pin!(started);
        let mut rx = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-1"),
            tab_id: Some("tab-1".into()),
            ask: BrowserViewerAsk::clamped(Some(640), Some(5_000)),
        });

        // Wait until send_live_frame is actively blocked mid-flight.
        tokio::time::timeout(Duration::from_secs(2), started)
            .await
            .expect("capture did not enter mid-flight");
        let gen_before = hub.state_signal().generation();

        // Send desktop owner transition WHILE capture is blocked mid-flight.
        let _ = port
            .owners_tx
            .send(TabOwner::for_test(sample_tab(), owner_kind, 1, closed));

        // Unavailable event MUST arrive immediately while send_live_frame is STILL blocked,
        // and state_signal().generation() MUST have advanced immediately.
        let (ev, gen_after, _) = tokio::time::timeout(Duration::from_secs(1), rx.next_stamped())
            .await
            .expect("expected immediate fence delivery while capture blocked")
            .expect("stream ended");
        assert_eq!(
            ev,
            PreviewFrameEvent::Unavailable {
                reason: expected_reason
            },
            "{case_name}"
        );
        assert!(
            gen_after > gen_before,
            "{case_name}: generation must advance immediately"
        );

        // Now release the blocked capture with a valid JPEG: the late JPEG MUST be discarded!
        port.release_capture.notify_waiters();
        let late = tokio::time::timeout(Duration::from_millis(200), rx.next_stamped()).await;
        assert!(
            late.is_err(),
            "{case_name}: late JPEG from pre-fence capture must be discarded, got {late:?}"
        );
    }
}

struct TwoTabHeadOfLinePort {
    slow_started: Notify,
    release_slow: Notify,
}

#[async_trait]
impl BrowserLiveFramePort for TwoTabHeadOfLinePort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("goat2-local:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("goat2-local:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
            generation: 1,
        })
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}

    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        _request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        if thread_id.as_str() == "t-slow" {
            self.slow_started.notify_waiters();
            self.release_slow.notified().await;
        }
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({
                "mimeType": "image/jpeg",
                "base64": valid_jpeg_b64(),
                "width": 640,
                "height": 400,
                "capturedAt": 1_700_000_000_000u64
            })),
            receipt: None,
            truncated: false,
        })
    }
}

#[tokio::test]
async fn slow_tab_does_not_head_of_line_block_healthy_tab() {
    let port = Arc::new(TwoTabHeadOfLinePort {
        slow_started: Notify::new(),
        release_slow: Notify::new(),
    });
    let hub = BrowserLiveFramesHub::new(port.clone());
    let slow_started = port.slow_started.notified();
    tokio::pin!(slow_started);

    let _rx_slow = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-slow"),
        tab_id: Some("tab-slow".into()),
        ask: BrowserViewerAsk::clamped(Some(640), Some(100)),
    });
    tokio::time::timeout(Duration::from_secs(2), slow_started)
        .await
        .expect("slow tab capture started");

    // Subscribe a second healthy tab while t-slow is still stalled mid-capture.
    let mut rx_fast = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-fast"),
        tab_id: Some("tab-fast".into()),
        ask: BrowserViewerAsk::clamped(Some(640), Some(100)),
    });
    let (ev, _, _) = tokio::time::timeout(Duration::from_secs(1), rx_fast.next_stamped())
        .await
        .expect("healthy tab must not be blocked by slow tab")
        .expect("ended");
    assert!(matches!(ev, PreviewFrameEvent::Frame { width: 640, .. }));
    port.release_slow.notify_waiters();
}
