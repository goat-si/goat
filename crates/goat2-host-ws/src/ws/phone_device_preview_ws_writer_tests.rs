// discipline-allow: test-no-duplicate-sibling-file split from phone_device_preview_ws_tests.rs to stay under the 1000-line test file ceiling
use super::*;

#[tokio::test]
async fn device_stream_flushes_held_inputs_on_upstream_error_and_mid_swipe_disconnect() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let mut h = spawn_ws_harness(Some(fence), None).await;

    // 1. Mid-swipe client disconnect must preempt the long swipe immediately and flush owed touch end.
    let ios_req = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=SIM-SWIPE&hostId=local&platform=ios",
        "owner",
    );
    let (mut ios_ws, _) = tokio_tungstenite::connect_async(ios_req)
        .await
        .expect("connect ios device-stream");
    let _ = next_text_json(&mut ios_ws).await; // screen
    let _ = next_text_json(&mut ios_ws).await; // input

    // Also hold a key before starting a 4-second swipe.
    ios_ws
        .send(TungMsg::Text(
            r#"{"type":"key","phase":"down","usage":4}"#.into(),
        ))
        .await
        .expect("key down");
    let key_down = tokio::time::timeout(Duration::from_secs(2), h.upstream_ws_rx.recv())
        .await
        .expect("key down upstream")
        .expect("msg");
    assert!(matches!(key_down, UpstreamWsMsg::Binary(ref b) if b[0] == 0x06));

    ios_ws
        .send(TungMsg::Text(
            r#"{"type":"swipe","x1":0.1,"y1":0.2,"x2":0.9,"y2":0.8,"durationMs":4000}"#.into(),
        ))
        .await
        .expect("swipe");
    // Wait for swipe begin to reach upstream, then immediately disconnect client mid-swipe!
    let swipe_begin = tokio::time::timeout(Duration::from_secs(2), h.upstream_ws_rx.recv())
        .await
        .expect("swipe begin upstream")
        .expect("msg");
    assert!(
        matches!(swipe_begin, UpstreamWsMsg::Binary(ref b) if b[0] == 0x03 && std::str::from_utf8(&b[1..]).unwrap_or("").contains("\"begin\"")),
        "expected swipe begin, got {swipe_begin:?}"
    );
    let disconnect_at = tokio::time::Instant::now();
    drop(ios_ws);

    // Both touch "end" and key "up" MUST be flushed promptly (<1s, NOT waiting 4s for swipe to finish!).
    let mut saw_touch_end = false;
    let mut saw_key_up = false;
    let flush_res = tokio::time::timeout(Duration::from_millis(1200), async {
        while !(saw_touch_end && saw_key_up) {
            let Some(msg) = h.upstream_ws_rx.recv().await else {
                break;
            };
            if let UpstreamWsMsg::Binary(b) = msg {
                let payload = std::str::from_utf8(&b[1..]).unwrap_or("");
                if b[0] == 0x03 && payload.contains("\"end\"") {
                    saw_touch_end = true;
                }
                if b[0] == 0x06 && payload.contains("\"up\"") && payload.contains("4") {
                    saw_key_up = true;
                }
            }
        }
    })
    .await;
    assert!(
        flush_res.is_ok() && saw_touch_end && saw_key_up,
        "mid-swipe disconnect must flush touch end ({saw_touch_end}) and held key up ({saw_key_up}) promptly (elapsed {:?})",
        disconnect_at.elapsed()
    );
}

