//! Wave 18-R Lane R-18A Deliverable 4 E2E tests:
//! Auto-GSB1 S0 Control routing in `NativeClientHandle::send_text`, `send_rpc_request`, and
//! inline `pong`, plus clean UTF-8 text fallback when GSB1 is disabled or not negotiated.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use goat2_mobile_transport::capability::{CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1};
use goat2_mobile_transport::frame::{DecodeLimits, FrameKind, StreamId, decode};
use goat2_mobile_transport::pen::identity::{PenIdentity, encode_b64url};
use goat2_mobile_transport::pen::noise::{PqMode, ResponderHandshake};
use goat2_mobile_transport::pen::stream::StreamRecord;
use goat2_mobile_transport::pen::wire::ChannelTag;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::native_client_ffi::{
    FfiManagedPassthroughMode, FfiManagedSocketCloseEvent, FfiManagedSocketOpenEvent,
    FfiManagedSocketOptions, FfiNativeListenerError, ManagedSocketListener, NativeClientHandle,
    default_native_client_config,
};
use crate::pen_transport_ffi::{PenChannel, PenOpenOptions, PenPqMode};
use crate::rpc_ffi::FfiRpcRequestSpec;

#[derive(Debug)]
enum ServerReceivedFrame {
    Text(String),
    Binary(Vec<u8>),
}

/// Minimal real in-process Pen Noise IK + Inner WebSocket server for proving end-to-end GSB1
/// negotiation & `NativeClientHandle::send_text` auto-routing vs UTF-8 text fallback.
struct LoopbackPenWsServer {
    addr: String,
    node: PenIdentity,
    received: Arc<Mutex<Vec<ServerReceivedFrame>>>,
    _rt: tokio::runtime::Runtime,
}

/// The next binary message. As a relay does, it answers the ping of a link, which can come at any time once an app is in
/// front.
async fn next_binary(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) -> Option<Vec<u8>> {
    loop {
        match ws.next().await? {
            Ok(WsMessage::Binary(b)) => return Some(b.to_vec()),
            Ok(WsMessage::Text(t)) if t.as_str() == "ping" => {
                ws.send(WsMessage::Text("pong".into())).await.ok()?;
            }
            _ => return None,
        }
    }
}

impl LoopbackPenWsServer {
    fn start(grant_schema_binary: bool, send_ping_after_grant: bool) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test tokio rt");
        let node = PenIdentity::generate().expect("node identity");
        let node_for_task = PenIdentity::from_seeds(*node.sign_seed(), *node.noise_priv())
            .expect("clone node identity");
        let listener = rt
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr").to_string();
        let received = Arc::new(Mutex::new(Vec::new()));
        let rec_task = Arc::clone(&received);

