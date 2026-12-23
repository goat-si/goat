use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

use super::driver_source::{RawCaptureOutcome, classify_driver_reply};
use super::fake_source::FAKE_JPEG_A;
use super::*;
use crate::cua::driver::EnvelopeReply;
use serde_json::json;

fn valid_jpeg_b64() -> String {
    base64::engine::general_purpose::STANDARD.encode(FAKE_JPEG_A)
}

fn sample_target() -> LiveTargetInfo {
    LiveTargetInfo {
        thread_id: ThreadId::new("t1"),
        pid: 500,
        window_id: 77,
        app_id: "com.apple.Notes".into(),
        bundle_id: Some("com.apple.Notes".into()),
        app_name: Some("Notes".into()),
        window_title: Some("Draft".into()),
        updated_at_ms: 1000,
    }
}

pub(super) fn open_snapshot() -> LiveControlSnapshot {
    LiveControlSnapshot {
        enabled: true,
        frames_supported: true,
        emergency_stopped: false,
        session_locked: false,
        paused: false,
        secure_input_active: false,
        private_mode_enabled: true,
        approved_apps: Some(vec!["com.apple.Notes".into()]),
        target: Some(sample_target()),
        run_active: true,
    }
}

pub(super) fn sample_watch(max_width: Option<u32>, interval_ms: Option<u32>) -> PreviewFrameWatch {
    PreviewFrameWatch {
        thread_id: ThreadId::new("t1"),
        bundle_id: Some("com.apple.Notes".into()),
        target: Some("Notes".into()),
        ask: ViewerAsk::clamped(max_width, interval_ms),
    }
}

#[test]
fn frame_gate_keeps_owner_view_open_during_secure_input_and_private_browsing() {
    let mask = DisplayMaskPolicy::default_security(true);
    let base = open_snapshot();
    assert!(matches!(
        frame_gate(&base, &mask),
        FrameGate::Open {
            pid: 500,
            window_id: 77,
            ..
        }
    ));

    let mut stopped = base.clone();
    stopped.run_active = false;
    assert_eq!(
        frame_gate(&stopped, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::Stopped)
    );

    let mut paused = base.clone();
    paused.emergency_stopped = true;
    assert_eq!(
        frame_gate(&paused, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::Paused)
    );

    let mut locked = base.clone();
    locked.session_locked = true;
    assert_eq!(
        frame_gate(&locked, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::Paused)
    );

    let mut disabled = base.clone();
    disabled.enabled = false;
    assert_eq!(
        frame_gate(&disabled, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::Stopped)
    );

    let mut secure = base.clone();
    secure.secure_input_active = true;
    assert!(matches!(frame_gate(&secure, &mask), FrameGate::Open { .. }));

    let mut incognito = base.clone();
    incognito.target.as_mut().unwrap().window_title = Some("Safari - Private Browsing".into());
    assert!(matches!(
        frame_gate(&incognito, &mask),
        FrameGate::Open { .. }
    ));

    let mut protected = base.clone();
    protected.target.as_mut().unwrap().bundle_id = Some("com.1password.1password".into());
    assert_eq!(
        frame_gate(&protected, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved)
    );
    protected.approved_apps = Some(vec!["com.1password.1password".into()]);
    assert!(matches!(
        frame_gate(&protected, &mask),
        FrameGate::Open { .. }
    ));

    let mut unapproved = base.clone();
    unapproved.approved_apps = Some(vec!["com.apple.Calculator".into()]);
    assert_eq!(
        frame_gate(&unapproved, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved)
    );

    let mut unknown = base.clone();
    unknown.target = None;
    assert_eq!(
        frame_gate(&unknown, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::WindowUnknown)
    );
}

#[test]
fn plan_frames_coalesces_viewers_and_clamps_limits() {
    let mut gates = BTreeMap::new();
    gates.insert(
        "k1".into(),
        FrameGate::Open {
            pid: 10,
            window_id: 20,
            bundle_id: Some("com.apple.Notes".into()),
            window_title: None,
            apps: Some(vec!["com.apple.Notes".into()]),
        },
    );
    gates.insert(
        "k2".into(),
        FrameGate::Closed(PreviewFrameNoPicture::Paused),
    );

    let mut asks = BTreeMap::new();
    asks.insert(
        "k1".into(),
        vec![
            ViewerAsk {
                max_width: 240,
                interval_ms: 1000,
            },
            ViewerAsk {
                max_width: 900,
                interval_ms: 100,
            },
        ],
    );
    asks.insert(
        "k2".into(),
        vec![ViewerAsk {
            max_width: 320,
            interval_ms: 500,
        }],
    );

    let plan = plan_frames(&gates, &asks);
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].key, "k1");
    assert_eq!(plan[0].max_width, 480);
    assert_eq!(plan[0].interval_ms, 500);
}

#[test]
fn admit_frame_rejects_stale_id_changed_gate_invalid_jpeg_and_oversized_payload() {
    let target = CaptureTarget {
        key: "k1".into(),
        pid: 500,
        window_id: 77,
        apps: Some(vec!["com.apple.Notes".into()]),
        max_width: 480,
        interval_ms: 500,
    };
    let gate = FrameGate::Open {
        pid: 500,
        window_id: 77,
        bundle_id: Some("com.apple.Notes".into()),
        window_title: None,
        apps: Some(vec!["com.apple.Notes".into()]),
    };
    let valid = HelperFrameMessage::Frame {
        frames_id: 2,
        key: "k1".into(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(9_950),
    };
    // Stale frames_id dropped.
    assert_eq!(
        admit_frame(
            &valid,
            3,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000
        ),
        None
    );
    // SourceExited never produces a frame event via admit_frame.
    assert_eq!(
        admit_frame(
            &HelperFrameMessage::SourceExited { frames_id: 2 },
            2,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000,
        ),
        None
    );
    // Valid admitted with age_ms.
    let ok = admit_frame(
        &valid,
        2,
        std::slice::from_ref(&target),
        Some(&gate),
        10_000,
    )
    .expect("admitted");
    assert!(matches!(
        ok,
        PreviewFrameEvent::Frame {
            width: 320,
            height: 200,
            captured_at: Some(9_950),
            age_ms: Some(50),
            ..
        }
    ));
    // Clock stepped back (captured_at > now_ms) -> treated as unstamped (v1 DesktopFrames.ts:200-204).
    let future_ts = HelperFrameMessage::Frame {
        frames_id: 2,
        key: "k1".into(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(10_500),
    };
    assert!(matches!(
        admit_frame(
            &future_ts,
            2,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000
        ),
        Some(PreviewFrameEvent::Frame {
            captured_at: Some(10_000),
            age_ms: None,
            ..
        })
    ));
    // Non-JPEG data rejected as CaptureFailed.
    let non_jpeg = HelperFrameMessage::Frame {
        frames_id: 2,
        key: "k1".into(),
        width: 320,
        height: 200,
        data: base64::engine::general_purpose::STANDARD.encode(b"not-a-jpeg"),
        captured_at: Some(9_950),
    };
    assert_eq!(
        admit_frame(
            &non_jpeg,
            2,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000
        ),
        Some(PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed,
        })
    );
    // Oversized JPEG payload (> 256 KiB) rejected as CaptureFailed.
    let mut oversized_raw = vec![0xFF, 0xD8];
    oversized_raw.resize(limits::PREVIEW_FRAME_MAX_BYTES + 1, 0);
    let oversized = HelperFrameMessage::Frame {
        frames_id: 2,
        key: "k1".into(),
        width: 320,
        height: 200,
        data: base64::engine::general_purpose::STANDARD.encode(&oversized_raw),
        captured_at: Some(9_950),
    };
    assert_eq!(
        admit_frame(
            &oversized,
            2,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000
        ),
        Some(PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed,
        })
    );
    // Width over target max_width rejected.
    let too_wide = HelperFrameMessage::Frame {
        frames_id: 2,
        key: "k1".into(),
        width: 481,
        height: 300,
        data: valid_jpeg_b64(),
        captured_at: Some(9_950),
    };
    assert_eq!(
        admit_frame(
            &too_wide,
            2,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000
        ),
        Some(PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed,
        })
    );
    // Height over schema cap rejected.
    let too_tall = HelperFrameMessage::Frame {
        frames_id: 2,
        key: "k1".into(),
        width: 320,
        height: PREVIEW_FRAME_MAX_HEIGHT + 1,
        data: valid_jpeg_b64(),
        captured_at: Some(9_950),
    };
    assert_eq!(
        admit_frame(
            &too_tall,
            2,
            std::slice::from_ref(&target),
            Some(&gate),
            10_000
        ),
        Some(PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed,
        })
    );
    // Narrowed gate drops in-flight frame.
    let narrowed = FrameGate::Open {
        pid: 500,
        window_id: 77,
        bundle_id: Some("com.apple.Notes".into()),
        window_title: None,
        apps: Some(vec![]),
    };
    assert_eq!(
        admit_frame(&valid, 2, &[target], Some(&narrowed), 10_000),
        None
    );
    // Duplicate entries in one app list do not fool same_apps against a wider target list.
    assert!(!same_apps(
        Some(&["com.apple.Notes".into(), "com.apple.Notes".into()]),
        Some(&["com.apple.Notes".into(), "com.apple.TextEdit".into()]),
    ));
}

