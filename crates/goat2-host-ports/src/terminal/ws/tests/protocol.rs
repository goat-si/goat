use super::*;

async fn next(rx: &mut mpsc::Receiver<crate::ws::TaggedTerminal>, kind: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = rx.recv().await.expect("stream ended").0.into_json_value();
            assert_ne!(frame["type"], "error", "{frame}");
            if frame["type"] == kind {
                return frame;
            }
        }
    })
    .await
    .expect("missing frame")
}

#[tokio::test]
async fn size_control_reclaims_an_equal_grid_and_tracks_external_changes() {
    let core = FakeCore::start(vec![]).await;
    core.enable_size_control();
    let service = resize_test_service(&core);
    let a = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut rx = viewer(&service, &a, "s", true, (80, 24)).await;
    assert!(core.log().contains(&format!("size_control {a}")));
    core.emit_frame(&a, 7, &[120, 0, 40, 0, 0]);
    let grid = next(&mut rx, "terminal_resized").await;
    assert_eq!(grid["leads"], false);
    assert_eq!(
        (grid["cols"].clone(), grid["rows"].clone()),
        (json!(120), json!(40))
    );
    let sub = service.subscribe(&a, None, 100, 80, 24).await.unwrap();
    assert_eq!((sub.grid.cols, sub.grid.rows), (120, 40));
    service.resize(&a, 120, 40).await.unwrap();
    service.write(&a, b"barrier").await.unwrap();
    next(&mut rx, "terminal_output").await;
    assert!(core.log().contains(&format!("resize {a} 120x40")));
    core.emit_frame(&a, 7, &[120, 0, 40, 0, 1]);
    assert_eq!(next(&mut rx, "terminal_resized").await["leads"], true);
}

#[tokio::test]
async fn program_snapshot_live_clear_and_lag() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let a = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut rx = viewer(&service, &a, "s", false, (80, 24)).await;
    core.emit(&a, b"\x1b]7501;state=work");
    core.emit(&a, b"ing;title=Build;rev=1\x07");
    let live = next(&mut rx, "terminal_status").await;
    assert_eq!(live["programState"]["state"], "working");
    assert_eq!(live["programState"]["title"], "Build");
    let (initial, _) = lifecycle_frames(&service, &a, None).await;
    assert_eq!(initial["programState"], live["programState"]);
    core.emit(&a, b"\x1b]7501;clear;rev=2\x07");
    assert!(
        next(&mut rx, "terminal_status")
            .await
            .get("programState")
            .is_none()
    );

    // Fill the WS queue before the change, then evict the change from the broadcast ring.
    let mut fast = service.subscribe(&a, None, 100, 80, 24).await.unwrap();
    for _ in 0..100 {
        core.emit(&a, b"x");
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while rx.len() < 64 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    core.emit(&a, b"\x1b]7501;state=done;rev=3\x07");
    for _ in 0..400 {
        core.emit(&a, b"y");
    }
    core.emit(&a, b"FIN");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(TerminalEvent::Output { data, .. }) = fast.events.recv().await
                && data.as_slice() == b"FIN"
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        next(&mut rx, "terminal_status").await["programState"]["state"],
        "done"
    );
}

#[tokio::test]
async fn reconnect_outlasts_four_unavailable_attaches() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let a = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut rx = viewer(&service, &a, "s", false, (80, 24)).await;
    core.refuse_next_attaches(4);
    core.drop_clients();
    assert_eq!(
        next(&mut rx, "terminal_exited").await["reason"],
        "core_disconnected"
    );
    assert_eq!(next(&mut rx, "terminal_output").await["reset"], true);
    assert_eq!(
        core.log()
            .iter()
            .filter(|line| line.starts_with("attach refused"))
            .count(),
        4
    );
}

#[tokio::test]
async fn a_legacy_attach_without_notifications_cannot_settle_a_recovery_resize() {
    let core = FakeCore::start(vec![]).await;
    core.decline_resize_notifications();
    let service = resize_test_service(&core);
    let a = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut rx = viewer(&service, &a, "legacy", true, (80, 24)).await;
    service.resize(&a, 80, 24).await.unwrap();
    service.write(&a, b"barrier").await.unwrap();
    next(&mut rx, "terminal_output").await;
    assert!(core.log().contains(&format!("resize {a} 80x24")));
    assert!(!core.log().contains(&format!("size_control {a}")));
}

#[tokio::test]
async fn lost_core_retries_failed_hellos_then_stops_at_six() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let a = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut rx = viewer(&service, &a, "s", false, (80, 24)).await;
    core.refuse_next_hellos(2);
    core.refuse_attach(true);
    core.drop_clients();
    next(&mut rx, "terminal_exited").await;
    let failure = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
        .0
        .into_json_value();
    assert_eq!(failure["type"], "error");
    assert_eq!(
        core.log()
            .iter()
            .filter(|line| line.starts_with("attach refused"))
            .count(),
        4
    );
    assert!(rx.recv().await.is_none());
}
