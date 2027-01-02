use super::*;
use crate::direct_cdp::ops_live::cast::{CastImage, CastPicture};
use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenRelayValue};
use serde_json::json;
use std::sync::atomic::AtomicUsize;

type OutcomeHandler = Box<dyn Fn(&ScreenTabRequest) -> TabSend + Send + Sync>;

/// One tab for every thread. A capture for the thread `t-slow` waits for `release`.
pub(super) struct FakeBrowserPort {
    enabled: AtomicBool,
    tab: Mutex<Option<ScreenTabRef>>,
    outcome: Mutex<OutcomeHandler>,
    calls: AtomicUsize,
    owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
    slow_started: Notify,
    release: Notify,
    cast: Mutex<Option<CastFeed>>,
}

impl FakeBrowserPort {
    pub(super) fn new(
        tab: Option<ScreenTabRef>,
        handler: impl Fn(&ScreenTabRequest) -> TabSend + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(true),
            tab: Mutex::new(tab),
            outcome: Mutex::new(Box::new(handler)),
            calls: AtomicUsize::new(0),
            owners_tx: tokio::sync::broadcast::channel(32).0,
            slow_started: Notify::new(),
            release: Notify::new(),
            cast: Mutex::new(None),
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

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        let current = self.tab.lock().unwrap().clone()?;
        let is_wanted = tab_id.is_none_or(|wanted| current.tab_id.as_str() == wanted);
        is_wanted.then(|| ScreenTabRef {
            thread_id: ThreadId::new(format!("goat2-local:{}", thread_id.as_str())),
            ..current
        })
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, tab_id: &str) {
        let mut guard = self.tab.lock().unwrap();
        if guard.as_ref().is_some_and(|t| t.tab_id.as_str() == tab_id) {
            *guard = None;
        }
    }

    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        self.calls.fetch_add(1, Ordering::AcqRel);
        if thread_id.as_str() == "t-slow" {
            self.slow_started.notify_waiters();
            self.release.notified().await;
        }
        let handler = self.outcome.lock().unwrap();
        handler(&request)
    }

    async fn live_cast(&self, _: &ThreadId, _: &ScreenTabRef, _: u32) -> Option<CastFeed> {
        self.cast.lock().unwrap().take()
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(self.owners_tx.subscribe())
    }
}

pub(super) fn sample_tab() -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new("goat2-local:t-1"),
        tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
        generation: 1,
    }
}

pub(super) fn valid_jpeg_b64() -> String {
    base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9])
}

/// A backend's answer with this JPEG.
pub(super) fn frame(base64: String, width: u32, height: u32) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: None,
        value: ScreenRelayValue::new(json!({
            "mimeType": "image/jpeg", "base64": base64, "width": width, "height": height,
            "viewportWidth": 960, "viewportHeight": 600, "capturedAt": 12345,
        })),
        receipt: None,
        truncated: false,
    })
}

fn refused(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
        diagnostic: None,
    })
}

fn unavailable(reason: PreviewFrameNoPicture) -> PreviewFrameEvent {
    PreviewFrameEvent::Unavailable { reason }
}

pub(super) fn watch(thread: &str, ask: BrowserViewerAsk) -> BrowserPreviewWatch {
    BrowserPreviewWatch {
        thread_id: ThreadId::new(thread),
        tab_id: Some("tab-1".into()),
        ask,
        local_owner: false,
    }
}

fn is_jpeg(event: &PreviewFrameEvent) -> bool {
    let jpeg = PreviewFrameMime::ImageJpeg;
    matches!(event, PreviewFrameEvent::Frame { mime, .. } if *mime == jpeg)
}

type Shown = tokio::sync::watch::Sender<Option<Arc<CastPicture>>>;

/// A tab with a cast, the looks its viewers ask for, where its pictures come from, and what a feed holds while its
/// line keeps up.
fn cast_port() -> (
    Arc<FakeBrowserPort>,
    tokio::sync::mpsc::UnboundedReceiver<u64>,
    Shown,
    Arc<()>,
) {
    let port = FakeBrowserPort::new(Some(sample_tab()), |_| frame(valid_jpeg_b64(), 640, 400));
    let (asks, asked) = tokio::sync::mpsc::unbounded_channel();
    let (shown, pictures) = tokio::sync::watch::channel(None);
    let line = Arc::new(());
    *port.cast.lock().unwrap() = Some(CastFeed {
        asks,
        looks: Arc::default(),
        pictures,
        keeps_up: Some(line.clone()),
        line: Arc::downgrade(&line),
    });
    (port, asked, shown, line)
}