#[test]
fn pace_enforces_minimum_interval_with_jitter_carry() {
    let first = pace(1_000, None, 500).expect("first");
    assert_eq!(first, 1_500);
    // Too soon -> dropped.
    assert_eq!(pace(1_499, Some(first), 500), None);
    // Slightly late -> preserves cadence without halving fps.
    assert_eq!(pace(1_600, Some(first), 500), Some(2_000));
    // Very late -> clamps carry to half an interval.
    assert_eq!(pace(3_000, Some(first), 500), Some(3_250));
}

pub(super) struct MockProvider {
    pub(super) snap: Mutex<LiveControlSnapshot>,
    pub(super) signal: Arc<LiveStateSignal>,
}

#[async_trait]
impl LiveControlProvider for MockProvider {
    async fn snapshot(&self, _watch: &PreviewFrameWatch) -> LiveControlSnapshot {
        self.snap.lock().expect("mock snap").clone()
    }
    fn state_signal(&self) -> Arc<LiveStateSignal> {
        self.signal.clone()
    }
}

pub(super) struct MockSource {
    calls: Mutex<Vec<(u64, Vec<CaptureTarget>)>>,
    sink: Mutex<Option<mpsc::UnboundedSender<HelperFrameMessage>>>,
    pub(super) fail_next_calls: AtomicU64,
    stops: AtomicU64,
    notify_call: Notify,
}

impl MockSource {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            sink: Mutex::new(None),
            fail_next_calls: AtomicU64::new(0),
            stops: AtomicU64::new(0),
            notify_call: Notify::new(),
        })
    }

    fn emit(&self, msg: HelperFrameMessage) {
        if let Some(tx) = self.sink.lock().expect("sink").as_ref() {
            let _ = tx.send(msg);
        }
    }

    pub(super) async fn wait_calls(&self, count: usize) -> (u64, Vec<CaptureTarget>) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.notify_call.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Some(last) = self.calls.lock().expect("calls").get(count - 1).cloned() {
                    return last;
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for set_targets")
    }
}

#[async_trait]
impl FrameCaptureSource for MockSource {
    fn supports_frames(&self) -> bool {
        true
    }
    async fn set_targets(
        &self,
        frames_id: u64,
        targets: Vec<CaptureTarget>,
        _private_mode: bool,
        sink: mpsc::UnboundedSender<HelperFrameMessage>,
    ) -> Result<(), String> {
        *self.sink.lock().expect("sink") = Some(sink);
        self.calls.lock().expect("calls").push((frames_id, targets));
        self.notify_call.notify_waiters();
        let prev = self
            .fail_next_calls
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_sub(1));
        if prev.is_ok() {
            return Err("transient mock error".into());
        }
        Ok(())
    }
    async fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn hub_delivers_live_frames_during_secure_input_pauses_on_lock_and_stops_on_unsubscribe() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(LiveControlSnapshot {
            secure_input_active: true,
            ..open_snapshot()
        }),
        signal: signal.clone(),
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider.clone(), source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (frames_id, targets) = source.wait_calls(1).await;
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].pid, 500);
    assert_eq!(targets[0].window_id, 77);

    // Emit frame -> viewer receives seq 1.
    source.emit(HelperFrameMessage::Frame {
        frames_id,
        key: targets[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("frame timeout")
        .expect("frame event");
    assert!(matches!(
        ev,
        PreviewFrameEvent::Frame {
            seq: 1,
            width: 320,
            ..
        }
    ));

    // Locking the session stops capture even while secure input remains active.
    provider.snap.lock().expect("snap").session_locked = true;
    signal.bump();
    let (_, cleared) = source.wait_calls(2).await;
    assert!(cleared.is_empty());
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("pause timeout")
        .expect("pause event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Paused,
        }
    );

    // Unlock -> deliver a fresh frame, verify
    // screenRecordingNotGranted passthrough, then unsubscribe stops capture.
    provider.snap.lock().expect("snap").session_locked = false;
    signal.bump();
    let (frames_id_2, reopened) = source.wait_calls(3).await;
    assert_eq!(reopened.len(), 1);
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_2,
        key: reopened[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("reopened frame timeout")
        .expect("reopened frame event");
    assert!(matches!(ev, PreviewFrameEvent::Frame { seq: 2, .. }));
    source.emit(HelperFrameMessage::Unavailable {
        frames_id: frames_id_2,
        key: reopened[0].key.clone(),
        reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("grant timeout")
        .expect("grant event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
        }
    );

    drop(sub);
    let (_, stopped_targets) = source.wait_calls(4).await;
    assert!(stopped_targets.is_empty());
    assert!(source.stops.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn hub_coalesces_multiple_viewers_max_width_and_min_interval() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal,
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider, source.clone());

    let mut sub_a = hub.subscribe(sample_watch(Some(240), Some(1_000)));
    let (_, t1) = source.wait_calls(1).await;
    assert_eq!(t1.len(), 1);
    assert_eq!(t1[0].max_width, 240);
    assert_eq!(t1[0].interval_ms, 1_000);

    // Second viewer asks for wider + faster -> coalesces to max(max_width), min(interval_ms).
    let mut sub_b = hub.subscribe(sample_watch(Some(420), Some(600)));
    let (_, t2) = source.wait_calls(2).await;
    assert_eq!(t2.len(), 1);
    assert_eq!(t2[0].max_width, 420);
    assert_eq!(t2[0].interval_ms, 600);

    // Third viewer asks beyond limits -> clamped to 480px / 500ms.
    let mut sub_c = hub.subscribe(sample_watch(Some(999), Some(100)));
    let (frames_id_3, t3) = source.wait_calls(3).await;
    assert_eq!(t3.len(), 1);
    assert_eq!(t3[0].max_width, 480);
    assert_eq!(t3[0].interval_ms, 500);

    // One helper frame fans out to all three viewers.
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_3,
        key: t3[0].key.clone(),
        width: 480,
        height: 270,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    for sub in [&mut sub_a, &mut sub_b, &mut sub_c] {
        let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
            .await
            .expect("coalesced frame timeout")
            .expect("coalesced frame event");
        assert!(matches!(
            ev,
            PreviewFrameEvent::Frame {
                seq: 1,
                width: 480,
                ..
            }
        ));
    }

    // Dropping wider/faster viewers narrows target back down to viewer A's ask.
    drop(sub_c);
    drop(sub_b);
    let (_, t_final) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let notified = source.notify_call.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(last) = source.calls.lock().expect("calls").last().cloned()
                && last.1.len() == 1
                && last.1[0].max_width == 240
                && last.1[0].interval_ms == 1_000
            {
                return last;
            }
            notified.await;
        }
    })
    .await
    .expect("timed out waiting for viewer ask rollback");
    assert_eq!(t_final[0].max_width, 240);
    assert_eq!(t_final[0].interval_ms, 1_000);
}

