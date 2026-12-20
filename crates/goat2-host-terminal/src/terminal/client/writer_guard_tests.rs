use super::*;
use tokio::io::AsyncReadExt;

/// C4 fresh review R3 P1: a frame whose own write began before the brain deadline and finished
/// after it (the socket was not writable) cannot be called back: the send reports LateWrite
/// (it may have taken effect), never success and never "nothing done".
#[tokio::test]
async fn a_frame_whose_own_write_outlasts_the_brain_deadline_is_reported_late() {
    use goat2_engine_api::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
    let (mut reader, writer_half) = tokio::io::duplex(64);
    let client = test_client(writer_half);
    let soon = BrainDeadline {
        until: std::time::Instant::now() + std::time::Duration::from_millis(200),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    let big = vec![b'L'; 256];
    let sending = {
        let client = client.clone();
        tokio::spawn(
            CALL_BRAIN_DEADLINE.scope(soon, async move { client.send_input(1, &big).await }),
        )
    };
    // The writer starts the frame (the pipe takes 64 bytes), then waits past the deadline.
    let mut first = [0u8; 1];
    reader.read_exact(&mut first).await.unwrap();
    // discipline-allow: test-fixed-sleep moved unchanged from terminal/client.rs
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let mut rest = vec![0u8; 256];
    reader.read_exact(&mut rest).await.unwrap();
    assert!(matches!(sending.await.unwrap(), Err(HcError::LateWrite)));
}

/// A client whose writer is the real one on \`write\` (no reader: nothing answers).
fn test_client<W: AsyncWriteExt + Unpin + Send + 'static>(write: W) -> HcClient {
    let (out, out_rx) = mpsc::channel::<OutboundFrame>(16);
    let inner = Arc::new(Inner {
        out,
        state: Mutex::new(State::default()),
        next_id: AtomicU64::new(1),
        closed: AtomicBool::new(false),
        features: Features::default(),
        server_version: Some(super::super::HC_PINNED_VERSION.to_owned()),
        version_status: HcVersionStatus::Matched {
            version: super::super::HC_PINNED_VERSION.to_owned(),
        },
    });
    let writer = spawn_writer(write, out_rx, None);
    let reader = tokio::spawn(async {});
    HcClient {
        inner,
        _tasks: Arc::new(Tasks {
            reader: reader.abort_handle(),
            writer: writer.abort_handle(),
        }),
    }
}

