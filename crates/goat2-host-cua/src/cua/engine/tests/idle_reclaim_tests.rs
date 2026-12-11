#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_stops_the_driver_after_grace() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
    let executable = write_fake_mcp_executable(dir.path(), "idle-reclaim-driver", &script);
    let launch = DriverLaunch {
        executable,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let (generation, driver_handle) = {
        let inner = engine.inner.lock().await;
        let driver = inner.driver.as_ref().unwrap();
        assert_eq!(inner.respawn_timestamps.len(), 1);
        (inner.generation, driver.kill_handle())
    };
    *engine.respawn_cap_override.write().unwrap() = Some((1, Duration::from_secs(600)));
    let records_before = desk.audit_records.lock().unwrap().len();
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(90)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "idle driver should be reclaimed"
    );
    assert!(
        !driver_handle.is_alive(),
        "reclaimed driver must have exited"
    );
    assert_eq!(desk.audit_records.lock().unwrap().len(), records_before);
    assert!(!engine.is_emergency_stopped());
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("a call after reclaim starts a replacement without charging the cap");
    let inner = engine.inner.lock().await;
    assert_eq!(inner.generation, generation + 1);
    assert_eq!(inner.respawn_timestamps.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_new_call_restarts_the_grace_period() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(80)).await;
    tokio::task::yield_now().await;
    assert!(engine.inner.lock().await.driver.is_some());
    tokio::time::resume();
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(80)).await;
    tokio::task::yield_now().await;
    assert!(
        engine.inner.lock().await.driver.is_some(),
        "new call cancels the old deadline"
    );
    tokio::time::advance(Duration::from_secs(100)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "driver is reclaimed after renewed inactivity"
    );
}

#[tokio::test]
async fn idle_reclaim_task_releases_engine_state_on_drop() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let inner = Arc::downgrade(&engine.inner);
    tokio::task::yield_now().await;
    drop(engine);
    tokio::task::yield_now().await;
    assert!(
        inner.upgrade().is_none(),
        "the background task must not retain engine state"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_resumes_after_engine_lock_is_released() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let guard = engine.inner.lock().await;
    tokio::time::pause();
    engine.live_frames_signal.bump();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(200)).await;
    drop(guard);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    assert!(engine.inner.lock().await.driver.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_keeps_driver_while_viewer_is_subscribed() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Arc::new(respawn_cap_engine(dir.path()));
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let hub = engine.build_live_frames_hub();
    let viewer = hub.subscribe(crate::cua::live_frames::PreviewFrameWatch {
        thread_id: ThreadId::new("thread-a"),
        bundle_id: None,
        target: None,
        ask: crate::cua::live_frames::ViewerAsk::clamped(None, None),
    });
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(200)).await;
    tokio::task::yield_now().await;
    assert!(
        engine.inner.lock().await.driver.is_some(),
        "a live view keeps the driver available"
    );
    drop(viewer);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "reclaim starts only after the viewer leaves"
    );
}


/// A run that ends with an app approval prompt still open never retries it, and nothing tells the
/// engine the run ended: the idle loop itself drops prompts whose thread has no active run, so
/// the driver is still reclaimed.
#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_drops_approval_prompts_left_by_ended_runs() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
    let executable = write_fake_mcp_executable(dir.path(), "idle-approval-driver", &script);
    let launch = DriverLaunch {
        executable,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let ended = startup_ctx().thread;
    let running = ThreadId::new("thread-still-running");
    {
        let mut inner = engine.inner.lock().await;
        inner
            .pending_approvals
            .insert((ended.clone(), "com.example.editor".into()));
        inner
            .pending_approvals
            .insert((running.clone(), "com.example.other".into()));
        engine
            .pending_approval_count
            .store(2, std::sync::atomic::Ordering::Release);
    }
    engine.live_frames_signal.bump();
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(200)).await;
    tokio::task::yield_now().await;
    assert!(
        engine.inner.lock().await.driver.is_some(),
        "an open approval prompt of a running thread keeps the driver"
    );
    desk.stopped.lock().unwrap().insert(ended.as_str().to_owned());
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::task::yield_now().await;
    {
        let inner = engine.inner.lock().await;
        assert!(
            !inner.pending_approvals.iter().any(|(t, _)| t == &ended),
            "the ended run's prompt is dropped"
        );
        assert_eq!(inner.pending_approvals.len(), 1, "a running thread keeps its prompt");
        assert!(inner.driver.is_some(), "the running thread's prompt still holds the driver");
    }
    assert_eq!(
        engine
            .pending_approval_count
            .load(std::sync::atomic::Ordering::Acquire),
        1
    );
    desk.stopped.lock().unwrap().insert(running.as_str().to_owned());
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "reclaim resumes once no live approval prompt is open"
    );
    assert!(engine.inner.lock().await.pending_approvals.is_empty());
}