#[tokio::test]
async fn hub_drops_in_flight_frame_when_approved_apps_narrowed() {
    let signal = LiveStateSignal::new();
    let mut snap = open_snapshot();
    snap.approved_apps = Some(vec!["com.apple.Notes".into(), "com.apple.TextEdit".into()]);
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(snap),
        signal,
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider.clone(), source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (frames_id_1, t1) = source.wait_calls(1).await;
    assert_eq!(
        t1[0].apps.as_deref(),
        Some(
            &[
                "com.apple.Notes".to_owned(),
                "com.apple.TextEdit".to_owned()
            ][..]
        )
    );

    // Narrow approved_apps without waiting for reconcile, then emit an in-flight frame captured
    // under the wider set: hub must drop it and immediately reconcile with narrowed apps.
    provider.snap.lock().expect("snap").approved_apps = Some(vec!["com.apple.Notes".into()]);
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_1,
        key: t1[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });

    let (frames_id_2, t2) = source.wait_calls(2).await;
    assert!(frames_id_2 > frames_id_1);
    assert_eq!(t2.len(), 1);
    assert_eq!(
        t2[0].apps.as_deref(),
        Some(&["com.apple.Notes".to_owned()][..])
    );

    // Emit a fresh frame under the narrowed frames_id (width 200): viewer receives seq 1 width 200,
    // proving the in-flight width 320 frame from frames_id_1 was dropped.
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_2,
        key: t2[0].key.clone(),
        width: 200,
        height: 150,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("narrowed frame timeout")
        .expect("narrowed frame event");
    assert!(matches!(
        ev,
        PreviewFrameEvent::Frame {
            seq: 1,
            width: 200,
            ..
        }
    ));

    // Narrow further so the bound app is no longer approved -> in-flight frame dropped and viewer
    // immediately receives AppNotApproved.
    provider.snap.lock().expect("snap").approved_apps = Some(vec!["com.apple.Calculator".into()]);
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_2,
        key: t2[0].key.clone(),
        width: 200,
        height: 150,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("revoked timeout")
        .expect("revoked event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::AppNotApproved,
        }
    );
    let (_, cleared) = source.wait_calls(3).await;
    assert!(cleared.is_empty());
}

#[tokio::test]
async fn hub_retries_transient_set_targets_error_and_deduplicates_unavailable() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal,
    });
    let source = MockSource::new();
    source.fail_next_calls.store(1, Ordering::SeqCst);
    let hub = LiveFramesHub::new(provider, source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (failed_id, _) = source.wait_calls(1).await;
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("capture failed timeout")
        .expect("capture failed event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed,
        }
    );

    // Late frame tagged with the failed request's id must be dropped (UNSENT semantics).
    source.emit(HelperFrameMessage::Frame {
        frames_id: failed_id,
        key: sample_watch(Some(480), Some(500)).key(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });

    // Retry tick fires within RETRY_MS (1s) and succeeds.
    let (retry_id, retry_targets) = source.wait_calls(2).await;
    assert!(retry_id > failed_id);
    assert_eq!(retry_targets.len(), 1);
    source.emit(HelperFrameMessage::Frame {
        frames_id: retry_id,
        key: retry_targets[0].key.clone(),
        width: 300,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("recovered frame timeout")
        .expect("recovered frame event");
    assert!(matches!(
        ev,
        PreviewFrameEvent::Frame {
            seq: 1,
            width: 300,
            ..
        }
    ));

    // Repeated identical Unavailable reasons are deduplicated until a different event arrives.
    source.emit(HelperFrameMessage::Unavailable {
        frames_id: retry_id,
        key: retry_targets[0].key.clone(),
        reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("unavailable timeout")
        .expect("unavailable event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
        }
    );
    source.emit(HelperFrameMessage::Unavailable {
        frames_id: retry_id,
        key: retry_targets[0].key.clone(),
        reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(150), sub.next())
            .await
            .is_err(),
        "duplicate unavailable should be suppressed"
    );
    source.emit(HelperFrameMessage::Unavailable {
        frames_id: retry_id,
        key: retry_targets[0].key.clone(),
        reason: PreviewFrameNoPicture::WindowGone,
    });
    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("changed unavailable timeout")
        .expect("changed unavailable event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::WindowGone,
        }
    );
}

#[cfg(unix)]
async fn wait_for_file(path: &std::path::Path, label: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "fake helper did not create {label}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(unix)]
fn fake_helper_app(
    dir: &std::path::Path,
    script: std::path::PathBuf,
) -> super::super::driver::HelperApp {
    super::super::driver::HelperApp {
        app: dir.to_path_buf(),
        executable: script,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn helper_frame_source_speaks_v1_frames_protocol_and_stops_cleanly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ready_file = dir.path().join("ready");
    let env_file = dir.path().join("private_mode_env");
    let log_file = dir.path().join("requests.jsonl");
    let script = dir.path().join("fake-helper.sh");
    let jpeg = valid_jpeg_b64();
    let body = format!(
        r#"#!/bin/sh
printf '%s' "$GOAT2_CUA_PRIVATE_MODE" > "{env_file}"
printf '%s\n' '{{"type":"hello","protocol":1,"pid":'"$$"',"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","frames","framesPrivacy","captureCheck","sessions","overlayAck"]}}'
touch "{ready}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  fid=$(printf '%s' "$line" | sed -n 's/.*"framesId":\([0-9]*\).*/\1/p')
  printf '{{"id":"%s","result":{{"framesId":%s}}}}\n' "$id" "$fid"
  case "$line" in
    *'"targets":[]'*) ;;
    *)
      printf '{{"type":"frame","framesId":%s,"key":"t1\\u0000com.apple.Notes\\u0000Notes","width":320,"height":200,"data":"{jpeg}","capturedAt":1700000000000}}\n' "$fid"
      printf '{{"type":"frameUnavailable","framesId":%s,"key":"t1\\u0000com.apple.Notes\\u0000Notes","reason":"screenRecordingNotGranted"}}\n' "$fid"
      ;;
  esac
done
"#,
        env_file = env_file.display(),
        ready = ready_file.display(),
        log = log_file.display(),
        jpeg = jpeg,
    );
    super::super::test_script::write_fake_executable(&script, body);

    let app = fake_helper_app(dir.path(), script);
    let source = HelperFrameSource::new(move || {
        let app = app.clone();
        async move { Some(app) }
    });

    let (sink_tx, mut sink_rx) = mpsc::unbounded_channel();
    let target = CaptureTarget {
        key: "t1\0com.apple.Notes\0Notes".into(),
        pid: 500,
        window_id: 77,
        apps: Some(vec!["com.apple.Notes".into()]),
        max_width: 480,
        interval_ms: 500,
    };
    source
        .set_targets(1, vec![target], true, sink_tx.clone())
        .await
        .expect("set_targets");

    wait_for_file(&ready_file, "ready").await;

    let first = tokio::time::timeout(Duration::from_secs(5), sink_rx.recv())
        .await
        .expect("frame timeout")
        .expect("frame msg");
    assert!(matches!(
        first,
        HelperFrameMessage::Frame {
            frames_id: 1,
            width: 320,
            height: 200,
            ..
        }
    ));
    let second = tokio::time::timeout(Duration::from_secs(5), sink_rx.recv())
        .await
        .expect("unavailable timeout")
        .expect("unavailable msg");
    assert_eq!(
        second,
        HelperFrameMessage::Unavailable {
            frames_id: 1,
            key: "t1\0com.apple.Notes\0Notes".into(),
            reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
        }
    );

    source
        .set_targets(2, Vec::new(), false, sink_tx)
        .await
        .expect("clear targets");
    source.stop().await;

    let env_val = std::fs::read_to_string(&env_file).expect("read private_mode_env");
    assert_eq!(
        env_val, "1",
        "helper must receive explicit GOAT2_CUA_PRIVATE_MODE=1"
    );
    let logged = std::fs::read_to_string(&log_file).expect("read log");
    let requests: Vec<serde_json::Value> = logged
        .lines()
        .map(|line| serde_json::from_str(line).expect("logged request is JSON"))
        .collect();
    // A helper without framesOwnerView ignores the opt-in and retains its old safety checks:
    // the populated capture request itself carries ownerView and the legacy privateMode.
    let capture = requests
        .iter()
        .find(|req| {
            req["method"] == "frames"
                && req["params"]["framesId"] == 1
                && req["params"]["targets"]
                    .as_array()
                    .is_some_and(|targets| !targets.is_empty())
        })
        .unwrap_or_else(|| panic!("no populated frames request in {logged}"));
    assert_eq!(capture["params"]["ownerView"], true, "{capture}");
    assert_eq!(capture["params"]["privateMode"], true, "{capture}");
    assert!(
        requests.iter().any(|req| req["method"] == "frames"
            && req["params"]["framesId"] == 2
            && req["params"]["targets"] == serde_json::json!([])),
        "{logged}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn helper_missing_frames_feature_returns_unsupported_without_hanging() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ready_file = dir.path().join("ready");
    let log_file = dir.path().join("requests.jsonl");
    let script = dir.path().join("old-helper.sh");
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' '{{"type":"hello","protocol":1,"pid":'"$$"',"bundleId":"si.goat.goat2.dev.computer-use","features":["watch"]}}'
touch "{ready}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
done
"#,
        ready = ready_file.display(),
        log = log_file.display(),
    );
    super::super::test_script::write_fake_executable(&script, body);

    let app = fake_helper_app(dir.path(), script);
    let source = Arc::new(
        HelperFrameSource::new(move || {
            let app = app.clone();
            async move { Some(app) }
        })
        .with_frames_supported(true),
    );
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: LiveStateSignal::new(),
    });
    let hub = LiveFramesHub::new(provider, source);

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    wait_for_file(&ready_file, "ready").await;

    let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .expect("unsupported timeout")
        .expect("unsupported event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Unsupported,
        }
    );
    // Older helper must never be sent a `frames` RPC (v1 frameFollower.ts:91-94).
    let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(logged.is_empty(), "expected no frames RPC, got: {logged}");
}