fn cast_ask(max_width: u32) -> BrowserViewerAsk {
    let max_fps = Some(60);
    let cap = PreviewFrameCap {
        max_fps,
        ..PreviewFrameCap::default()
    };
    BrowserViewerAsk::negotiated(Some(max_width), None, Some(cap))
}

pub(super) async fn next(rx: &mut BrowserLiveFramesRx) -> (PreviewFrameEvent, u64, bool) {
    let next = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped());
    next.await.expect("timeout").expect("ended")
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
        frame(jpeg_b64.clone(), 720, 450)
    });
    let hub = BrowserLiveFramesHub::new(port.clone());
    let mut rx = hub.subscribe(BrowserPreviewWatch {
        thread_id: ThreadId::new("t-1"),
        tab_id: None,
        ask: BrowserViewerAsk::clamped(Some(720), Some(100)),
        local_owner: false,
    });

    let (event, _gen, carry_private) = next(&mut rx).await;
    assert!(!carry_private);
    let PreviewFrameEvent::Frame {
        seq: 1,
        data,
        captured_at,
        age_ms,
        width,
        height,
        ..
    } = &event
    else {
        panic!("expected the first frame, got {event:?}");
    };
    assert!(is_jpeg(&event) && *data == expected_b64 && age_ms.is_some());
    assert_eq!((*width, *height, *captured_at), (720, 450, Some(12345)));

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
        refused(ScreenTabRefusalReason::RedactionRefused)
    });
    let hub = BrowserLiveFramesHub::new(port);
    let gen0 = hub.state_signal().generation();
    let mut rx = hub.subscribe(watch("t-1", BrowserViewerAsk::clamped(None, Some(100))));

    let (event, gen1, carry_private) = next(&mut rx).await;
    assert_eq!(event, unavailable(PreviewFrameNoPicture::Private));
    assert!(carry_private);
    assert!(gen1 > gen0);
    // The same refusal again wipes again, and leaves the gate of every other view alone.
    assert_eq!(next(&mut rx).await, (event, gen1, true));
}

#[tokio::test]
async fn user_in_control_pauses_until_human_takeover_lease_enabled() {
    let port = FakeBrowserPort::new(Some(sample_tab()), |req| match req {
        ScreenTabRequest::LiveFrame {
            allow_human_owner: Some(true),
            ..
        } => frame(valid_jpeg_b64(), 640, 400),
        _ => refused(ScreenTabRefusalReason::UserInControl),
    });
    let hub = BrowserLiveFramesHub::new(port);
    let ask = BrowserViewerAsk::clamped(Some(640), Some(100));
    let mut rx = hub.subscribe(watch("t-1", ask));

    let (ev1, _, _) = next(&mut rx).await;
    assert_eq!(ev1, unavailable(PreviewFrameNoPicture::Paused));

    hub.set_human_takeover(&ThreadId::new("t-1"), Some("tab-1"), true);
    let (ev2, _, _) = next(&mut rx).await;
    assert!(matches!(ev2, PreviewFrameEvent::Frame { width: 640, .. }));
}

#[test]
fn a_live_frame_outside_the_limits_of_its_viewer_is_refused() {
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let jpeg = |len: usize| encode(&[&[0xFF, 0xD8], &vec![0xAA; len - 2][..]].concat());
    let value = |data: String, width: u32, captured_at: u64| {
        json!({
            "mimeType": "image/jpeg", "base64": data, "width": width, "height": 450,
            "capturedAt": captured_at,
        })
    };
    let (widest, latest) = (HD_BROWSER_MAX_WIDTH, limits::MAX_SAFE_WIRE_INTEGER);
    let polled = limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH;
    let most = limits::PREVIEW_FRAME_MAX_BYTES;
    for (data, width, captured_at, max_width, is_shown) in [
        (jpeg(most), 720, 1, 960, true),
        (jpeg(most + 1), 720, 1, 960, false),
        (encode(&[0x89, 0x50, 0x4E, 0x47]), 720, 1, 960, false),
        (valid_jpeg_b64(), 720, 1, 480, false),
        (valid_jpeg_b64(), widest, 1, widest, true),
        (valid_jpeg_b64(), polled, 1, polled, true),
        (valid_jpeg_b64(), polled + 1, 1, polled, false),
        (valid_jpeg_b64(), widest + 1, 1, widest + 100, false),
        (valid_jpeg_b64(), 480, latest, 480, true),
        (valid_jpeg_b64(), 480, latest + 1, 480, false),
    ] {
        let value = value(data, width, captured_at);
        let shown = worker::validate_live_frame_value_with_len(&value, 1, 0, max_width);
        let has_width =
            matches!(shown, Some((PreviewFrameEvent::Frame { width: w, .. }, _)) if w == width);
        assert_eq!(has_width, is_shown, "{width}, {captured_at}, {max_width}");
        assert_eq!(shown.is_some(), is_shown);
    }
}