/// C4 fresh review R2 P1: input sent inside an MCP call of the Pool's main bot is written only
/// before the call's brain deadline. Queued behind a blocked frame while the deadline passes,
/// the writer skips it and the send reports BrainDeadline (never taken for sent); past the
/// deadline it is refused unsent; within it, it is written.
#[tokio::test]
async fn input_of_a_gated_call_is_never_written_after_its_brain_deadline() {
    use goat2_engine_api::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
    let (mut reader, writer_half) = tokio::io::duplex(64);
    let client = test_client(writer_half);
    // An unguarded 256-byte frame fills the 64-byte pipe and parks the writer.
    let blocking = vec![b'A'; 256];
    client.send_frame(1, frame::DATA, &blocking).await.unwrap();
    let mut first = [0u8; 1];
    reader.read_exact(&mut first).await.unwrap();

    let soon = BrainDeadline {
        until: std::time::Instant::now() + std::time::Duration::from_millis(200),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    let queued = {
        let client = client.clone();
        tokio::spawn(CALL_BRAIN_DEADLINE.scope(soon, async move {
            client.send_input(1, b"STALE_INPUT").await
        }))
    };
    // The deadline passes while the input waits behind the blocked frame.
    // discipline-allow: test-fixed-sleep moved unchanged from terminal/client.rs
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let mut drained = vec![0u8; 255];
    reader.read_exact(&mut drained).await.unwrap();
    assert!(matches!(queued.await.unwrap(), Err(HcError::BrainDeadline)));

    let passed = BrainDeadline {
        until: std::time::Instant::now() + std::time::Duration::from_secs(60),
        until_wall_ms: wall_now_ms() - 1,
    };
    let refused = CALL_BRAIN_DEADLINE
        .scope(passed, client.send_input(1, b"LATE_INPUT"))
        .await;
    assert!(
        matches!(refused, Err(HcError::BrainDeadline)),
        "{refused:?}"
    );

    let open = BrainDeadline {
        until: std::time::Instant::now() + std::time::Duration::from_secs(60),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    CALL_BRAIN_DEADLINE
        .scope(open, client.send_input(1, b"FRESH_INPUT"))
        .await
        .unwrap();
    drop(client);
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).await.unwrap();
    let text = String::from_utf8_lossy(&rest);
    assert!(text.contains("FRESH_INPUT"), "{text:?}");
    assert!(
        !text.contains("STALE_INPUT") && !text.contains("LATE_INPUT"),
        "{text:?}"
    );
}

#[tokio::test]
async fn writer_skips_already_queued_frames_after_guard_revokes() {
    // Tiny duplex buffer (64 bytes) so the first large frame blocks write_all while
    // subsequent frames sit already queued in `out_rx`.
    let (mut reader, writer_half) = tokio::io::duplex(64);
    let (tx, rx) = mpsc::channel::<OutboundFrame>(16);
    let handle = spawn_writer(writer_half, rx, None);

    let allowed = Arc::new(AtomicBool::new(true));
    let guard: FrameGuard = {
        let allowed = allowed.clone();
        Arc::new(move || allowed.load(Ordering::Acquire))
    };
    let committed_revoked = Arc::new(AtomicBool::new(false));
    let committed_local = Arc::new(AtomicBool::new(false));

    // Frame 1 (256 bytes) fills the 64-byte duplex pipe and parks the writer inside write_all.
    let blocking_payload = vec![b'A'; 256];
    tx.send(OutboundFrame {
        bytes: blocking_payload.clone(),
        allow: Some(guard.clone()),
        on_sent: None,
        fate: None,
    })
    .await
    .unwrap();
    // Deterministically wait until the writer has started writing Frame 1 into the pipe
    // (1 byte read leaves 63 bytes buffered and 192 bytes of Frame 1 still blocked in write_all).
    let mut first_byte = [0u8; 1];
    reader.read_exact(&mut first_byte).await.unwrap();
    assert_eq!(first_byte[0], b'A');

    // Frame 2 is accepted into HcClient's outbound queue BEFORE revocation.
    let committed_revoked_clone = committed_revoked.clone();
    tx.send(OutboundFrame {
        bytes: b"REVOKED_SECRET_CMD\n".to_vec(),
        allow: Some(guard.clone()),
        on_sent: Some(Box::new(move || {
            committed_revoked_clone.store(true, Ordering::Release);
        })),
        fate: None,
    })
    .await
    .unwrap();
    // Frame 3 (unguarded / local) must still be delivered after revocation.
    let committed_local_clone = committed_local.clone();
    tx.send(OutboundFrame {
        bytes: b"LOCAL_OK\n".to_vec(),
        allow: None,
        on_sent: Some(Box::new(move || {
            committed_local_clone.store(true, Ordering::Release);
        })),
        fate: None,
    })
    .await
    .unwrap();

    // Revoke the peer while Frame 2 is sitting in the outbound writer queue!
    allowed.store(false, Ordering::Release);
    drop(tx);

    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).await.unwrap();
    handle.await.unwrap();

    let mut received = Vec::with_capacity(1 + rest.len());
    received.push(first_byte[0]);
    received.extend_from_slice(&rest);
    assert!(received.starts_with(&blocking_payload));
    let tail = String::from_utf8_lossy(&received[blocking_payload.len()..]);
    assert!(
        !tail.contains("REVOKED_SECRET_CMD"),
        "already-queued frame must be dropped by writer after revocation, got: {tail:?}"
    );
    assert_eq!(tail, "LOCAL_OK\n");
    assert!(
        !committed_revoked.load(Ordering::Acquire),
        "on_sent must not fire for a revoked frame"
    );
    assert!(
        committed_local.load(Ordering::Acquire),
        "on_sent must fire for delivered frames"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn connect_rejects_oversize_hello_line() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("oversize-hello.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 256];
        let _ = stream.read(&mut buf).await;
        let mut oversize = vec![b'a'; 128 * 1024];
        oversize.push(b'\n');
        let _ = stream.write_all(&oversize).await;
    });

    let err = HcClient::connect(&sock).await.unwrap_err();
    server.await.unwrap();
    match err {
        HcError::Protocol(msg) => {
            assert!(
                msg.contains("exceeded") || msg.contains("limit"),
                "expected oversize protocol error, got: {msg}"
            );
        }
        other => panic!("expected HcError::Protocol for oversize hello, got: {other:?}"),
    }
}