#[tokio::test]
async fn device_stream_drops_stale_frames_under_backpressure_without_blocking_input() {
    // Dedicated mock upstream that pushes a burst of JPEG frames on demand and records client inputs.
    let tmp = tempfile::tempdir().expect("tempdir");
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(OWNER.0, OWNER.1);
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let (up_in_tx, mut up_in_rx) = mpsc::unbounded_channel::<UpstreamWsMsg>();
    let (blast_tx, blast_rx) = oneshot::channel::<()>();
    let blast_rx = Arc::new(Mutex::new(Some(blast_rx)));
    let blast_done = Arc::new(Notify::new());
    let blast_done_srv = blast_done.clone();

    let mock_upstream = Router::new()
        .route(
            "/api/device-hub/vendor/serve-sim/helper/ws",
            get(move |ws: WebSocketUpgrade| {
                let up_in_tx = up_in_tx.clone();
                let blast_rx = blast_rx.clone();
                let blast_done = blast_done_srv.clone();
                async move {
                    ws.on_upgrade(move |socket: WebSocket| async move {
                        let (mut tx, mut rx) = socket.split();
                        let reader = tokio::spawn(async move {
                            while let Some(Ok(msg)) = rx.next().await {
                                match msg {
                                    AxumWsMsg::Binary(b) => {
                                        let _ = up_in_tx.send(UpstreamWsMsg::Binary(b.to_vec()));
                                    }
                                    AxumWsMsg::Text(t) => {
                                        let _ = up_in_tx.send(UpstreamWsMsg::Text(t.to_string()));
                                    }
                                    AxumWsMsg::Close(_) => break,
                                    _ => {}
                                }
                            }
                        });
                        let _ = tx.send(AxumWsMsg::Binary(vec![0x83u8].into())).await;
                        let rx = blast_rx.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                        // Blast 80 large 64 KiB synthetic JPEG frames (~5.1 MB) to backpressure slow client.
                        for idx in 0..80u8 {
                            let mut jpg = vec![0xFFu8, 0xD8, 0xFF, 0xE0, idx];
                            jpg.resize(64 * 1024, idx);
                            if tx.send(AxumWsMsg::Binary(jpg.into())).await.is_err() {
                                break;
                            }
                        }
                        blast_done.notify_one();
                        let _ = reader.await;
                    })
                }
            }),
        )
        .fallback(any(|| async { StatusCode::OK }));
    let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_port = up_listener.local_addr().unwrap().port();
    let _up_srv = AbortOnDrop(tokio::spawn(async move {
        let _ = axum::serve(up_listener, mock_upstream).await;
    }));

    let base = NullWsHost::open(&tmp, None);
    let assets = Arc::new(AssetService::new(
        tmp.path().to_path_buf(),
        base.store(),
        None,
    ));
    let host: Arc<dyn WsHost> = Arc::new(WsTestHost {
        base,
        live_access: Some(fence),
        recorded_inputs: Arc::default(),
        scoped_ticket_seen: Arc::default(),
        inflight_gate: None,
    });
    let gate = PhoneGate::default();
    let services = PhoneServices {
        assets: Some(assets),
        account_data_dir: Some(tmp.path().to_path_buf()),
        host_bound_port: Some(up_port),
        ..PhoneServices::default()
    };
    let clients = [("owner", client(OWNER.0, OWNER.1, false))]
        .into_iter()
        .collect();
    let phone_app = phone_router_with_services(host, phones, gate, WsOptions::default(), services);
    let (phone_addr, phone_srv) =
        serve_phone_router(with_test_phones(phone_app, clients, "owner")).await;
    let _phone_srv = AbortOnDrop(phone_srv);

    let req = ws_request(
        phone_addr,
        "/ws/device-stream?device=SIM-BP&hostId=local&platform=ios",
        "owner",
    );
    let (mut client_ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect device-stream");
    let admitted = next_text_json(&mut client_ws).await;
    assert_eq!(admitted["type"], "input");

    // Stop reading client_ws completely while upstream blasts 80 x 64 KiB frames!
    let _ = blast_tx.send(());
    tokio::time::timeout(Duration::from_secs(3), blast_done.notified())
        .await
        .expect("upstream frame blast must be drained with frame-drop backpressure rather than stalling");

    // Client input sent while frames were backpressured MUST reach upstream immediately!
    client_ws
        .send(TungMsg::Text(
            r#"{"type":"touch","phase":"begin","x":0.5,"y":0.5}"#.into(),
        ))
        .await
        .expect("send touch");
    let touch_msg = tokio::time::timeout(Duration::from_secs(2), up_in_rx.recv())
        .await
        .expect("touch input must not be blocked by slow frame drain")
        .expect("touch msg");
    assert!(matches!(touch_msg, UpstreamWsMsg::Binary(ref b) if b[0] == 0x03));

    // Resume reading client_ws: stale intermediate frames should have been dropped (< 80 frames)
    // and the latest frame (idx 79) must arrive!
    let mut frames_received = 0usize;
    let mut saw_latest = false;
    use base64::Engine as _;
    while let Ok(Some(Ok(TungMsg::Text(t)))) =
        tokio::time::timeout(Duration::from_millis(300), client_ws.next()).await
    {
        let v: Value = serde_json::from_str(&t).unwrap();
        if v["type"] == "frame" {
            frames_received += 1;
            if let Some(b64) = v["data"].as_str()
                && let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64)
                && raw.get(4) == Some(&79)
            {
                saw_latest = true;
            }
        }
    }
    assert!(
        saw_latest,
        "latest frame (79) must be delivered after backpressure (received {frames_received} frames)"
    );
    assert!(
        frames_received < 40,
        "backpressure must drop stale intermediate frames instead of queuing all 80 (received {frames_received})"
    );
}