#[tokio::test]
async fn desktop_tab_close_owner_event_bumps_generation_and_emits_window_gone() {
    let port = FakeBrowserPort::new(Some(sample_tab()), |_| {
        refused(ScreenTabRefusalReason::CaptureTimeout)
    });
    let hub = BrowserLiveFramesHub::new(port.clone());
    let mut rx = hub.subscribe(watch("t-1", BrowserViewerAsk::clamped(None, Some(5_000))));
    // Consume initial CaptureFailed.
    next(&mut rx).await;
    let gen_before = hub.state_signal().generation();

    let _ = port.owners_tx.send(TabOwner::for_test(
        sample_tab(),
        BrowserTabOwner::Indeterminate,
        2,
        true,
    ));

    let (ev, gen_after, _) = next(&mut rx).await;
    assert_eq!(ev, unavailable(PreviewFrameNoPicture::WindowGone));
    assert!(gen_after > gen_before);
}

#[tokio::test]
async fn mid_flight_desktop_owner_events_fence_immediately_and_discard_late_jpeg() {
    use BrowserTabOwner::{Indeterminate, Person};
    use PreviewFrameNoPicture::{Paused, WindowGone};
    for (case_name, owner_kind, closed, expected_reason) in [
        ("local_person_takeover", Person, false, Paused),
        ("tab_closed", Indeterminate, true, WindowGone),
        ("indeterminate_fail_closed", Indeterminate, false, Paused),
    ] {
        let port = FakeBrowserPort::new(Some(sample_tab()), |_| frame(valid_jpeg_b64(), 640, 400));
        let hub = BrowserLiveFramesHub::new(port.clone());
        let started = port.slow_started.notified();
        tokio::pin!(started);
        let ask = BrowserViewerAsk::clamped(Some(640), Some(5_000));
        let mut rx = hub.subscribe(watch("t-slow", ask));

        // Wait until send_live_frame is actively blocked mid-flight.
        tokio::time::timeout(Duration::from_secs(2), started)
            .await
            .expect("capture did not enter mid-flight");
        let gen_before = hub.state_signal().generation();

        // Send desktop owner transition WHILE capture is blocked mid-flight.
        let slow = ScreenTabRef {
            thread_id: ThreadId::new("goat2-local:t-slow"),
            ..sample_tab()
        };
        let _ = port
            .owners_tx
            .send(TabOwner::for_test(slow, owner_kind, 1, closed));

        // Unavailable event MUST arrive immediately while send_live_frame is STILL blocked,
        // and state_signal().generation() MUST have advanced immediately.
        let (ev, gen_after, _) = next(&mut rx).await;
        assert_eq!(ev, unavailable(expected_reason), "{case_name}");
        assert!(
            gen_after > gen_before,
            "{case_name}: generation must advance immediately"
        );

        // Now release the blocked capture with a valid JPEG: the late JPEG MUST be discarded!
        port.release.notify_waiters();
        let late = tokio::time::timeout(Duration::from_millis(200), rx.next_stamped()).await;
        assert!(
            late.is_err(),
            "{case_name}: late JPEG from pre-fence capture must be discarded, got {late:?}"
        );
    }
}

#[tokio::test]
async fn slow_tab_does_not_head_of_line_block_healthy_tab() {
    let port = FakeBrowserPort::new(Some(sample_tab()), |_| frame(valid_jpeg_b64(), 640, 400));
    let hub = BrowserLiveFramesHub::new(port.clone());
    let slow_started = port.slow_started.notified();
    tokio::pin!(slow_started);
    let ask = BrowserViewerAsk::clamped(Some(640), Some(100));
    let _rx_slow = hub.subscribe(watch("t-slow", ask));
    tokio::time::timeout(Duration::from_secs(2), slow_started)
        .await
        .expect("slow tab capture started");

    // Subscribe a second healthy tab while t-slow is still stalled mid-capture.
    let mut rx_fast = hub.subscribe(watch("t-fast", ask));
    let (ev, _, _) = next(&mut rx_fast).await;
    assert!(matches!(ev, PreviewFrameEvent::Frame { width: 640, .. }));
}