#[cfg(unix)]
#[tokio::test]
async fn helper_unexpected_exit_triggers_capture_failed_and_retry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let count_file = dir.path().join("launches");
    let ready1 = dir.path().join("ready1");
    let ready2 = dir.path().join("ready2");
    let die_file = dir.path().join("die1");
    let release2 = dir.path().join("release2");
    let script = dir.path().join("crashing-helper.sh");
    let jpeg = valid_jpeg_b64();
    let body = format!(
        r#"#!/bin/sh
n=0
if [ -f "{count}" ]; then
  n=$(cat "{count}")
fi
n=$((n + 1))
printf '%s' "$n" > "{count}"
printf '%s\n' '{{"type":"hello","protocol":1,"pid":'"$$"',"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","frames","framesPrivacy","sessions","overlayAck"]}}'
if [ "$n" -eq 1 ]; then
  touch "{ready1}"
else
  touch "{ready2}"
fi
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  fid=$(printf '%s' "$line" | sed -n 's/.*"framesId":\([0-9]*\).*/\1/p')
  printf '{{"id":"%s","result":{{"framesId":%s}}}}\n' "$id" "$fid"
  case "$line" in
    *'"targets":[]'*) ;;
    *)
      if [ "$n" -eq 1 ]; then
        printf '{{"type":"frame","framesId":%s,"key":"t1\\u0000com.apple.Notes\\u0000Notes","width":320,"height":200,"data":"{jpeg}","capturedAt":1700000000000}}\n' "$fid"
        while [ ! -f "{die}" ]; do
          sleep 0.02
        done
        exit 1
      else
        while [ ! -f "{release2}" ]; do
          sleep 0.02
        done
        printf '{{"type":"frame","framesId":%s,"key":"t1\\u0000com.apple.Notes\\u0000Notes","width":240,"height":160,"data":"{jpeg}","capturedAt":1700000000000}}\n' "$fid"
      fi
      ;;
  esac
done
"#,
        count = count_file.display(),
        ready1 = ready1.display(),
        ready2 = ready2.display(),
        die = die_file.display(),
        release2 = release2.display(),
        jpeg = jpeg,
    );
    super::super::test_script::write_fake_executable(&script, body);

    let app = fake_helper_app(dir.path(), script);
    let source = Arc::new(
        HelperFrameSource::new(move || {
            let app = app.clone();
            async move { Some(app) }
        })
        .with_frames_supported(true),
    );
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: LiveStateSignal::new(),
    });
    let hub = LiveFramesHub::new(provider, source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    wait_for_file(&ready1, "ready1").await;

    let ev1 = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .expect("first frame timeout")
        .expect("first frame event");
    assert!(matches!(
        ev1,
        PreviewFrameEvent::Frame {
            seq: 1,
            width: 320,
            ..
        }
    ));

    // Trigger unexpected helper exit (EOF) while capturing.
    std::fs::write(&die_file, b"exit").expect("trigger unexpected helper exit");
    let ev_failed = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .expect("capture failed timeout")
        .expect("capture failed event");
    assert_eq!(
        ev_failed,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::CaptureFailed,
        }
    );

    // Hub automatically retries and relaunches the helper, resuming live frame delivery.
    wait_for_file(&ready2, "ready2").await;
    std::fs::write(&release2, b"go").expect("release recovery frame");
    let ev2 = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .expect("recovery frame timeout")
        .expect("recovery frame event");
    assert!(matches!(
        ev2,
        PreviewFrameEvent::Frame {
            seq: 2,
            width: 240,
            ..
        }
    ));

    drop(sub);
    source.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn helper_frame_source_immediately_supersedes_old_frames_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ready_file = dir.path().join("ready");
    let script = dir.path().join("supersede-helper.sh");
    let jpeg = valid_jpeg_b64();
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' '{{"type":"hello","protocol":1,"pid":'"$$"',"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","frames","framesPrivacy","sessions","overlayAck"]}}'
touch "{ready}"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  fid=$(printf '%s' "$line" | sed -n 's/.*"framesId":\([0-9]*\).*/\1/p')
  printf '{{"id":"%s","result":{{"framesId":%s}}}}\n' "$id" "$fid"
  case "$line" in
    *'"targets":[]'*) ;;
    *)
      if [ "$fid" -eq 2 ]; then
        printf '{{"type":"frame","framesId":1,"key":"t1\\u0000com.apple.Notes\\u0000Notes","width":111,"height":100,"data":"{jpeg}","capturedAt":1700000000000}}\n'
        printf '{{"type":"frame","framesId":2,"key":"t1\\u0000com.apple.Notes\\u0000Notes","width":222,"height":100,"data":"{jpeg}","capturedAt":1700000000000}}\n'
      else
        printf '{{"type":"frame","framesId":%s,"key":"t1\\u0000com.apple.Notes\\u0000Notes","width":111,"height":100,"data":"{jpeg}","capturedAt":1700000000000}}\n' "$fid"
      fi
      ;;
  esac