#[cfg(unix)]
struct IdleHungCapture {
    stops: std::sync::atomic::AtomicUsize,
    started: tokio::sync::Notify,
    stop_started: tokio::sync::Notify,
    stop_cancelled: Arc<std::sync::atomic::AtomicBool>,
    stop_cancelled_notify: Arc<tokio::sync::Notify>,
}

#[cfg(unix)]
struct IdleHungApply {
    started: tokio::sync::Notify,
    stopped: tokio::sync::Notify,
}

#[cfg(unix)]
#[async_trait::async_trait]
impl crate::cua::live_frames::FrameCaptureSource for IdleHungApply {
    fn supports_frames(&self) -> bool {
        true
    }
    async fn set_targets(
        &self,
        _frames_id: u64,
        targets: Vec<crate::cua::live_frames::CaptureTarget>,
        _private_mode: bool,
        _sink: tokio::sync::mpsc::UnboundedSender<crate::cua::live_frames::HelperFrameMessage>,
    ) -> Result<(), String> {
        if !targets.is_empty() {
            self.started.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(())
    }
    async fn stop(&self) {
        self.stopped.notify_one();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_abandons_a_stuck_capture_worker_after_six_seconds() {
    use crate::cua::live_frames::{FakeE2eControlProvider, LiveFramesHub};
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let source = Arc::new(IdleHungApply {
        started: tokio::sync::Notify::new(),
        stopped: tokio::sync::Notify::new(),
    });
    let provider = Arc::new(FakeE2eControlProvider {
        emergency_stopped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        private_mode: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        signal: engine.live_frames_signal.clone(),
    });
    let hub = LiveFramesHub::new(provider, source.clone());
    *engine.live_frames_hub.lock().unwrap() = Arc::downgrade(&hub);
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let viewer = hub.subscribe(crate::cua::live_frames::PreviewFrameWatch {
        thread_id: ThreadId::new("thread-a"),
        bundle_id: None,
        target: None,
        ask: crate::cua::live_frames::ViewerAsk::clamped(None, None),
    });
    source.started.notified().await;
    drop(viewer);
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(90)).await;
    hub.capture_idle_wait_started().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(
        engine.inner.lock().await.driver.is_some(),
        "driver waits while capture stop is pending"
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    source.stopped.notified().await;
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "capture wait must not block reclaim beyond its deadline"
    );
}

#[cfg(unix)]
#[async_trait::async_trait]
impl crate::cua::live_frames::FrameCaptureSource for IdleHungCapture {
    fn supports_frames(&self) -> bool {
        true
    }

    async fn set_targets(
        &self,
        _frames_id: u64,
        targets: Vec<crate::cua::live_frames::CaptureTarget>,
        _private_mode: bool,
        _sink: tokio::sync::mpsc::UnboundedSender<crate::cua::live_frames::HelperFrameMessage>,
    ) -> Result<(), String> {
        if !targets.is_empty() {
            self.started.notify_one();
        }
        Ok(())
    }

    async fn stop(&self) {
        struct Cancelled(Arc<std::sync::atomic::AtomicBool>, Arc<tokio::sync::Notify>);
        impl Drop for Cancelled {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                self.1.notify_one();
            }
        }
        let _cancelled = Cancelled(
            self.stop_cancelled.clone(),
            self.stop_cancelled_notify.clone(),
        );
        self.stops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.stop_started.notify_one();
        std::future::pending::<()>().await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_bounds_a_hung_capture_stop() {
    use crate::cua::live_frames::{FakeE2eControlProvider, LiveFramesHub};
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let source = Arc::new(IdleHungCapture {
        stops: std::sync::atomic::AtomicUsize::new(0),
        started: tokio::sync::Notify::new(),
        stop_started: tokio::sync::Notify::new(),
        stop_cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        stop_cancelled_notify: Arc::new(tokio::sync::Notify::new()),
    });
    let provider = Arc::new(FakeE2eControlProvider {
        emergency_stopped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        private_mode: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        signal: engine.live_frames_signal.clone(),
    });
    let hub = LiveFramesHub::new(provider, source.clone());
    *engine.live_frames_hub.lock().unwrap() = Arc::downgrade(&hub);
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let viewer = hub.subscribe(crate::cua::live_frames::PreviewFrameWatch {
        thread_id: ThreadId::new("thread-a"),
        bundle_id: None,
        target: None,
        ask: crate::cua::live_frames::ViewerAsk::clamped(None, None),
    });
    source.started.notified().await;
    drop(viewer);
    source.stop_started.notified().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(6)).await;
    tokio::time::resume();
    tokio::time::timeout(
        Duration::from_secs(10),
        source.stop_cancelled_notify.notified(),
    )
    .await
    .expect("hung capture stop is abandoned after six seconds");
    assert!(
        source
            .stop_cancelled
            .load(std::sync::atomic::Ordering::SeqCst),
        "hung capture stop is abandoned after six seconds"
    );
    assert_eq!(source.stops.load(std::sync::atomic::Ordering::SeqCst), 1);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(180)).await;
    tokio::time::resume();
    engine.idle_reclaim.wait_stop_completed().await;
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "hung capture stop must not prevent driver reclaim"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_admitted_call_survives_final_decision() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let generation = engine.inner.lock().await.generation;
    engine
        .idle_reclaim
        .pause_before_stop
        .store(true, std::sync::atomic::Ordering::SeqCst);
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(200)).await;
    engine.idle_reclaim.before_stop.notified().await;
    let admission = engine.idle_reclaim.enter().await;
    engine.idle_reclaim.resume_stop.notify_one();
    tokio::time::resume();
    engine.idle_reclaim.decision_completed.notified().await;
    let inner = engine.inner.lock().await;
    assert!(
        inner.driver.is_some(),
        "admitted call must not lose its driver"
    );
    assert_eq!(inner.generation, generation);
    drop(inner);
    drop(admission);
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    assert_eq!(engine.inner.lock().await.generation, generation);
}

#[cfg(unix)]
#[tokio::test]
async fn idle_reclaim_call_during_capture_wait_wins() {
    use crate::cua::live_frames::{FakeE2eControlProvider, LiveFramesHub};
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let source = Arc::new(IdleHungApply {
        started: tokio::sync::Notify::new(),
        stopped: tokio::sync::Notify::new(),
    });
    let provider = Arc::new(FakeE2eControlProvider {
        emergency_stopped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        private_mode: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        signal: engine.live_frames_signal.clone(),
    });
    let hub = LiveFramesHub::new(provider, source.clone());
    *engine.live_frames_hub.lock().unwrap() = Arc::downgrade(&hub);
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let generation = engine.inner.lock().await.generation;
    let viewer = hub.subscribe(crate::cua::live_frames::PreviewFrameWatch {
        thread_id: ThreadId::new("thread-a"),
        bundle_id: None,
        target: None,
        ask: crate::cua::live_frames::ViewerAsk::clamped(None, None),
    });
    source.started.notified().await;
    drop(viewer);
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(151)).await;
    hub.capture_idle_wait_started().await;
    tokio::time::resume();
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    let inner = engine.inner.lock().await;
    assert!(inner.driver.is_some());
    assert_eq!(inner.generation, generation);
}