#[tokio::test]
async fn dispatch_bounds_early_buffer_prunes_dead_streams_and_shut_clears_early() {
    let (_reader, writer_half) = tokio::io::duplex(64);
    let client = test_client(writer_half);

    // 1. Flooding an unattached channel in state.early must be capped and mark overflow.
    for i in 0..500u32 {
        dispatch(
            &client.inner,
            frame::Frame {
                channel: 99,
                kind: frame::DATA,
                payload: format!("chunk-{i}").into_bytes(),
            },
        );
    }
    {
        let state = client.inner.state.lock().unwrap();
        let early_len = state.early.get(&99).map_or(0, |c| c.events.len());
        assert!(
            early_len <= 256,
            "state.early must bound per-channel buffered frames, got {early_len}"
        );
    }
    let mut rx99 = client.open_stream(99);
    let mut got_overflow_close = false;
    while let Ok(ev) = rx99.try_recv() {
        if let StreamEvent::Closed(v) = ev
            && v.get("reason").and_then(Value::as_str) == Some("early_buffer_overflow")
        {
            got_overflow_close = true;
        }
    }
    assert!(
        got_overflow_close,
        "overflowed early channel must surface early_buffer_overflow close event"
    );

    // 2. Dropping a stream receiver must prune its dead sender on next dispatch and not leak into early.
    let rx42 = client.open_stream(42);
    drop(rx42);
    dispatch(
        &client.inner,
        frame::Frame {
            channel: 42,
            kind: frame::DATA,
            payload: b"after-drop-1".to_vec(),
        },
    );
    dispatch(
        &client.inner,
        frame::Frame {
            channel: 42,
            kind: frame::DATA,
            payload: b"after-drop-2".to_vec(),
        },
    );
    {
        let state = client.inner.state.lock().unwrap();
        assert!(
            !state.streams.contains_key(&42),
            "dead stream sender must be pruned from state.streams"
        );
        assert!(
            !state.early.contains_key(&42),
            "frames for a dropped stream must not re-populate state.early"
        );
    }

    // 3. shut() must clear state.early.
    dispatch(
        &client.inner,
        frame::Frame {
            channel: 77,
            kind: frame::DATA,
            payload: b"orphan-early".to_vec(),
        },
    );
    shut(&client.inner);
    {
        let state = client.inner.state.lock().unwrap();
        assert!(
            state.early.is_empty(),
            "shut() must clear state.early, remaining: {}",
            state.early.len()
        );
        assert!(
            state.dropped_streams.is_empty(),
            "shut() must clear state.dropped_streams"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn connect_times_out_on_stalled_hello() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("stalled-hello.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let (done_tx, done_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        // Hold the connection open without writing a hello reply until the test completes.
        let _ = done_rx.await;
    });

    let err = HcClient::connect_with_timeout(&sock, Duration::from_millis(100))
        .await
        .unwrap_err();
    let _ = done_tx.send(());
    server.await.unwrap();
    match err {
        HcError::Unavailable(msg) => {
            assert!(
                msg.contains("timed out"),
                "expected hello timeout error, got: {msg}"
            );
        }
        other => panic!("expected HcError::Unavailable for stalled hello, got: {other:?}"),
    }
}

#[tokio::test]
async fn dispatch_caps_early_channels_and_bytes_and_open_stream_prunes_dead_senders() {
    let (_reader, writer_half) = tokio::io::duplex(64);
    let client = test_client(writer_half);

    // 1. Byte cap per unattached channel triggers early_buffer_overflow even with few frames.
    for _ in 0..3 {
        dispatch(
            &client.inner,
            frame::Frame {
                channel: 500,
                kind: frame::DATA,
                payload: vec![b'x'; 1024 * 1024],
            },
        );
    }
    let mut rx500 = client.open_stream(500);
    assert!(matches!(
        rx500.try_recv(),
        Ok(StreamEvent::Closed(v))
            if v.get("reason").and_then(Value::as_str) == Some("early_buffer_overflow")
    ));

    // 2. Total unattached channel count is bounded by MAX_EARLY_CHANNELS.
    for ch in 1000..1100u32 {
        dispatch(
            &client.inner,
            frame::Frame {
                channel: ch,
                kind: frame::DATA,
                payload: b"hi".to_vec(),
            },
        );
    }
    {
        let state = client.inner.state.lock().unwrap();
        assert_eq!(state.early.len(), MAX_EARLY_CHANNELS);
    }

    // 3. open_stream prunes previously dropped stream senders even if no frames arrived for them.
    let dead_rx = client.open_stream(10);
    drop(dead_rx);
    let _live_rx = client.open_stream(11);
    {
        let state = client.inner.state.lock().unwrap();
        assert!(!state.streams.contains_key(&10));
        assert!(state.streams.contains_key(&11));
    }
}

#[tokio::test]
async fn connect_stream_handles_hello_rpc_stream_events_and_shutdown_over_duplex() {
    let (client_io, server_io) = tokio::io::duplex(4096);
    let (client_read, client_write) = tokio::io::split(client_io);
    let server = tokio::spawn(async move {
        let (s_read, mut s_write) = tokio::io::split(server_io);
        let mut reader = BufReader::new(s_read);
        let mut hello_line = String::new();
        reader.read_line(&mut hello_line).await.unwrap();
        let hello: Value = serde_json::from_str(&hello_line).unwrap();
        assert_eq!(hello["method"], "hello");
        assert_eq!(hello["params"]["framed"], true);
        assert_eq!(hello["params"]["generation"], PROTOCOL_GENERATION);
        let reply = json!({
            "jsonrpc": "2.0",
            "id": hello["id"],
            "result": {"framed": true, "generation": PROTOCOL_GENERATION}
        });
        s_write
            .write_all(format!("{reply}\n").as_bytes())
            .await
            .unwrap();

        // Read one JSON-RPC call on channel 0, answer it, emit stream frames on channel 7, then close.
        let req = frame::read_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(req.channel, 0);
        assert_eq!(req.kind, frame::DATA);
        let msg: Value = serde_json::from_slice(&req.payload).unwrap();
        assert_eq!(msg["method"], "ping");
        let rpc_reply = json!({"jsonrpc": "2.0", "id": msg["id"], "result": {"pong": true}});
        s_write
            .write_all(&frame::encode(
                0,
                frame::DATA,
                &serde_json::to_vec(&rpc_reply).unwrap(),
            ))
            .await
            .unwrap();
        s_write
            .write_all(&frame::encode(7, frame::DATA, b"hello-win-pipe"))
            .await
            .unwrap();
        s_write
            .write_all(&frame::encode(
                7,
                frame::RESIZE,
                &frame::resize_payload(100, 30),
            ))
            .await
            .unwrap();
        s_write
            .write_all(&frame::encode(
                7,
                frame::CLOSE,
                &serde_json::to_vec(&json!({"reason": "exited", "exit_code": 0})).unwrap(),
            ))
            .await
            .unwrap();
    });

    let (client, hello_result) = HcClient::connect_stream(client_read, client_write)
        .await
        .unwrap();
    assert_eq!(hello_result["framed"], true);
    let mut rx = client.open_stream(7);
    let pong = client.call("ping", json!({})).await.unwrap();
    assert_eq!(pong["pong"], true);
    assert_eq!(
        rx.recv().await,
        Some(StreamEvent::Data(b"hello-win-pipe".to_vec()))
    );
    assert_eq!(
        rx.recv().await,
        Some(StreamEvent::Resize {
            cols: 100,
            rows: 30
        })
    );
    assert_eq!(
        rx.recv().await,
        Some(StreamEvent::Closed(
            json!({"reason": "exited", "exit_code": 0})
        ))
    );
    server.await.unwrap();
    // Once the server drops the stream, the reader calls shut() and marks the client closed.
    let mut waited = 0;
    while !client.is_closed() && waited < 50 {
        // discipline-allow: test-fixed-sleep moved unchanged from terminal/client.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
        waited += 1;
    }
    assert!(client.is_closed());
    assert_eq!(
        client.call("after_close", json!({})).await.unwrap_err(),
        HcError::Closed
    );
}

#[tokio::test]
async fn connect_stream_rejects_oversize_hello_and_times_out_on_stall() {
    // 1. Oversize hello reply over generic stream.
    let (client_io, mut server_io) = tokio::io::duplex(256 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let server = tokio::spawn(async move {
        let mut buf = [0u8; 256];
        let _ = server_io.read(&mut buf).await;
        let mut oversize = vec![b'a'; HELLO_MAX_LINE_BYTES + 128];
        oversize.push(b'\n');
        let _ = server_io.write_all(&oversize).await;
    });
    let err = HcClient::connect_stream(client_read, client_write)
        .await
        .unwrap_err();
    server.await.unwrap();
    assert!(
        matches!(err, HcError::Protocol(ref m) if m.contains("exceeded")),
        "expected oversize protocol error, got {err:?}"
    );

    // 2. Stalled hello reply over generic stream times out.
    let (client_io, _server_io) = tokio::io::duplex(1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let err = HcClient::connect_stream_with_timeout(
        client_read,
        client_write,
        "duplex-test",
        Duration::from_millis(80),
        Duration::from_millis(80),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, HcError::Unavailable(ref m) if m.contains("timed out")),
        "expected timeout unavailable error, got {err:?}"
    );
}

#[tokio::test]
async fn write_error_shuts_down_client_and_fails_pending_rpc_promptly() {
    // Two independent duplex channels simulate a half-dead pipe/socket where the write side
    // fails (BrokenPipe) while the read side remains open and silent.
    let (client_read, mut server_write_kept_open) = tokio::io::duplex(4096);
    let (mut server_read, client_write) = tokio::io::duplex(4096);

    let handshake_server = tokio::spawn(async move {
        let mut reader = BufReader::new(&mut server_read);
        let mut hello_line = String::new();
        reader.read_line(&mut hello_line).await.unwrap();
        let hello: Value = serde_json::from_str(&hello_line).unwrap();
        let reply = json!({
            "jsonrpc": "2.0",
            "id": hello["id"],
            "result": {"framed": true, "generation": PROTOCOL_GENERATION}
        });
        server_write_kept_open
            .write_all(format!("{reply}\n").as_bytes())
            .await
            .unwrap();
        // Drop the read half so subsequent client writes fail immediately with BrokenPipe,
        // while returning the write half so the client's reader task stays open if not aborted.
        drop(server_read);
        server_write_kept_open
    });

    let (client, _) = HcClient::connect_stream(client_read, client_write)
        .await
        .unwrap();
    let _keep_read_open = handshake_server.await.unwrap();
    let mut stream = client.open_stream(42);

    let err = tokio::time::timeout(Duration::from_secs(2), client.call("ping", json!({})))
        .await
        .expect("pending RPC must not hang after write error")
        .unwrap_err();
    assert_eq!(err, HcError::Closed);
    assert!(client.is_closed());
    assert_eq!(
        stream.try_recv().unwrap(),
        StreamEvent::Closed(json!({"reason":"core_disconnected"}))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unix_permission_denied_socket_maps_to_permission_denied() {
    use std::os::unix::fs::PermissionsExt;
    // Root bypasses mode 0o000 checks.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("restricted.sock");
    let _listener = tokio::net::UnixListener::bind(&sock).unwrap();
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();

    let err = HcClient::connect(&sock).await.unwrap_err();
    // Restore permissions so tempdir cleanup succeeds cleanly.
    let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
    assert!(
        matches!(err, HcError::PermissionDenied(_)),
        "expected HcError::PermissionDenied, got {err:?}"
    );
}

#[tokio::test]
async fn hello_handshake_detects_stale_and_matching_hc_versions_without_dropping_connection() {
    // Only an older release is older: numeric order, prefix and suffixes ignored.
    let older =
        |running: &str, expected: &str| evaluate_hc_version(Some(running), expected).is_older();
    assert!(older("0.1.21", "0.1.22"));
    assert!(older("v0.1.9", "0.1.22"), "numeric, not text order");
    assert!(older("0.0.99", "0.1.0"));
    assert!(older("0.1.21-rc.1", "0.1.22"));
    assert!(!older("0.1.22", "0.1.22"));
    assert!(!older("0.1.22-rc.1", "0.1.22"), "same release, not older");
    assert!(!older("0.1.23", "0.1.22"));
    assert!(!older("0.2.0", "0.1.22"));
    assert!(!older("0.1", "0.1.22"), "unparsable is never older");
    assert!(!older("nightly", "0.1.22"));
    assert!(!older("0.1.21.4", "0.1.22"));
    assert!(!evaluate_hc_version(None, "0.1.22").is_older());

    assert_eq!(
        evaluate_hc_version(
            Some(super::super::HC_PINNED_VERSION),
            super::super::HC_PINNED_VERSION
        ),
        HcVersionStatus::Matched {
            version: super::super::HC_PINNED_VERSION.to_owned(),
        }
    );
    assert_eq!(
        evaluate_hc_version(
            Some(&format!("v{}", super::super::HC_PINNED_VERSION)),
            super::super::HC_PINNED_VERSION,
        ),
        HcVersionStatus::Matched {
            version: format!("v{}", super::super::HC_PINNED_VERSION),
        }
    );
    assert_eq!(
        evaluate_hc_version(Some("0.1.21"), super::super::HC_PINNED_VERSION),
        HcVersionStatus::Stale {
            running: "0.1.21".to_owned(),
            expected: super::super::HC_PINNED_VERSION.to_owned(),
        }
    );
    assert_eq!(
        evaluate_hc_version(None, super::super::HC_PINNED_VERSION),
        HcVersionStatus::Unknown {
            expected: super::super::HC_PINNED_VERSION.to_owned(),
        }
    );
    assert_eq!(super::super::HC_PINNED_VERSION, "0.1.23");
    assert!(
        evaluate_hc_version(Some("0.1.22"), super::super::HC_PINNED_VERSION).is_older(),
        "0.1.22 must be recognized as older than bumped HC_PINNED_VERSION 0.1.23"
    );

    let (client_io, server_io) = tokio::io::duplex(4096);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (mut server_read, mut server_write) = tokio::io::split(server_io);
    let server = tokio::spawn(async move {
        let mut reader = BufReader::new(&mut server_read);
        let mut hello_line = String::new();
        reader.read_line(&mut hello_line).await.unwrap();
        let hello: Value = serde_json::from_str(&hello_line).unwrap();
        let reply = json!({
            "jsonrpc": "2.0",
            "id": hello["id"],
            "result": {
                "framed": true,
                "generation": PROTOCOL_GENERATION,
                "version": "0.1.20"
            }
        });
        server_write
            .write_all(format!("{reply}\n").as_bytes())
            .await
            .unwrap();
        // Keep stream open until client finishes checking version status.
        let _ = frame::read_frame(&mut reader).await;
    });

    let (client, _) = HcClient::connect_stream(client_read, client_write)
        .await
        .expect("stale hc version must warn/report rather than failing handshake");
    assert!(!client.is_closed());
    assert_eq!(client.server_version(), Some("0.1.20"));
    assert!(client.version_status().is_stale());
    assert_eq!(
        client.version_status(),
        &HcVersionStatus::Stale {
            running: "0.1.20".to_owned(),
            expected: super::super::HC_PINNED_VERSION.to_owned(),
        }
    );
    drop(client);
    let _ = server.await;
}

#[tokio::test]
async fn send_input_with_fate_distinguishes_guard_refusal_written_and_abort_mid_write_outcome_unknown()
 {
    // 1. Guard revoked while queued behind a blocked frame -> NotWrittenRejected (never written).
    let (mut reader, writer_half) = tokio::io::duplex(64);
    let client = test_client(writer_half);
    let blocking = vec![b'B'; 256];
    client.send_frame(1, frame::DATA, &blocking).await.unwrap();
    let mut first = [0u8; 1];
    reader.read_exact(&mut first).await.unwrap();

    let allowed = Arc::new(AtomicBool::new(true));
    let guard: FrameGuard = {
        let allowed = allowed.clone();
        Arc::new(move || allowed.load(Ordering::Acquire))
    };
    let (fate_tx, fate_rx) = oneshot::channel();
    client
        .send_input_with_fate(1, b"DROPPED_BY_GUARD", Some(guard), move |fate| {
            let _ = fate_tx.send(fate);
        })
        .await
        .unwrap();
    allowed.store(false, Ordering::Release);
    // Drain the blocking frame so writer advances to the queued guarded frame.
    let mut drain = vec![0u8; 255 + 9];
    reader.read_exact(&mut drain).await.unwrap();
    assert_eq!(
        fate_rx.await.unwrap(),
        frame::FrameWriteFate::NotWrittenRejected
    );
    drop(client);

    // 2. Writer task aborted mid-write_all -> Drop guard resolves FrameWriteFate::OutcomeUnknown.
    let (mut reader2, writer_half2) = tokio::io::duplex(64);
    let client2 = test_client(writer_half2);
    let (fate2_tx, fate2_rx) = oneshot::channel();
    let payload = vec![b'X'; 256];
    client2
        .send_input_with_fate(1, &payload, None, move |fate| {
            let _ = fate2_tx.send(fate);
        })
        .await
        .unwrap();
    // Read 1 byte so we prove write_all has started and is blocked mid-frame.
    let mut b1 = [0u8; 1];
    reader2.read_exact(&mut b1).await.unwrap();
    // Dropping the last client handle aborts the writer task mid-write_all!
    drop(client2);
    assert_eq!(
        fate2_rx.await.unwrap(),
        frame::FrameWriteFate::OutcomeUnknown
    );
}

#[cfg(unix)]
#[tokio::test]
async fn automatic_input_is_negotiated_and_facts_are_distinct_from_output() {
    use super::super::fake_core::FakeCore;
    let core = FakeCore::start(vec![]).await;
    let (legacy, _) = HcClient::connect(&core.socket).await.unwrap();
    assert!(matches!(
        legacy.send_frame(1, frame::AUTOMATIC_INPUT, b"reply").await,
        Err(HcError::Protocol(_))
    ));
    core.enable_size_control();
    let (client, _) = HcClient::connect(&core.socket).await.unwrap();
    assert!(client.features().automatic_input && client.features().size_control);
    client
        .send_frame(1, frame::AUTOMATIC_INPUT, b"reply")
        .await
        .unwrap();
    client.call("terminal.list", json!({})).await.unwrap();
    assert!(core.log().iter().any(|s| s.starts_with("automatic input")));
    dispatch(
        &client.inner,
        frame::Frame {
            channel: 2,
            kind: frame::FACTS,
            payload: b"{}".to_vec(),
        },
    );
    assert_eq!(
        client.open_stream(2).try_recv().unwrap(),
        StreamEvent::Facts(b"{}".to_vec())
    );
}

#[tokio::test]
async fn older_core_can_be_adopted_despite_a_partial_or_empty_method_inventory() {
    for methods in [json!([]), json!(["terminal.list", "events.subscribe"])] {
        let (io, peer) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(io);
        let server = tokio::spawn(async move {
            let mut peer = BufReader::new(peer);
            peer.read_line(&mut String::new()).await.unwrap();
            let hello = json!({"jsonrpc":"2.0","id":0,"result":{"version":"0.1.21","generation":1,"framed":true,"methods":methods}});
            peer.write_all(format!("{hello}\n").as_bytes())
                .await
                .unwrap();
            let request = frame::read_frame(&mut peer).await.unwrap().unwrap();
            let msg: Value = serde_json::from_slice(&request.payload).unwrap();
            assert_eq!(msg["method"], "terminal.list");
            let result = json!({"id":msg["id"],"result":{"terminals":[]}});
            peer.write_all(&frame::encode(
                0,
                frame::DATA,
                result.to_string().as_bytes(),
            ))
            .await
            .unwrap();
        });
        let (client, hello) = HcClient::connect_stream(read, write).await.unwrap();
        assert!(client.version_status().is_older());
        if hello["methods"] != json!([]) {
            let err = client.call("terminal.rm", json!({})).await.unwrap_err();
            assert!(matches!(err,HcError::Protocol(msg) if msg.contains("terminal.rm")));
        }
        assert_eq!(
            client.call("terminal.list", json!({})).await.unwrap()["terminals"],
            json!([])
        );
        server.await.unwrap();
    }
}