        rt.spawn(async move {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let Ok(mut outer_ws) = tokio_tungstenite::accept_async(tcp).await else {
                return;
            };
            let Some(msg1) = next_binary(&mut outer_ws).await else {
                return;
            };
            let Ok(hs) = ResponderHandshake::read_message1(
                ChannelTag::Release,
                &node_for_task,
                &node_for_task.node_id(),
                &msg1,
                PqMode::Off,
            ) else {
                return;
            };
            let mut eph = [0u8; 32];
            let _ = getrandom::fill(&mut eph);
            let Ok((msg2, pending)) = hs.write_message2(None, eph, None) else {
                return;
            };
            if outer_ws.send(WsMessage::Binary(msg2.into())).await.is_err() {
                return;
            }
            let Some(confirm) = next_binary(&mut outer_ws).await else {
                return;
            };
            let Ok(session) = pending.confirm(&[&confirm]) else {
                return;
            };

            let (server_io, bridge_io) = tokio::io::duplex(256 * 1024);
            let (mut outer_sink, mut outer_stream) = outer_ws.split();
            let (mut bridge_rd, mut bridge_wr) = tokio::io::split(bridge_io);
            let mut send_cipher = session.send;
            let mut recv_cipher = session.recv;

            let splice_task = tokio::spawn(async move {
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    tokio::select! {
                        incoming = outer_stream.next() => {
                            let ct = match incoming {
                                Some(Ok(WsMessage::Binary(ct))) => ct,
                                // A relay answers the ping of a link, which comes at once when the app is in front.
                                Some(Ok(WsMessage::Text(t))) if t.as_str() == "ping" => {
                                    if outer_sink.send(WsMessage::Text("pong".into())).await.is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                _ => break,
                            };
                            let Ok(pt) = recv_cipher.decrypt_record(&ct) else {
                                break;
                            };
                            let Ok(rec) = StreamRecord::decode(&pt) else {
                                break;
                            };
                            match rec {
                                StreamRecord::Data(data) => {
                                    if bridge_wr.write_all(&data).await.is_err() {
                                        break;
                                    }
                                    if let Ok(credit_pt) = StreamRecord::Credit(data.len() as u32).encode()
                                        && let Ok(credit_ct) = send_cipher.encrypt_record(&credit_pt)
                                    {
                                        let _ = outer_sink.send(WsMessage::Binary(credit_ct.into())).await;
                                    }
                                }
                                StreamRecord::Credit(_) => {}
                                StreamRecord::Fin => break,
                            }
                        }
                        n = bridge_rd.read(&mut buf) => {
                            let Ok(n) = n else { break; };
                            if n == 0 { break; }
                            let Ok(data_pt) = StreamRecord::Data(buf[..n].to_vec()).encode() else {
                                break;
                            };
                            let Ok(data_ct) = send_cipher.encrypt_record(&data_pt) else {
                                break;
                            };
                            if outer_sink.send(WsMessage::Binary(data_ct.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });

            let Ok(mut inner_ws) = tokio_tungstenite::accept_async(server_io).await else {
                splice_task.abort();
                return;
            };

            while let Some(Ok(msg)) = inner_ws.next().await {
                match msg {
                    WsMessage::Text(text) => {
                        let s = text.to_string();
                        rec_task
                            .lock()
                            .expect("rec lock")
                            .push(ServerReceivedFrame::Text(s.clone()));
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s)
                            && v["type"] == "transport_negotiate"
                            && let Some(req_id) = v["reqId"].as_str()
                        {
                            let offered_sb = v["offer"].as_array().is_some_and(|arr| {
                                arr.iter()
                                    .any(|t| t.as_str() == Some(CODEC_SCHEMA_BINARY_V1))
                            });
                            let mut granted = vec![goat2_contracts::CLIENT_WS_ZSTD_CAP];
                            let offered_ping = v["offer"].as_array().is_some_and(|arr| {
                                arr.iter()
                                    .any(|t| t.as_str() == Some(goat2_contracts::CLIENT_PING_CAP))
                            });
                            if offered_ping {
                                granted.push(goat2_contracts::CLIENT_PING_CAP);
                            }
                            if grant_schema_binary && offered_sb {
                                granted.push(CODEC_SCHEMA_BINARY_V1);
                                granted.push(FLOW_CREDIT_WINDOW_V1);
                            }
                            let reply = json!({
                                "type": "transport_negotiated",
                                "reqId": req_id,
                                "granted": granted
                            })
                            .to_string();
                            let _ = inner_ws.send(WsMessage::Text(reply.into())).await;
                            if send_ping_after_grant {
                                let ping = json!({
                                    "type": "ping",
                                    "at": "2026-12-21T12:00:00Z"
                                })
                                .to_string();
                                let _ = inner_ws.send(WsMessage::Text(ping.into())).await;
                            }
                        }
                    }
                    WsMessage::Binary(bin) => {
                        rec_task
                            .lock()
                            .expect("rec lock")
                            .push(ServerReceivedFrame::Binary(bin.to_vec()));
                    }
                    WsMessage::Close(_) => break,
                    _ => {}
                }
            }
            splice_task.abort();
        });

        Self {
            addr,
            node,
            received,
            _rt: rt,
        }
    }

    fn wait_for_frames(&self, min_count: usize, timeout: Duration) -> Vec<ServerReceivedFrame> {
        let deadline = Instant::now() + timeout;
        loop {
            let guard = self.received.lock().expect("rec lock");
            if guard.len() >= min_count || Instant::now() >= deadline {
                return guard
                    .iter()
                    .map(|f| match f {
                        ServerReceivedFrame::Text(s) => ServerReceivedFrame::Text(s.clone()),
                        ServerReceivedFrame::Binary(b) => ServerReceivedFrame::Binary(b.clone()),
                    })
                    .collect();
            }
            drop(guard);
            // discipline-allow: test-fixed-sleep bounded poll waiting for loopback TCP frame arrival
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct OpenAndGrantWaiter {
    opened_tx: Mutex<Option<mpsc::Sender<()>>>,
    granted_tx: Mutex<Option<mpsc::Sender<()>>>,
}

impl ManagedSocketListener for OpenAndGrantWaiter {
    fn on_open(&self, _event: FfiManagedSocketOpenEvent) -> Result<(), FfiNativeListenerError> {
        if let Some(tx) = self.opened_tx.lock().expect("lock").take() {
            let _ = tx.send(());
        }
        Ok(())
    }

    fn on_close(&self, _event: FfiManagedSocketCloseEvent) -> Result<(), FfiNativeListenerError> {
        Ok(())
    }

    fn on_passthrough_frame(
        &self,
        frame: crate::native_client_ffi::FfiManagedPassthroughFrame,
    ) -> Result<(), FfiNativeListenerError> {
        if frame.frame_type == "transport_negotiated"
            && let Some(tx) = self.granted_tx.lock().expect("lock").take()
        {
            let _ = tx.send(());
        }
        Ok(())
    }
}

fn open_options_for(
    socket_id: &str,
    phone: &PenIdentity,
    server: &LoopbackPenWsServer,
) -> PenOpenOptions {
    PenOpenOptions {
        socket_id: socket_id.into(),
        generation: 1,
        node_id: server.node.node_id(),
        remote_noise_pub_b64: server.node.noise_pub_b64(),
        relays: vec![],
        fallback_relays: vec![],
        direct: vec![server.addr.clone()],
        service: "goat".into(),
        ws_path: "/ws/client".into(),
        local_noise_key_b64: encode_b64url(phone.noise_priv()),
        local_sign_key_b64: encode_b64url(phone.sign_seed()),
        timeout_ms: 5_000,
    }
}

#[test]
fn r18a_send_text_auto_routes_gsb1_when_negotiated_and_falls_back_to_utf8_text() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("gsb1.sqlite");
    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.pen_transport.channel = PenChannel::Release;
    cfg.pen_transport.pq_mode = PenPqMode::Off;
    cfg.pen_transport.allow_loopback_direct = true;
    cfg.pen_transport.enforce_relay_allowlist = false;
    assert!(
        !cfg.include_schema_binary,
        "default include_schema_binary must stay opt-in false"
    );

    let handle = NativeClientHandle::new(cfg).expect("new handle");
    let phone = PenIdentity::generate().expect("phone identity");

    // ---- Case 1: `include_schema_binary: true` + server GRANTS GSB1 ----
    let gsb1_server = LoopbackPenWsServer::start(true, true);
    let (open_tx, open_rx) = mpsc::channel();
    let (grant_tx, grant_rx) = mpsc::channel();
    let waiter = Arc::new(OpenAndGrantWaiter {
        opened_tx: Mutex::new(Some(open_tx)),
        granted_tx: Mutex::new(Some(grant_tx)),
    });
    handle
        .open_managed_socket_with_options(
            "env-gsb1".into(),
            open_options_for("sock-gsb1", &phone, &gsb1_server),
            FfiManagedSocketOptions {
                include_schema_binary: true,
                passthrough_mode: FfiManagedPassthroughMode::UnhandledOnly,
                auto_reply_ping: true,
            },
            Some(waiter),
            1_000,
        )
        .expect("open gsb1 socket");

    open_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("gsb1 socket opened");
    grant_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("gsb1 grant observed");

    let info = handle
        .managed_socket_info("sock-gsb1".into())
        .expect("info")
        .expect("present");
    assert!(info.include_schema_binary);

    // Send eligible S0 control frame via `NativeClientHandle::send_text` -> MUST arrive as GSB1 binary!
    let sub_json = r#"{"type":"subscribe_cards","subId":"sub-gsb1"}"#.to_owned();
    handle
        .send_text("sock-gsb1".into(), sub_json.clone())
        .expect("send_text gsb1");

    // Send an RPC via `send_rpc_request(send_via_pen: true)` -> MUST also route through GSB1!
    let _rpc = handle
        .send_rpc_request(
            FfiRpcRequestSpec {
                environment_id: "env-gsb1".into(),
                method: "list_projects".into(),
                params_json: "{}".into(),
                timeout_ms: Some(5_000),
            },
            "sock-gsb1".into(),
            info.attachment_epoch,
            None,
            true,
            1_100,
        )
        .expect("send_rpc_request gsb1");

    // Ineligible `transport_negotiate` frame MUST remain UTF-8 text even after GSB1 grant!
    let ineligible_neg = r#"{"type":"transport_negotiate","reqId":"noop","offer":[]}"#.to_owned();
    handle
        .send_text("sock-gsb1".into(), ineligible_neg.clone())
        .expect("send_text ineligible negotiate");

    let frames = gsb1_server.wait_for_frames(5, Duration::from_secs(5));
    let mut decoded_gsb1 = Vec::new();
    let mut text_frames = Vec::new();
    for frame in &frames {
        match frame {
            ServerReceivedFrame::Binary(bytes) => {
                assert!(
                    bytes.len() >= 20 && &bytes[0..4] == b"GSB1",
                    "binary frame must carry GSB1 magic"
                );
                let sb = decode(bytes, DecodeLimits::new(false)).expect("decode GSB1");
                assert_eq!(sb.stream, StreamId::Control);
                if let FrameKind::Data(payload) = sb.kind {
                    decoded_gsb1.push(payload);
                }
            }
            ServerReceivedFrame::Text(s) => text_frames.push(s.clone()),
        }
    }
    assert!(
        decoded_gsb1.iter().any(|p| p == &sub_json),
        "send_text must auto-route subscribe_cards over GSB1 S0 Control: gsb1={decoded_gsb1:?}, text={text_frames:?}"
    );
    assert!(
        decoded_gsb1.iter().any(|p| p.contains("list_projects")),
        "send_rpc_request must auto-route over GSB1 S0 Control: {decoded_gsb1:?}"
    );
    assert!(
        decoded_gsb1.iter().any(|p| p.contains("\"type\":\"pong\"")),
        "inline pong must auto-route over GSB1 S0 Control: {decoded_gsb1:?}"
    );
    assert!(
        text_frames.iter().any(|t| t == &ineligible_neg),
        "transport_negotiate must stay UTF-8 text: {text_frames:?}"
    );

    // ---- Case 2: `include_schema_binary: true`, server REFUSES GSB1 -> clean UTF-8 text fallback ----
    let fallback_server = LoopbackPenWsServer::start(false, false);
    let (open_tx2, open_rx2) = mpsc::channel();
    let (grant_tx2, grant_rx2) = mpsc::channel();
    let waiter2 = Arc::new(OpenAndGrantWaiter {
        opened_tx: Mutex::new(Some(open_tx2)),
        granted_tx: Mutex::new(Some(grant_tx2)),
    });
    handle
        .open_managed_socket_with_options(
            "env-fallback".into(),
            open_options_for("sock-fallback", &phone, &fallback_server),
            FfiManagedSocketOptions {
                include_schema_binary: true,
                passthrough_mode: FfiManagedPassthroughMode::UnhandledOnly,
                auto_reply_ping: true,
            },
            Some(waiter2),
            2_000,
        )
        .expect("open fallback socket");
    open_rx2
        .recv_timeout(Duration::from_secs(5))
        .expect("fallback socket opened");
    grant_rx2
        .recv_timeout(Duration::from_secs(5))
        .expect("fallback grant observed");
    assert!(
        handle
            .pen_transport()
            .is_client_ping_granted("sock-fallback".into()),
        "a managed socket offers client-ping/1 by itself"
    );
    assert_eq!(
        handle
            .pen_transport()
            .send_client_ping("sock-fallback".into()),
        Ok(1)
    );

    let fallback_msg = r#"{"type":"subscribe_cards","subId":"sub-fallback"}"#.to_owned();
    handle
        .send_text("sock-fallback".into(), fallback_msg.clone())
        .expect("send_text fallback");
    let fb_frames = fallback_server.wait_for_frames(2, Duration::from_secs(5));
    assert!(
        fb_frames
            .iter()
            .all(|f| matches!(f, ServerReceivedFrame::Text(_))),
        "refused GSB1 socket must fall back cleanly to UTF-8 text: {fb_frames:?}"
    );
    assert!(
        fb_frames
            .iter()
            .any(|f| matches!(f, ServerReceivedFrame::Text(s) if s == &fallback_msg))
    );

    // ---- Case 3: default `include_schema_binary: false` -> UTF-8 text even if server supports GSB1 ----
    let optout_server = LoopbackPenWsServer::start(true, false);
    let (open_tx3, open_rx3) = mpsc::channel();
    let (grant_tx3, grant_rx3) = mpsc::channel();
    let waiter3 = Arc::new(OpenAndGrantWaiter {
        opened_tx: Mutex::new(Some(open_tx3)),
        granted_tx: Mutex::new(Some(grant_tx3)),
    });
    handle
        .open_managed_socket_with_options(
            "env-optout".into(),
            open_options_for("sock-optout", &phone, &optout_server),
            FfiManagedSocketOptions {
                include_schema_binary: false,
                passthrough_mode: FfiManagedPassthroughMode::UnhandledOnly,
                auto_reply_ping: true,
            },
            Some(waiter3),
            3_000,
        )
        .expect("open optout socket");
    open_rx3
        .recv_timeout(Duration::from_secs(5))
        .expect("optout socket opened");
    grant_rx3
        .recv_timeout(Duration::from_secs(5))
        .expect("optout grant observed");
    assert!(
        handle
            .pen_transport()
            .is_client_ping_granted("sock-optout".into()),
        "a managed socket offers client-ping/1 by itself"
    );
    assert_eq!(
        handle
            .pen_transport()
            .send_client_ping("sock-optout".into()),
        Ok(1)
    );

    let optout_msg = r#"{"type":"subscribe_cards","subId":"sub-optout"}"#.to_owned();
    handle
        .send_text("sock-optout".into(), optout_msg.clone())
        .expect("send_text optout");
    let oo_frames = optout_server.wait_for_frames(2, Duration::from_secs(5));
    assert!(
        oo_frames
            .iter()
            .all(|f| matches!(f, ServerReceivedFrame::Text(_))),
        "include_schema_binary=false must stay UTF-8 text: {oo_frames:?}"
    );
    assert!(
        oo_frames
            .iter()
            .any(|f| matches!(f, ServerReceivedFrame::Text(s) if s == &optout_msg))
    );

    let rep = handle.shutdown(4_000).expect("shutdown");
    assert!(rep.safe_to_suspend);
}

#[test]
fn r18a_cgate_p1_3_duplicate_open_preserves_live_policy_and_p2_1_unicode_escape_stays_text() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("gsb1_fence.sqlite");
    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.pen_transport.channel = PenChannel::Release;
    cfg.pen_transport.pq_mode = PenPqMode::Off;
    cfg.pen_transport.allow_loopback_direct = true;
    cfg.pen_transport.enforce_relay_allowlist = false;

    let handle = NativeClientHandle::new(cfg).expect("new handle");
    let phone = PenIdentity::generate().expect("phone identity");
    let server = LoopbackPenWsServer::start(true, false);

    let (open_tx, open_rx) = mpsc::channel();
    let (grant_tx, grant_rx) = mpsc::channel();
    let waiter = Arc::new(OpenAndGrantWaiter {
        opened_tx: Mutex::new(Some(open_tx)),
        granted_tx: Mutex::new(Some(grant_tx)),
    });
    handle
        .open_managed_socket_with_options(
            "env-fence".into(),
            open_options_for("sock-fence", &phone, &server),
            FfiManagedSocketOptions {
                include_schema_binary: true,
                passthrough_mode: FfiManagedPassthroughMode::UnhandledOnly,
                auto_reply_ping: true,
            },
            Some(waiter),
            1_000,
        )
        .expect("open live socket");
    open_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("opened");
    grant_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("granted");

    // P1-3: Duplicate open with the SAME `socket_id` and `include_schema_binary: false` must FAIL
    // without clobbering or clearing the live socket's `include_schema_binary: true` policy!
    let dup = handle.open_managed_socket_with_options(
        "env-fence".into(),
        open_options_for("sock-fence", &phone, &server),
        FfiManagedSocketOptions {
            include_schema_binary: false,
            passthrough_mode: FfiManagedPassthroughMode::UnhandledOnly,
            auto_reply_ping: true,
        },
        None,
        1_050,
    );
    assert!(dup.is_err(), "duplicate socket_id open must fail");

    // Live socket MUST STILL auto-route eligible control frames over GSB1 binary!
    let live_msg = r#"{"type":"subscribe_cards","subId":"after-dup"}"#.to_owned();
    handle
        .send_text("sock-fence".into(), live_msg.clone())
        .expect("send_text after duplicate open");

    // P2-1: Unicode-escaped `transport\u005fnegotiate` MUST NOT bypass the exclusion check!
    let escaped_neg = r#"{"type":"transport\u005fnegotiate","reqId":"esc","offer":[]}"#.to_owned();
    handle
        .send_text("sock-fence".into(), escaped_neg.clone())
        .expect("send_text unicode escaped negotiate");

    let frames = server.wait_for_frames(3, Duration::from_secs(5));
    let mut gsb1_payloads = Vec::new();
    let mut text_payloads = Vec::new();
    for frame in &frames {
        match frame {
            ServerReceivedFrame::Binary(bytes) => {
                let sb = decode(bytes, DecodeLimits::new(false)).expect("decode GSB1");
                if let FrameKind::Data(payload) = sb.kind {
                    gsb1_payloads.push(payload);
                }
            }
            ServerReceivedFrame::Text(s) => text_payloads.push(s.clone()),
        }
    }
    assert!(
        gsb1_payloads.iter().any(|p| p == &live_msg),
        "duplicate open must NOT clobber live GSB1 policy: gsb1={gsb1_payloads:?}, text={text_payloads:?}"
    );
    assert!(
        text_payloads.iter().any(|t| t == &escaped_neg),
        "unicode-escaped transport_negotiate must stay UTF-8 text: gsb1={gsb1_payloads:?}, text={text_payloads:?}"
    );

    let rep = handle.shutdown(4_000).expect("shutdown");
    assert!(rep.safe_to_suspend);
}

#[test]
fn r18a_cgate_p1_3_token_fence_prevents_stale_close_from_clearing_reused_socket_policy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("policy_token.sqlite");
    let inner = crate::native_client_ffi::pipeline::MegazordInner::new(
        default_native_client_config(conv_path.to_string_lossy().into_owned()),
    )
    .expect("inner");

    let tok1 = inner.next_stream_epoch();
    let tok2 = inner.next_stream_epoch();
    assert!(tok2 > tok1);

    {
        let mut rt = inner.lock_runtime().expect("rt");
        assert!(rt.record_managed_socket_policy_if_absent("sock-reuse".into(), tok1, true, false));
        // Duplicate open attempt must be rejected without clobbering tok1's policy.
        assert!(!rt.record_managed_socket_policy_if_absent(
            "sock-reuse".into(),
            tok2,
            false,
            false
        ));
        assert_eq!(rt.managed_socket_policy("sock-reuse"), Some((true, false)));

        // Newer incarnation supersedes via `upsert_managed_socket_policy_fenced`.
        rt.upsert_managed_socket_policy_fenced("sock-reuse".into(), tok2, true, false);
        // Delayed `on_close` from older `tok1` MUST NOT clear `tok2`'s live policy!
        rt.clear_managed_socket_policy_if_token("sock-reuse", tok1);
        assert_eq!(
            rt.managed_socket_policy("sock-reuse"),
            Some((true, false)),
            "stale close token must not clear newer socket incarnation's policy"
        );
        // Matching `tok2` close clears cleanly.
        rt.clear_managed_socket_policy_if_token("sock-reuse", tok2);
        assert_eq!(rt.managed_socket_policy("sock-reuse"), None);
    }
}