done
"#,
        ready = ready_file.display(),
        jpeg = jpeg,
    );
    super::super::test_script::write_fake_executable(&script, body);

    let app = fake_helper_app(dir.path(), script);
    let source = HelperFrameSource::new(move || {
        let app = app.clone();
        async move { Some(app) }
    });
    let (sink_tx, mut sink_rx) = mpsc::unbounded_channel();
    let target = CaptureTarget {
        key: "t1\0com.apple.Notes\0Notes".into(),
        pid: 500,
        window_id: 77,
        apps: Some(vec!["com.apple.Notes".into()]),
        max_width: 480,
        interval_ms: 500,
    };

    source
        .set_targets(1, vec![target.clone()], true, sink_tx.clone())
        .await
        .expect("set_targets 1");
    wait_for_file(&ready_file, "ready").await;
    let first = tokio::time::timeout(Duration::from_secs(5), sink_rx.recv())
        .await
        .expect("first timeout")
        .expect("first msg");
    assert!(matches!(
        first,
        HelperFrameMessage::Frame {
            frames_id: 1,
            width: 111,
            ..
        }
    ));

    source
        .set_targets(2, vec![target], true, sink_tx)
        .await
        .expect("set_targets 2");
    let next = tokio::time::timeout(Duration::from_secs(5), sink_rx.recv())
        .await
        .expect("second timeout")
        .expect("second msg");
    assert!(matches!(
        next,
        HelperFrameMessage::Frame {
            frames_id: 2,
            width: 222,
            ..
        }
    ));

    source.stop().await;
}

#[test]
fn frame_gate_blocks_host_and_driver_even_when_approved() {
    let mask = DisplayMaskPolicy::default_security(true);
    for id in [
        "si.goat.goat2.dev",
        "COM.TRYCUA.DRIVER",
        "/bin/goat2-host",
        r"C:\GOAT\cua-driver.exe",
    ] {
        let mut own = open_snapshot();
        own.approved_apps = Some(vec![id.into()]);
        own.target.as_mut().unwrap().bundle_id = None;
        own.target.as_mut().unwrap().app_id = id.into();
        assert_eq!(
            frame_gate(&own, &mask),
            FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved),
            "{id}"
        );
        own.target.as_mut().unwrap().bundle_id = Some(id.into());
        own.target.as_mut().unwrap().app_id = "alias".into();
        assert_eq!(
            frame_gate(&own, &mask),
            FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved),
            "{id}"
        );
    }

    let mut own_pid = open_snapshot();
    own_pid.approved_apps = None;
    own_pid.target.as_mut().unwrap().pid = std::process::id();
    assert_eq!(
        frame_gate(&own_pid, &mask),
        FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved)
    );
}

#[tokio::test]
async fn hub_replays_cached_helper_unavailable_to_late_viewer() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal,
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider, source.clone());

    let watch = PreviewFrameWatch {
        thread_id: ThreadId::new("t1"),
        bundle_id: Some("com.apple.Notes".into()),
        target: Some("Notes".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    let mut first = hub.subscribe(watch.clone());
    let (frames_id, targets) = source.wait_calls(1).await;
    source.emit(HelperFrameMessage::Unavailable {
        frames_id,
        key: targets[0].key.clone(),
        reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
    });
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), first.next())
            .await
            .expect("first timeout")
            .expect("first event"),
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
        }
    );

    // Second viewer joins with identical target/ask (targets unchanged): gets cached refusal.
    let mut late = hub.subscribe(watch);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), late.next())
            .await
            .expect("late timeout")
            .expect("late event"),
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
        }
    );
}

#[test]
fn plan_frames_preserves_mixed_case_bundle_id_for_approved_lowercase_key() {
    let mut gates = BTreeMap::new();
    gates.insert(
        "k1".into(),
        FrameGate::Open {
            pid: 500,
            window_id: 77,
            bundle_id: Some("com.apple.Notes".into()),
            window_title: Some("Draft".into()),
            apps: Some(vec!["com.apple.notes".into()]),
        },
    );
    let mut asks = BTreeMap::new();
    asks.insert(
        "k1".into(),
        vec![ViewerAsk {
            max_width: 480,
            interval_ms: 500,
        }],
    );
    let targets = plan_frames(&gates, &asks);
    assert_eq!(targets.len(), 1);
    let apps = targets[0].apps.as_ref().expect("apps allowlist");
    assert!(
        apps.contains(&"com.apple.Notes".to_owned()),
        "exact mixed-case bundle_id must be included for helper compatibility: {apps:?}"
    );
    assert!(apps.contains(&"com.apple.notes".to_owned()));

    // admit_frame still matches the lowercase gate apps against the enriched wire apps.
    let msg = HelperFrameMessage::Frame {
        frames_id: 1,
        key: "k1".into(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(1_000),
    };
    assert!(matches!(
        admit_frame(&msg, 1, &targets, gates.get("k1"), 1_010),
        Some(PreviewFrameEvent::Frame { .. })
    ));
}

#[tokio::test]
async fn hub_publishes_stop_immediately_while_helper_set_targets_is_hung() {
    struct HungSource {
        started: Notify,
        cancelled: AtomicU64,
        cancel_notify: Notify,
    }

    #[async_trait]
    impl FrameCaptureSource for HungSource {
        fn supports_frames(&self) -> bool {
            true
        }
        fn cancel_pending(&self) {
            self.cancelled.fetch_add(1, Ordering::AcqRel);
            self.cancel_notify.notify_waiters();
        }
        async fn set_targets(
            &self,
            _frames_id: u64,
            targets: Vec<CaptureTarget>,
            _private_mode: bool,
            _sink: mpsc::UnboundedSender<HelperFrameMessage>,
        ) -> Result<(), String> {
            if !targets.is_empty() {
                self.started.notify_waiters();
                let before = self.cancelled.load(Ordering::Acquire);
                loop {
                    let n = self.cancel_notify.notified();
                    tokio::pin!(n);
                    n.as_mut().enable();
                    if self.cancelled.load(Ordering::Acquire) != before {
                        return Err("superseded".into());
                    }
                    n.await;
                }
            }
            Ok(())
        }
        async fn stop(&self) {}
    }

    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: signal.clone(),
    });
    let source = Arc::new(HungSource {
        started: Notify::new(),
        cancelled: AtomicU64::new(0),
        cancel_notify: Notify::new(),
    });
    let hub = LiveFramesHub::new(provider.clone(), source.clone());

    let started = source.started.notified();
    tokio::pin!(started);
    started.as_mut().enable();
    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    tokio::time::timeout(Duration::from_secs(2), started)
        .await
        .expect("helper set_targets started");

    // Emergency stop fires while set_targets is still hung: viewer MUST receive Paused
    // immediately (< 500ms, never waiting for a 5s helper timeout) and pending I/O is cancelled.
    provider.snap.lock().expect("snap").emergency_stopped = true;
    signal.bump();
    let ev = tokio::time::timeout(Duration::from_millis(500), sub.next())
        .await
        .expect("stop refusal must not block behind hung helper I/O")
        .expect("paused event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Paused,
        }
    );
    assert!(source.cancelled.load(Ordering::Acquire) >= 1);
}

