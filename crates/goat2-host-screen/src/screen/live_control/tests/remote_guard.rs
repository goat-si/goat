//! Remote viewer guard: the person at this machine sees, pauses and cuts remote viewers' control.

use super::*;
use goat2_contracts::LiveViewMouseButton;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn mouse(action: LiveViewMouseAction) -> LiveViewInputEvent {
    LiveViewInputEvent::Mouse {
        action,
        x: 10,
        y: 10,
        button: LiveViewMouseButton::Left,
        buttons: 1,
        click_count: 1,
        modifiers: 0,
    }
}

#[tokio::test]
async fn remote_leases_are_listed_and_pause_refuses_only_remote_input() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let local = hub.alloc_control_conn_id();
    let phone = hub.alloc_control_conn_id();
    let alive = Arc::new(AtomicBool::new(true));
    let mut changes = hub.subscribe_remote();

    hub.take_control(local, Arc::clone(&alive), &tid, Some("tab-1"), None)
        .await
        .expect("local take");
    assert!(
        hub.remote_state().sessions.is_empty(),
        "the person here is not a remote viewer"
    );

    hub.take_control_remote(
        phone,
        Arc::clone(&alive),
        &tid,
        Some("tab-2"),
        None,
        LiveViewRemoteViewer::Phone,
    )
    .await
    .expect("phone take");
    let state = hub.remote_state();
    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.sessions[0].viewer, LiveViewRemoteViewer::Phone);
    assert_eq!(
        state.sessions[0].tab_id.as_ref().map(|t| t.as_str()),
        Some("tab-2")
    );
    assert!(!state.paused);
    assert!(
        changes.has_changed().unwrap(),
        "the new session is published"
    );
    changes.borrow_and_update();

    let paused = hub.set_remote_paused(true).await;
    assert!(paused.paused);
    assert!(changes.has_changed().unwrap());

    let err = hub
        .send_input(
            phone,
            &tid,
            Some("tab-2"),
            LiveViewInputEvent::Probe { x: 1, y: 2 },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "live_view_paused");
    let err = hub
        .send_input(phone, &tid, Some("tab-2"), mouse(LiveViewMouseAction::Down))
        .await
        .unwrap_err();
    assert_eq!(err.code, "live_view_paused");
    hub.send_input(phone, &tid, Some("tab-2"), mouse(LiveViewMouseAction::Up))
        .await
        .expect("a held button can still be let go while paused");
    hub.send_input(
        local,
        &tid,
        Some("tab-1"),
        LiveViewInputEvent::Probe { x: 1, y: 2 },
    )
    .await
    .expect("the person here keeps control while remote control is paused");

    let resumed = hub.set_remote_paused(false).await;
    assert!(!resumed.paused);
    hub.send_input(
        phone,
        &tid,
        Some("tab-2"),
        LiveViewInputEvent::Probe { x: 1, y: 2 },
    )
    .await
    .expect("remote input works again after resume");
}

#[tokio::test]
async fn pause_refuses_new_remote_takeovers_and_cut_ends_only_remote_control() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let local = hub.alloc_control_conn_id();
    let peer = hub.alloc_control_conn_id();
    let late = hub.alloc_control_conn_id();
    let alive = Arc::new(AtomicBool::new(true));
    let revoked: Arc<Mutex<Vec<LiveViewControlState>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&revoked);
    let on_revoked: ControlRevokedCallback =
        Arc::new(move |state| seen.lock().unwrap().push(state));

    hub.take_control(local, Arc::clone(&alive), &tid, Some("tab-1"), None)
        .await
        .expect("local take");
    hub.take_control_remote(
        peer,
        Arc::clone(&alive),
        &tid,
        Some("tab-2"),
        Some(on_revoked),
        LiveViewRemoteViewer::Machine,
    )
    .await
    .expect("peer take");
    hub.set_remote_paused(true).await;

    let err = hub
        .take_control_remote(
            late,
            Arc::clone(&alive),
            &tid,
            Some("tab-3"),
            None,
            LiveViewRemoteViewer::Phone,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "live_view_paused");

    let after = hub.cut_remote();
    assert!(after.sessions.is_empty());
    assert!(!after.paused, "cut clears the pause");
    let revoked = revoked.lock().unwrap().clone();
    assert_eq!(
        revoked.len(),
        1,
        "the remote viewer is told its control ended"
    );
    assert_eq!(revoked[0].controller, LiveViewController::None);
    assert!(
        hub.is_human_takeover(&tid, "tab-1"),
        "the person here keeps control"
    );
    assert!(!hub.is_human_takeover(&tid, "tab-2"));
    let err = hub
        .send_input(
            peer,
            &tid,
            Some("tab-2"),
            LiveViewInputEvent::Probe { x: 1, y: 2 },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_in_control");
    hub.send_input(
        local,
        &tid,
        Some("tab-1"),
        LiveViewInputEvent::Probe { x: 1, y: 2 },
    )
    .await
    .expect("local input still works after cut");
}

#[tokio::test]
async fn pause_clears_itself_when_the_last_remote_viewer_leaves() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let phone = hub.alloc_control_conn_id();
    let alive = Arc::new(AtomicBool::new(true));

    assert!(
        !hub.set_remote_paused(true).await.paused,
        "nothing to pause without a remote viewer"
    );

    hub.take_control_remote(
        phone,
        Arc::clone(&alive),
        &tid,
        Some("tab-1"),
        None,
        LiveViewRemoteViewer::Phone,
    )
    .await
    .expect("phone take");
    assert!(hub.set_remote_paused(true).await.paused);

    hub.release_all_for_connection(phone);
    let state = hub.remote_state();
    assert!(state.sessions.is_empty());
    assert!(
        !state.paused,
        "a pause never outlives the remote sessions it was for"
    );
    assert!(!hub.remote_paused());
}