#[tokio::test]
async fn a_cast_passes_a_gate_only_with_pictures_drawn_after_it_and_a_held_tab_is_polled() {
    let (port, mut asks, shown, line) = cast_port();
    let show = |id: u64, look: u64, held: bool| {
        shown.send_replace(Some(Arc::new(CastPicture {
            id,
            look,
            held,
            image: CastImage {
                mime: PreviewFrameMime::ImageWebp,
                base64: id.to_string(),
                width: 1440,
                height: 900,
            },
            viewport: (1440, 900),
            captured_at: 1,
        })));
    };
    let is_picture = |event: &PreviewFrameEvent, id: u64| matches!(event, PreviewFrameEvent::Frame { data, mime: PreviewFrameMime::ImageWebp, .. } if *data == id.to_string());
    let ask = cast_ask(960);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let mut rx = hub.subscribe(watch("t-1", ask));
    let first = asks.recv().await.unwrap();
    show(1, first, false);
    assert!(is_picture(&next(&mut rx).await.0, 1));

    hub.notify_state_change();
    let second = asks.recv().await.unwrap();
    show(2, first, false);
    let late = tokio::time::timeout(Duration::from_millis(100), rx.next_stamped()).await;
    assert!(late.is_err(), "drawn before the gate moved: {late:?}");
    show(3, second, false);
    let (event, gate, _) = next(&mut rx).await;
    assert!(is_picture(&event, 3) && gate == hub.state_signal().generation());
    // Somebody who joins a page at rest has its picture at once.
    let mut joined = hub.subscribe(watch("t-1", ask));
    assert!(is_picture(&next(&mut joined).await.0, 3));
    // One slow line of two changes nothing for the other.
    let slow = |rx: &BrowserLiveFramesRx| {
        (0..6).for_each(|n| rx.picture_offered(n % 2 == 0));
    };
    slow(&rx);
    // The answer of a poll that was still under way does not stay over the cast.
    let failed = PreviewFrameNoPicture::CaptureFailed;
    hub.deliver_unavailable(&[rx.viewer_id], failed, false, Instant::now());
    assert_eq!(next(&mut rx).await.0, unavailable(failed));
    assert!(is_picture(&next(&mut rx).await.0, 3));
    assert_eq!(Arc::strong_count(&line), 2);
    slow(&joined);
    let lowered = async {
        while Arc::strong_count(&line) > 1 {
            tokio::task::yield_now().await;
        }
    };
    let lowered = tokio::time::timeout(Duration::from_secs(5), lowered).await;
    lowered.expect("no line keeps up");

    // Drawn while the person was giving the tab back: the page is looked at once more, and nobody polls.
    show(4, second, true);
    let third = tokio::time::timeout(Duration::from_secs(5), asks.recv());
    let third = third.await.expect("looked at again").unwrap();
    show(5, third, false);
    assert!(is_picture(&next(&mut rx).await.0, 5));
    assert_eq!(port.calls.load(Ordering::Acquire), 0, "nobody polled");

    // A viewer of another width is never shown this one's pictures.
    let mut other = hub.subscribe(watch("t-1", cast_ask(640)));
    assert!(is_jpeg(&next(&mut other).await.0));
    drop(other);

    // A person took the tab without a lease here: polling says so, as for any viewer.
    *port.outcome.lock().unwrap() = Box::new(|_| refused(ScreenTabRefusalReason::UserInControl));
    show(6, third, true);
    let paused = unavailable(PreviewFrameNoPicture::Paused);
    assert_eq!(next(&mut rx).await.0, paused);
}

#[tokio::test(start_paused = true)]
async fn a_cast_without_a_picture_is_polled_though_the_gate_keeps_moving() {
    let (port, _asked, _shown, _line) = cast_port();
    let hub = BrowserLiveFramesHub::new(port.clone());
    let mut rx = hub.subscribe(watch("t-1", cast_ask(960)));
    for _ in 0..20 {
        hub.notify_state_change();
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    assert!(port.calls.load(Ordering::Acquire) > 0, "never polled again");
    assert!(is_jpeg(&next(&mut rx).await.0));
}

#[test]
fn a_line_is_crowded_after_three_late_pictures_in_a_row_and_clear_after_twelve_in_time() {
    let mut line = Line::default();
    for (offers, times, is_crowded) in [
        // A stall replaces many and counts once.
        (&[true][..], 9, false),
        (&[false], 2, false),
        // Half of the pictures give way.
        (&[true, false], 2, false),
        (&[true, false], 1, true),
        (&[false], 11, true),
        (&[true, false], 1, true),
        (&[false], 11, true),
        (&[false], 1, false),
    ] {
        for replaced in offers.repeat(times) {
            line.offered(replaced);
        }
        assert_eq!(line.is_crowded, is_crowded, "{times} times {offers:?}");
    }
}