#[cfg(unix)]
async fn assert_frames_refused_for_hello_features(features: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let ready_file = dir.path().join("ready");
    let log_file = dir.path().join("requests.jsonl");
    let script = dir.path().join("legacy-frames-helper.sh");
    // Older helper (e.g. pinned v1 shared helper) advertises `frames` without `framesPrivacy`.
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' '{{"type":"hello","protocol":1,"pid":'"$$"',"bundleId":"si.goat.goat2.dev.computer-use","features":{features}}}'
touch "{ready}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
done
"#,
        features = features,
        ready = ready_file.display(),
        log = log_file.display(),
    );
    super::super::test_script::write_fake_executable(&script, body);

    let app = fake_helper_app(dir.path(), script);
    let source = Arc::new(
        HelperFrameSource::new(move || {
            let app = app.clone();
            async move { Some(app) }
        })
        .with_frames_supported(true),
    );
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: LiveStateSignal::new(),
    });
    let hub = LiveFramesHub::new(provider, source);

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    wait_for_file(&ready_file, "ready").await;

    let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .expect("unsupported timeout")
        .expect("unsupported event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Unsupported,
        }
    );
    let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(
        logged.is_empty(),
        "helper with features {features} must never receive a frames RPC: {logged}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn helper_without_frames_privacy_feature_returns_unsupported_without_sending_frames_rpc() {
    // GOAT 1's helper (v1 main.swift:888-889): frames without framesPrivacy, bare overlay acks.
    assert_frames_refused_for_hello_features(r#"["watch","frames","captureCheck","sessions"]"#)
        .await;
}

/// Review r1 P1: a previous GOAT 2 generation with frames + framesPrivacy but without
/// overlayAck is refused by live frames as it is at driver start.
#[cfg(unix)]
#[tokio::test]
async fn an_older_goat2_generation_without_overlay_ack_gets_no_frames_rpc() {
    assert_frames_refused_for_hello_features(
        r#"["watch","frames","framesPrivacy","captureCheck","sessions"]"#,
    )
    .await;
}

// An older helper or pinned driver may still refuse. Wait for the generation fence
// raised by delivery before simulating any subsequent state changes.
async fn emit_private(
    source: &MockSource,
    signal: &LiveStateSignal,
    frames_id: u64,
    target: &CaptureTarget,
) {
    let changed = signal.notified();
    source.emit(HelperFrameMessage::Unavailable {
        frames_id,
        key: target.key.clone(),
        reason: PreviewFrameNoPicture::Private,
    });
    tokio::time::timeout(Duration::from_secs(2), changed)
        .await
        .expect("helper privacy fence");
}

#[test]
fn owner_privacy_frame_classifies_secure_input_as_private() {
    for code in [
        "secure_input_active",
        "private_mode",
        "password_field_protected",
    ] {
        let reply = EnvelopeReply {
            envelope: json!({"result": {"structuredContent": {"code": code}}}),
            images: vec![],
        };
        assert!(
            matches!(
                classify_driver_reply(&reply),
                RawCaptureOutcome::Unavailable(PreviewFrameNoPicture::Private)
            ),
            "{code}"
        );
    }
}

#[test]
fn owner_privacy_nested_frame_refusal_preserves_only_unambiguous_privacy() {
    for code in ["secure_input_active", "private_mode"] {
        let mut reply = EnvelopeReply {
            envelope: json!({"result": {"structuredContent": {
                "effect": "refused", "refusal": {"code": code}
            }}}),
            images: vec![],
        };
        assert!(
            matches!(
                classify_driver_reply(&reply),
                RawCaptureOutcome::Unavailable(PreviewFrameNoPicture::Private)
            ),
            "{code}"
        );
        reply.envelope["result"]["structuredContent"]["code"] = json!("permission_denied");
        assert!(matches!(
            classify_driver_reply(&reply),
            RawCaptureOutcome::PrivateAndRevoke
        ));
    }
}

/// C2: a minimized window is still open, however the driver words it; only a missing one is gone.
#[test]
fn a_minimized_window_is_not_reported_closed() {
    let reason = |reply: serde_json::Value| {
        let reply = EnvelopeReply {
            envelope: json!({"result": {"structuredContent": reply}}),
            images: vec![],
        };
        match classify_driver_reply(&reply) {
            RawCaptureOutcome::Unavailable(reason) => reason,
            _ => panic!("a refusal has a reason"),
        }
    };
    for reply in [
        json!({"code": "window_minimized"}),
        json!({"detail": "The window is minimized."}),
        json!({"message": "window not found on screen: it is minimized"}),
    ] {
        assert_eq!(
            reason(reply.clone()),
            PreviewFrameNoPicture::WindowUnknown,
            "{reply}"
        );
    }
    assert_eq!(
        reason(json!({"message": "No such window"})),
        PreviewFrameNoPicture::WindowGone
    );
}

#[test]
fn owner_privacy_diagnostics_do_not_hide_revocations() {
    for code in [
        "permission_denied",
        "outside_manifest",
        "screen_locked",
        "unknown",
    ] {
        let reply = EnvelopeReply {
            envelope: json!({"result": {"structuredContent": {
                "code": code, "message": "private window"
            }}}),
            images: vec![],
        };
        assert!(matches!(
            classify_driver_reply(&reply),
            RawCaptureOutcome::PrivateAndRevoke
        ));
    }
}

#[tokio::test]
async fn owner_privacy_frame_keeps_control_until_permission_loss_or_ambiguous_failure() {
    for ambiguous in [false, true] {
        check_private_frame_revocation(ambiguous).await;
    }
}

async fn check_private_frame_revocation(ambiguous: bool) {
    use crate::cua::live_control::{AdmittedDesktopTarget, DesktopLiveControl};
    use goat2_host_screen::screen::live_control::ControlAlive;
    use std::sync::atomic::AtomicBool;

    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: signal.clone(),
    });
    let source = MockSource::new();
    let target = sample_target();
    let control = DesktopLiveControl::for_frame_test(
        signal.clone(),
        AdmittedDesktopTarget {
            pid: target.pid,
            window_id: target.window_id,
            app_key: app_key(&target.app_id),
            driver_app_id: target.app_id,
            window_bounds: None,
        },
    );
    let hub = LiveFramesHub::with_control(provider, source.clone(), Some(control.clone()));
    let tid = target.thread_id;
    let revoked = Arc::new(Notify::new());
    let notice = revoked.clone();
    hub.take_control(
        77,
        ControlAlive::from(Arc::new(AtomicBool::new(true))),
        &tid,
        Arc::new(move |_| notice.notify_one()),
    )
    .await
    .unwrap();
    let mut sub = hub.subscribe(sample_watch(None, None));
    let (frames_id, targets) = source.wait_calls(1).await;
    emit_private(&source, &signal, frames_id, &targets[0]).await;
    let (event, _, wipe) = sub.next_stamped().await.unwrap();
    assert!(wipe);
    assert_eq!(
        event,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Private
        }
    );
    assert!(control.state().has_thread_lease(&tid));

    let key = targets[0].key.clone();
    source.emit(if ambiguous {
        HelperFrameMessage::PrivateAndRevoke { frames_id, key }
    } else {
        HelperFrameMessage::Unavailable {
            frames_id,
            key,
            reason: PreviewFrameNoPicture::ScreenRecordingNotGranted,
        }
    });
    tokio::time::timeout(Duration::from_secs(2), revoked.notified())
        .await
        .expect("a non-privacy failure revokes control");
    assert!(!control.state().has_thread_lease(&tid));
}

