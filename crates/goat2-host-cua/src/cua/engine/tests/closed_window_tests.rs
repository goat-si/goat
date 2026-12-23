/// Captures like the driver: the window numbered `gone` no longer exists, every other one gives a picture.
struct ClosedWindowSource {
    gone: u64,
    targets: std::sync::Mutex<Vec<u64>>,
}

#[async_trait]
impl super::super::live_frames::FrameCaptureSource for ClosedWindowSource {
    fn supports_frames(&self) -> bool {
        true
    }
    async fn set_targets(
        &self,
        frames_id: u64,
        targets: Vec<super::super::live_frames::CaptureTarget>,
        _private_mode: bool,
        sink: tokio::sync::mpsc::UnboundedSender<super::super::live_frames::HelperFrameMessage>,
    ) -> Result<(), String> {
        use super::super::live_frames::HelperFrameMessage;
        for target in targets {
            self.targets.lock().unwrap().push(target.window_id);
            let _ = sink.send(if target.window_id == self.gone {
                HelperFrameMessage::Unavailable {
                    frames_id,
                    key: target.key,
                    reason: goat2_contracts::PreviewFrameNoPicture::WindowGone,
                }
            } else {
                HelperFrameMessage::Frame {
                    frames_id,
                    key: target.key,
                    width: 2,
                    height: 2,
                    data: "/9j/2Q==".into(),
                    captured_at: None,
                }
            });
        }
        Ok(())
    }
    async fn stop(&self) {}
}

/// The engine's provider on a machine whose capture path is supported (this host's own check is per OS).
struct SupportedProvider(EngineLiveControlProvider);

#[async_trait]
impl super::super::live_frames::LiveControlProvider for SupportedProvider {
    async fn snapshot(
        &self,
        watch: &super::super::live_frames::PreviewFrameWatch,
    ) -> super::super::live_frames::LiveControlSnapshot {
        let mut snap = self.0.snapshot(watch).await;
        snap.frames_supported = true;
        snap
    }
    fn state_signal(&self) -> Arc<super::super::live_frames::LiveStateSignal> {
        self.0.state_signal()
    }
    fn window_closed(&self, thread: &ThreadId, pid: u32, window_id: u64) {
        self.0.window_closed(thread, pid, window_id);
    }
}

fn closed_window_engine(thread: &ThreadId, windows: &[u64]) -> Arc<CuaAppEngine> {
    let desk = Arc::new(Desk::default());
    let engine = Arc::new(CuaAppEngine::new(None, None, desk));
    engine.record_live_approved(thread, "com.apple.notes");
    for window_id in windows {
        engine.record_live_target(super::super::live_frames::LiveTargetInfo {
            thread_id: thread.clone(),
            pid: 555,
            window_id: *window_id,
            app_id: "com.apple.notes".into(),
            bundle_id: Some("com.apple.notes".into()),
            app_name: Some("Notes".into()),
            window_title: None,
            updated_at_ms: now_ms(),
        });
    }
    engine.activity_handle().touch_session(thread);
    engine
}

fn closed_window_hub(
    engine: &Arc<CuaAppEngine>,
    gone: u64,
) -> (
    Arc<super::super::live_frames::LiveFramesHub>,
    Arc<ClosedWindowSource>,
) {
    let source = Arc::new(ClosedWindowSource {
        gone,
        targets: std::sync::Mutex::default(),
    });
    let provider = SupportedProvider(EngineLiveControlProvider(engine.clone()));
    let hub = super::super::live_frames::LiveFramesHub::new(Arc::new(provider), source.clone());
    (hub, source)
}

fn whole_thread_watch(thread: &ThreadId) -> super::super::live_frames::PreviewFrameWatch {
    super::super::live_frames::PreviewFrameWatch {
        thread_id: thread.clone(),
        bundle_id: None,
        target: None,
        ask: super::super::live_frames::ViewerAsk::clamped(Some(480), Some(500)),
    }
}

/// C1: the window the agent used last was closed on the computer; the thread's other open window takes over.
#[tokio::test]
async fn a_closed_window_hands_over_to_the_next_open_one() {
    use goat2_contracts::PreviewFrameEvent;
    let thread = ThreadId::new("t-closed");
    // 9 was used last, so live view starts there.
    let engine = closed_window_engine(&thread, &[7, 9]);
    let (hub, source) = closed_window_hub(&engine, 9);
    let mut viewer = hub.subscribe(whole_thread_watch(&thread));
    let window_id = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match viewer.next().await.expect("open subscription") {
                PreviewFrameEvent::Frame { window_id, .. } => return window_id,
                PreviewFrameEvent::Unavailable { .. } => {}
            }
        }
    })
    .await
    .expect("the open window's picture");
    assert_eq!(window_id, Some(7));
    assert_eq!(source.targets.lock().unwrap().first(), Some(&9));
    assert_eq!(
        engine
            .resolve_live_target(&whole_thread_watch(&thread))
            .map(|t| t.window_id),
        Some(7),
        "input and takeover follow the same window"
    );
}

/// With no other window left, the viewer keeps hearing that it closed; the dead window is no target any more.
#[tokio::test]
async fn the_last_closed_window_stays_reported_closed() {
    use goat2_contracts::{PreviewFrameEvent, PreviewFrameNoPicture};
    let thread = ThreadId::new("t-last");
    let engine = closed_window_engine(&thread, &[9]);
    let (hub, _source) = closed_window_hub(&engine, 9);
    let mut viewer = hub.subscribe(whole_thread_watch(&thread));
    let next = tokio::time::timeout(Duration::from_secs(10), viewer.next())
        .await
        .expect("a reason");
    assert_eq!(
        next,
        Some(PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::WindowGone
        })
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while engine
            .resolve_live_target(&whole_thread_watch(&thread))
            .is_some()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the dead window is dropped");
    assert!(
        tokio::time::timeout(Duration::from_millis(300), viewer.next())
            .await
            .is_err(),
        "no second reason replaces it"
    );
}
