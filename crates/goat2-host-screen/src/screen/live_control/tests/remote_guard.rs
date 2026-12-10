//! Remote viewer guard: the person at this machine sees, pauses and cuts remote viewers' control.

use super::*;
use goat2_contracts::LiveViewMouseButton;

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

    let paused = hub.set_remote_paused(true);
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

    let resumed = hub.set_remote_paused(false);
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
    hub.set_remote_paused(true);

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
        !hub.set_remote_paused(true).paused,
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
    assert!(hub.set_remote_paused(true).paused);

    hub.release_all_for_connection(phone);
    let state = hub.remote_state();
    assert!(state.sessions.is_empty());
    assert!(
        !state.paused,
        "a pause never outlives the remote sessions it was for"
    );
    assert!(!hub.remote_paused());
}