#[tokio::test]
async fn hub_preserves_private_wipe_across_subsequent_paused_and_stopped_refusals() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: signal.clone(),
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider.clone(), source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (frames_id, targets) = source.wait_calls(1).await;
    source.emit(HelperFrameMessage::Frame {
        frames_id,
        key: targets[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), sub.next())
            .await
            .expect("frame timeout")
            .expect("frame"),
        PreviewFrameEvent::Frame { seq: 1, .. }
    ));

    // A helper refusal remains sticky across Paused and Stopped until the viewer polls.
    emit_private(&source, &signal, frames_id, &targets[0]).await;
    provider.snap.lock().expect("snap").paused = true;
    signal.bump();
    let (_, cleared) = source.wait_calls(2).await;
    assert!(cleared.is_empty());

    {
        let mut snap = provider.snap.lock().expect("snap");
        snap.paused = false;
        snap.run_active = false;
    }
    signal.bump();
    tokio::time::sleep(Duration::from_millis(40)).await;

    let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("private timeout")
        .expect("private event");
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Private,
        }
    );
}

#[tokio::test]
async fn hub_slow_viewer_private_fresh_jpeg_stop_never_loses_private_wipe() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: signal.clone(),
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider.clone(), source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (frames_id_1, targets_1) = source.wait_calls(1).await;
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_1,
        key: targets_1[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), sub.next())
            .await
            .expect("frame 1 timeout")
            .expect("frame 1"),
        PreviewFrameEvent::Frame { seq: 1, .. }
    ));

    // Slow viewer does NOT poll while: Private -> reopen + fresh JPEG -> Stop all happen.
    emit_private(&source, &signal, frames_id_1, &targets_1[0]).await;
    provider.snap.lock().expect("snap").paused = true;
    signal.bump();
    let (_, cleared) = source.wait_calls(2).await;
    assert!(cleared.is_empty());

    provider.snap.lock().expect("snap").paused = false;
    signal.bump();
    let (frames_id_3, reopened) = source.wait_calls(3).await;
    assert_eq!(reopened.len(), 1);
    source.emit(HelperFrameMessage::Frame {
        frames_id: frames_id_3,
        key: reopened[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    });
    // Wait briefly so deliver() places the fresh JPEG into the viewer queue, then immediately Stop.
    tokio::time::sleep(Duration::from_millis(40)).await;
    provider.snap.lock().expect("snap").run_active = false;
    signal.bump();
    let (_, stopped) = source.wait_calls(4).await;
    assert!(stopped.is_empty());

    // Viewer finally polls: MUST receive Unavailable(Private), NEVER Stopped and NEVER the stale JPEG.
    let (ev, _, carry_private) = tokio::time::timeout(Duration::from_secs(2), sub.next_stamped())
        .await
        .expect("private wipe timeout")
        .expect("private wipe event");
    assert!(carry_private);
    assert_eq!(
        ev,
        PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Private,
        }
    );
}