/// Blocks the first `HumanInput` until released, so a pause can land while that input is in flight.
struct HeldInputPort {
    started: Arc<Notify>,
    release: Arc<Notify>,
    hold_next_input: AtomicBool,
    inputs: Mutex<Vec<String>>,
}

#[async_trait]
impl BrowserLiveFramePort for HeldInputPort {
    fn enabled(&self) -> bool {
        true
    }
    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("env:{}", thread_id.as_str()))
    }
    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
            generation: 1,
        })
    }
    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}
    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        if let ScreenTabRequest::HumanInput { event, .. } = &request {
            self.inputs.lock().unwrap().push(format!("{event:?}"));
            if self.hold_next_input.swap(false, Ordering::SeqCst) {
                self.started.notify_one();
                self.release.notified().await;
            }
        }
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({})),
            receipt: None,
            truncated: false,
        })
    }
    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        None
    }
}

#[tokio::test]
async fn pause_returns_only_after_an_in_flight_remote_input_and_refuses_the_next() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let port = Arc::new(HeldInputPort {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
        hold_next_input: AtomicBool::new(false),
        inputs: Mutex::new(Vec::new()),
    });
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let phone = hub.alloc_control_conn_id();
    hub.take_control_remote(
        phone,
        Arc::new(AtomicBool::new(true)),
        &tid,
        Some("tab-1"),
        None,
        LiveViewRemoteViewer::Phone,
    )
    .await
    .expect("phone take");

    port.hold_next_input.store(true, Ordering::SeqCst);
    let input_hub = Arc::clone(&hub);
    let input_tid = tid.clone();
    let input = tokio::spawn(async move {
        input_hub
            .send_input(
                phone,
                &input_tid,
                Some("tab-1"),
                LiveViewInputEvent::Probe { x: 1, y: 1 },
            )
            .await
    });
    // Bounded wait for the input to reach the browser before pausing.
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("input dispatched");

    let pause_hub = Arc::clone(&hub);
    let pause = tokio::spawn(async move { pause_hub.set_remote_paused(true).await });
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert!(hub.remote_paused(), "the flag is set at once");
    assert!(
        !hub.remote_state().paused,
        "the person is not told 'paused' while a remote input is still landing"
    );
    assert!(
        !pause.is_finished(),
        "pause waits for the input already in the browser"
    );

    release.notify_one();
    input.await.unwrap().expect("the in-flight input completes");
    assert!(pause.await.unwrap().paused);
    assert!(
        hub.remote_state().paused,
        "announced once the pause is in force"
    );
    let err = hub
        .send_input(
            phone,
            &tid,
            Some("tab-1"),
            LiveViewInputEvent::Probe { x: 2, y: 2 },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "live_view_paused");
    assert_eq!(
        port.inputs.lock().unwrap().len(),
        1,
        "nothing reached the browser after the pause"
    );
}

#[tokio::test]
async fn a_pending_remote_takeover_keeps_the_pause_and_is_refused() {
    let take_started = Arc::new(Notify::new());
    let take_release = Arc::new(Notify::new());
    let port = ControlFakePort::new(Some((Arc::clone(&take_started), Arc::clone(&take_release))));
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let first = hub.alloc_control_conn_id();
    let second = hub.alloc_control_conn_id();

    // The first phone holds a tab (its take is let through right away).
    let first_hub = Arc::clone(&hub);
    let first_tid = tid.clone();
    let first_take = tokio::spawn(async move {
        first_hub
            .take_control_remote(
                first,
                Arc::new(AtomicBool::new(true)),
                &first_tid,
                Some("tab-1"),
                None,
                LiveViewRemoteViewer::Phone,
            )
            .await
    });
    let started = take_started.notified();
    tokio::time::timeout(Duration::from_secs(10), started)
        .await
        .expect("first take dispatched");
    take_release.notify_waiters();
    first_take.await.unwrap().expect("first take");

    // A second remote takeover is in flight when the person pauses.
    let second_hub = Arc::clone(&hub);
    let second_tid = tid.clone();
    let started = take_started.notified();
    let second_take = tokio::spawn(async move {
        second_hub
            .take_control_remote(
                second,
                Arc::new(AtomicBool::new(true)),
                &second_tid,
                Some("tab-2"),
                None,
                LiveViewRemoteViewer::Machine,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), started)
        .await
        .expect("second take dispatched");
    let pause_hub = Arc::clone(&hub);
    let pause = tokio::spawn(async move { pause_hub.set_remote_paused(true).await });
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    // The first phone leaves while the second takeover is still pending: the pause stays.
    hub.release_all_for_connection(first);
    assert!(
        hub.remote_paused(),
        "a pending remote takeover keeps the pause"
    );

    take_release.notify_waiters();
    let err = second_take.await.unwrap().unwrap_err();
    assert_eq!(err.code, "live_view_paused");
    pause.await.unwrap();
    let state = hub.remote_state();
    assert!(state.sessions.is_empty());
    assert!(!state.paused, "with no remote lease left the pause clears");
}
