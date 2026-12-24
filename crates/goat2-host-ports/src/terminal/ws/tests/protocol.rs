use super::*;

async fn next(rx: &mut outbox::Receiver, kind: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = rx
                .recv(usize::MAX)
                .await
                .expect("stream ended")
                .0
                .into_json_value(true);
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
    let failure = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
        .await
        .unwrap()
        .unwrap()
        .0
        .into_json_value(true);
    assert_eq!(failure["type"], "error");
    assert_eq!(
        core.log()
            .iter()
            .filter(|line| line.starts_with("attach refused"))
            .count(),
        4
    );
    assert!(rx.recv(usize::MAX).await.is_none());
}

#[tokio::test]
async fn conpty_dec9001_tracking_and_fifo_response_ordering_survive_leases_and_utf8() {
    let core = FakeCore::start(vec![]).await;
    core.enable_size_control();
    let service = resize_test_service(&core);
    let a = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut rx = viewer(&service, &a, "s", false, (80, 24)).await;

    // 1. ConPTY enables win32-input-mode (?9001h) and sends a DECRQM (?9001$p) split across chunks,
    //    interleaved with UTF-8 text containing 0x9B continuation bytes (`せ`, `┛`).
    core.emit(&a, "せ?9001l\x1b[?1004;900".as_bytes());
    core.emit(&a, "1h\x1b[?9001$p┛?9001l".as_bytes());
    let mut observed = String::new();
    while !observed.contains("┛?9001l") {
        let frame = next(&mut rx, "terminal_output").await;
        observed.push_str(frame["data"].as_str().unwrap_or(""));
    }
    let snap = service.dec9001_state(&a).unwrap();
    assert!(snap.win32_input_mode, "expected ?9001h active: {snap:?}");
    assert_eq!(snap.pending_queries, 1, "expected 1 DECRQM query: {snap:?}");

    // 2. Mixed input queued through WS Conn preserves exact FIFO ordering:
    //    user key -> DECRPM response (AUTOMATIC_INPUT) -> win32-input-mode key -> UTF-8 C1 DECRPM -> resize.
    let (tx, mut out_rx) = mpsc::unbounded_channel();
    let (frames_tx, _frames_rx) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames_tx);
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write(
            a.clone(),
            concat!(
                "pre",
                "\x1b[?9001;1$y",
                "\x1b[65;30;97;1;0;1_",
                "\u{009b}?9001;2$y",
                "せ?9001;2$y"
            )
            .as_bytes()
            .to_vec(),
        ),
    );
    queue(&mut conn, &service, &tx, Input::Resize(a.clone(), 100, 30));

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if core.log().contains(&format!("resize {a} 100x30")) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("queued FIFO sequence must finish with resize");

    let relevant: Vec<String> = core
        .log()
        .into_iter()
        .filter(|line| {
            line.starts_with(&format!("input {a} "))
                || line.starts_with(&format!("automatic input {a} "))
                || line == &format!("resize {a} 100x30")
        })
        .collect();
    assert_eq!(
        relevant,
        vec![
            format!("input {a} pre"),
            format!("automatic input {a} \x1b[?9001;1$y"),
            format!("input {a} \x1b[65;30;97;1;0;1_"),
            format!("automatic input {a} \u{009b}?9001;2$y"),
            format!("input {a} せ?9001;2$y"),
            format!("resize {a} 100x30"),
        ],
        "ConPTY DEC 9001 responses and input must preserve exact FIFO ordering"
    );
    assert_eq!(service.dec9001_state(&a).unwrap().pending_queries, 0);

    // 3. With an active collaborative typing lease held by another client, mixed input reports
    //    NotLeaseHolder for UserData WITHOUT dropping the subsequent DEC 9001 DECRPM response.
    let lease = service
        .acquire_typing_lease(
            &a,
            goat2_host_terminal::AcquireTypingLease {
                client_id: "holder-1".into(),
                ttl_ms: 30_000,
                lease_token: None,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        lease,
        goat2_host_terminal::LeaseAcquireResult::Granted { .. }
    ));

    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write(a.clone(), b"blocked\x1b[?9001;1$y".to_vec()),
    );
    let err_frame = tokio::time::timeout(Duration::from_secs(5), out_rx.recv())
        .await
        .expect("expected NotLeaseHolder error frame")
        .expect("channel open")
        .0;
    assert_eq!(err_frame["type"], "error");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let count = core
                .log()
                .iter()
                .filter(|line| line.as_str() == format!("automatic input {a} \x1b[?9001;1$y"))
                .count();
            if count >= 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("lease-exempt DEC 9001 DECRPM response must still be delivered");
    assert!(
        !core
            .log()
            .iter()
            .any(|line| line.as_str() == format!("input {a} blocked")),
        "unleased UserData must not be written while typing lease is active"
    );
}