#[test]
fn admit_frame_emits_window_id_and_pair_frame_cursor_checks_window_and_freshness() {
    use goat2_contracts::{
        AgentCursorOwner, AgentCursorPhase, AgentCursorPoint, AgentCursorSnapshot,
        PreviewFrameCursor, PreviewFrameCursorPhase, RunId,
    };

    let target = CaptureTarget {
        key: "k-win".into(),
        pid: 500,
        window_id: 77,
        apps: Some(vec!["com.apple.Notes".into()]),
        max_width: 480,
        interval_ms: 500,
    };
    let gate = FrameGate::Open {
        pid: 500,
        window_id: 77,
        bundle_id: Some("com.apple.Notes".into()),
        window_title: None,
        apps: Some(vec!["com.apple.Notes".into()]),
    };
    let msg = HelperFrameMessage::Frame {
        frames_id: 4,
        key: "k-win".into(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(9_950),
    };
    let mut frame =
        admit_frame(&msg, 4, std::slice::from_ref(&target), Some(&gate), 10_000).expect("admitted");
    assert!(matches!(
        frame,
        PreviewFrameEvent::Frame {
            window_id: Some(77),
            cursor: None,
            cursor_state: None,
            ..
        }
    ));

    let legacy = PreviewFrameCursor {
        window_id: 77,
        point: AgentCursorPoint { fx: 0.4, fy: 0.6 },
        phase: PreviewFrameCursorPhase::Acting,
    };
    let snap = AgentCursorSnapshot {
        identity: AgentCursorOwner {
            environment_id: "local".into(),
            run_id: RunId::new("run-1"),
            turn_id: "turn-1".into(),
            target_id: "window:77".into(),
            generation: 1,
            sequence: 3,
        },
        phase: AgentCursorPhase::Acting,
        point: Some(AgentCursorPoint { fx: 0.4, fy: 0.6 }),
        label: Some("Notes".into()),
        needs_you: None,
        action: None,
        target_bounds: None,
        swipe_trail: None,
    };

    // Wrong window is rejected.
    pair_frame_cursor(
        &mut frame,
        Some(99),
        Some(9_900),
        Some(legacy),
        Some(snap.clone()),
    );
    assert!(matches!(
        frame,
        PreviewFrameEvent::Frame {
            cursor: None,
            cursor_state: None,
            ..
        }
    ));

    // Post-capture cursor (cursor_at > captured_at) is rejected.
    pair_frame_cursor(
        &mut frame,
        Some(77),
        Some(9_951),
        Some(legacy),
        Some(snap.clone()),
    );
    assert!(matches!(
        frame,
        PreviewFrameEvent::Frame {
            cursor: None,
            cursor_state: None,
            ..
        }
    ));

    // Matching window with cursor_at <= captured_at pairs cleanly.
    pair_frame_cursor(
        &mut frame,
        Some(77),
        Some(9_950),
        Some(legacy),
        Some(snap.clone()),
    );
    assert!(matches!(
        frame,
        PreviewFrameEvent::Frame {
            window_id: Some(77),
            cursor: Some(c),
            cursor_state: Some(ref cs),
            ..
        } if c == legacy && cs == &snap
    ));
}

#[tokio::test]
async fn hub_deliver_pairs_cursor_on_single_host_clock_and_rejects_post_capture_or_wrong_window() {
    use goat2_contracts::{
        AgentCursorOwner, AgentCursorPhase, AgentCursorPoint, AgentCursorSnapshot,
        PreviewFrameCursor, PreviewFrameCursorPhase, RunId,
    };

    struct CursorMockProvider {
        snap: Mutex<LiveControlSnapshot>,
        cursor: Mutex<Option<LiveFrameCursorCandidate>>,
        signal: Arc<LiveStateSignal>,
    }

    #[async_trait]
    impl LiveControlProvider for CursorMockProvider {
        async fn snapshot(&self, _watch: &PreviewFrameWatch) -> LiveControlSnapshot {
            self.snap.lock().expect("snap").clone()
        }
        fn state_signal(&self) -> Arc<LiveStateSignal> {
            self.signal.clone()
        }
        fn target_cursor(&self, _watch: &PreviewFrameWatch) -> Option<LiveFrameCursorCandidate> {
            self.cursor.lock().expect("cursor").clone()
        }
    }

    let snap = open_snapshot();
    let frame_window_id = snap.target.as_ref().expect("target").window_id;
    let signal = LiveStateSignal::new();
    let provider = Arc::new(CursorMockProvider {
        snap: Mutex::new(snap),
        cursor: Mutex::new(None),
        signal,
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider.clone(), source.clone());

    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (frames_id, targets) = source.wait_calls(1).await;

    let legacy = PreviewFrameCursor {
        window_id: frame_window_id,
        point: AgentCursorPoint { fx: 0.25, fy: 0.75 },
        phase: PreviewFrameCursorPhase::Acting,
    };
    let cursor_snapshot = AgentCursorSnapshot {
        identity: AgentCursorOwner {
            environment_id: "local".into(),
            run_id: RunId::new("run-live"),
            turn_id: "turn-1".into(),
            target_id: format!("window:{frame_window_id}"),
            generation: 1,
            sequence: 5,
        },
        phase: AgentCursorPhase::Acting,
        point: Some(AgentCursorPoint { fx: 0.25, fy: 0.75 }),
        label: Some("Notes".into()),
        needs_you: None,
        action: None,
        target_bounds: None,
        swipe_trail: None,
    };

    // 1. Host-clock cursor observed before/at frame capture pairs into delivered frame.
    let now = wall_ms();
    *provider.cursor.lock().expect("cursor") = Some(LiveFrameCursorCandidate {
        window_id: Some(frame_window_id),
        cursor_at_ms: Some(now.saturating_sub(20)),
        legacy_cursor: Some(legacy),
        snapshot: Some(cursor_snapshot.clone()),
    });
    source.emit(HelperFrameMessage::Frame {
        frames_id,
        key: targets[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(now),
    });
    let first = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("paired frame timeout")
        .expect("paired frame");
    assert!(
        matches!(
            first,
            PreviewFrameEvent::Frame {
                window_id: Some(win),
                cursor: Some(c),
                cursor_state: Some(ref cs),
                ..
            } if win == frame_window_id && c == legacy && cs == &cursor_snapshot
        ),
        "expected paired cursor on frame, got {first:?}"
    );

    // Wait past min frame interval so the next frame passes pace().
    tokio::time::sleep(Duration::from_millis(520)).await;

    // 2. Post-capture cursor (cursor_at_ms > captured_at on the host clock) is omitted.
    let frame_at = wall_ms().saturating_sub(100);
    *provider.cursor.lock().expect("cursor") = Some(LiveFrameCursorCandidate {
        window_id: Some(frame_window_id),
        cursor_at_ms: Some(frame_at.saturating_add(50)),
        legacy_cursor: Some(legacy),
        snapshot: Some(cursor_snapshot.clone()),
    });
    source.emit(HelperFrameMessage::Frame {
        frames_id,
        key: targets[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(frame_at),
    });
    let second = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("post-capture frame timeout")
        .expect("post-capture frame");
    assert!(
        matches!(
            second,
            PreviewFrameEvent::Frame {
                cursor: None,
                cursor_state: None,
                ..
            }
        ),
        "post-capture cursor must not pair: {second:?}"
    );

    // Frame 3 shows the same picture as frame 2 (no cursor either): wait past the identical-frame
    // refresh period so the hub sends it again instead of skipping the repeat.
    tokio::time::sleep(Duration::from_millis(
        u64::from(limits::PREVIEW_FRAME_STALE_MS / 3) + 100,
    ))
    .await;

    // 3. Mismatched window_id cursor is omitted.
    let third_at = wall_ms();
    *provider.cursor.lock().expect("cursor") = Some(LiveFrameCursorCandidate {
        window_id: Some(frame_window_id + 1),
        cursor_at_ms: Some(third_at.saturating_sub(10)),
        legacy_cursor: Some(legacy),
        snapshot: Some(cursor_snapshot),
    });
    source.emit(HelperFrameMessage::Frame {
        frames_id,
        key: targets[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(third_at),
    });
    let third = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("wrong-window frame timeout")
        .expect("wrong-window frame");
    assert!(
        matches!(
            third,
            PreviewFrameEvent::Frame {
                cursor: None,
                cursor_state: None,
                ..
            }
        ),
        "mismatched window cursor must not pair: {third:?}"
    );
}

/// Host shutdown stops the capture source (the helper or driver streaming frames) and closes
/// every viewer; the host holds the hub until it exits, so drop alone never did (#4771).
#[tokio::test]
async fn hub_shutdown_stops_the_source_and_closes_viewers() {
    let signal = LiveStateSignal::new();
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: signal.clone(),
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider, source.clone());
    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    source.wait_calls(1).await;
    let stops_before = source.stops.load(Ordering::SeqCst);

    hub.shutdown().await;

    assert!(source.stops.load(Ordering::SeqCst) > stops_before);
    let next = tokio::time::timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("viewer closed after hub shutdown");
    assert!(next.is_none(), "no frame after shutdown, got {next:?}");
}

/// The next event of `sub` within `wait_ms`, if any.
async fn next_frame_within(
    sub: &mut PreviewFrameSubscription,
    wait_ms: u64,
) -> Option<PreviewFrameEvent> {
    tokio::time::timeout(Duration::from_millis(wait_ms), sub.next())
        .await
        .ok()
        .flatten()
}

/// A still window sends the same screenshot every capture tick: the hub fans a picture out once,
/// skips the repeats its viewers already show (no new seq), still refreshes it before a viewer's
/// "not updating" badge could show, and sends it to a viewer that joined since.
#[tokio::test]
async fn hub_skips_repeated_identical_frames_but_refreshes_and_serves_new_viewers() {
    let provider = Arc::new(MockProvider {
        snap: Mutex::new(open_snapshot()),
        signal: LiveStateSignal::new(),
    });
    let source = MockSource::new();
    let hub = LiveFramesHub::new(provider, source.clone());
    let mut sub = hub.subscribe(sample_watch(Some(480), Some(500)));
    let (frames_id, targets) = source.wait_calls(1).await;
    let still = || HelperFrameMessage::Frame {
        frames_id,
        key: targets[0].key.clone(),
        width: 320,
        height: 200,
        data: valid_jpeg_b64(),
        captured_at: Some(wall_ms()),
    };
    let started = tokio::time::Instant::now();

    source.emit(still());
    assert!(matches!(
        next_frame_within(&mut sub, 2_000).await,
        Some(PreviewFrameEvent::Frame { seq: 1, .. })
    ));

    // The same picture one capture interval later: nothing new to send.
    tokio::time::sleep(Duration::from_millis(550)).await;
    source.emit(still());
    assert_eq!(
        next_frame_within(&mut sub, 250).await,
        None,
        "an identical frame is not re-sent"
    );

    // Past the refresh period it goes out again, with the next seq.
    tokio::time::sleep_until(
        started + Duration::from_millis(u64::from(limits::PREVIEW_FRAME_STALE_MS / 3) + 150),
    )
    .await;
    source.emit(still());
    assert!(matches!(
        next_frame_within(&mut sub, 2_000).await,
        Some(PreviewFrameEvent::Frame { seq: 2, .. })
    ));

    // A viewer that joined since gets the picture (and so does everyone, once).
    let mut late = hub.subscribe(sample_watch(Some(480), Some(500)));
    tokio::time::sleep(Duration::from_millis(550)).await;
    source.emit(still());
    assert!(matches!(
        next_frame_within(&mut late, 2_000).await,
        Some(PreviewFrameEvent::Frame { seq: 3, .. })
    ));
    assert!(matches!(
        next_frame_within(&mut sub, 2_000).await,
        Some(PreviewFrameEvent::Frame { seq: 3, .. })
    ));
}
