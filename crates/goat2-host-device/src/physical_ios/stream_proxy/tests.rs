use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::{WebSocketUpgrade, ws::Message},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as UpMessage;

use super::super::{SidecarWsEndpoint, hevc, revocation};
use super::framing::{
    MAX_CONSECUTIVE_KEYFRAME_REDIALS, OutboundAction, PFWS_HEADER_LEN, PFWS_MAGIC, PFWS_VERSION,
    STREAM_WS_MAX_QUEUED_FRAMES, StreamOutboundQueue, is_ghev_keyframe_bytes,
    unwrap_pfws_video_frame,
};
use super::stream_ws::{stream_socket, stream_socket_with_keyframe_timeout};

#[tokio::test]
async fn stream_socket_flushes_9022_text_before_close_and_preserves_keyframes_under_backpressure() {
    // Upstream fake sidecar WS: sends burst of GHEV deltas, a keyframe, a 9022 JSON text error,
    // and immediately closes. Under cancel-unsafe select!, 9022 or keyframes were dropped!
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let key = hevc::encode_webcodecs_frame(
            1000,
            hevc::WEBCODECS_FLAG_KEYFRAME | hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
            b"key-payload",
        );
        let delta = hevc::encode_webcodecs_frame(2000, 0, &[0xAB; 64 * 1024]);
        ws.send(UpMessage::Binary(key.into())).await.unwrap();
        for _ in 0..16 {
            ws.send(UpMessage::Binary(delta.clone().into()))
                .await
                .unwrap();
        }
        let err_json = r#"{"ok":false,"code":"sensor_conflict_9022","message":"Device camera/media sensor is busy (error 9022); call stop-all-streams"}"#;
        ws.send(UpMessage::Text(err_json.into())).await.unwrap();
        ws.send(UpMessage::Close(None)).await.unwrap();
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let app = Router::new().route(
        "/ws",
        axum::routing::get(move |ws: WebSocketUpgrade| async move {
            ws.on_upgrade(move |socket| async move {
                let (_hub, mut revocations) = revocation::RevocationHub::for_test();
                let mut media_revocations = None;
                stream_socket(
                    socket,
                    SidecarWsEndpoint {
                        url: format!("ws://{upstream_addr}/stream.hevc"),
                        bearer_token: "tok".into(),
                        wifi_host: None,
                        tailnet_port: None,
                    },
                    None,
                    &mut revocations,
                    &mut media_revocations,
                )
                .await;
            })
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(proxy_listener, app).await.unwrap();
    });

    let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{proxy_addr}/ws"))
        .await
        .unwrap();
    // discipline-allow: test-fixed-sleep -- lets upstream push queued frames and Close(9022) before the client drains the WebSocket
    tokio::time::sleep(Duration::from_millis(80)).await;

    let mut saw_keyframe = false;
    let mut saw_9022_text = false;
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(Duration::from_secs(2), client_ws.next()).await
    {
        match msg {
            UpMessage::Binary(b) if is_ghev_keyframe_bytes(&b) => saw_keyframe = true,
            UpMessage::Text(t) if t.contains("sensor_conflict_9022") => saw_9022_text = true,
            UpMessage::Close(_) => break,
            _ => {}
        }
    }
    server.abort();
    let _ = upstream_task.await;
    assert!(saw_keyframe, "keyframe must not be lost under backpressure");
    assert!(
        saw_9022_text,
        "Text(sensor_conflict_9022) immediately followed by Close must be delivered intact"
    );
}

#[test]
fn outbound_queue_preserves_hvcc_param_only_frames_and_bounds_non_ghev_binary() {
    let mut q = StreamOutboundQueue::default();
    let param_only = hevc::encode_webcodecs_frame(
        100,
        hevc::WEBCODECS_FLAG_HAS_PARAM_SETS | hevc::WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED,
        b"hvcc-config",
    );
    let key = hevc::encode_webcodecs_frame(
        200,
        hevc::WEBCODECS_FLAG_KEYFRAME | hevc::WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED,
        b"idr-slice",
    );
    let delta = hevc::encode_webcodecs_frame(300, 0, b"delta");

    q.push_video(param_only.clone().into());
    q.push_video(delta.into());
    // Fresh keyframe must drop stale delta while preserving HAS_PARAM_SETS-only frame.
    q.push_video(key.clone().into());
    assert_eq!(q.video.len(), 2);
    assert!(
        matches!(q.pop_next(), OutboundAction::Send(Message::Binary(b)) if b.as_ref() == param_only.as_slice())
    );
    assert!(
        matches!(q.pop_next(), OutboundAction::Send(Message::Binary(b)) if b.as_ref() == key.as_slice())
    );

    // Non-GHEV binary (e.g. MJPEG) must stay bounded at STREAM_WS_MAX_QUEUED_FRAMES.
    for i in 0..(STREAM_WS_MAX_QUEUED_FRAMES + 10) {
        q.push_video(axum::body::Bytes::from(vec![0xff, 0xd8, i as u8]));
    }
    assert_eq!(q.video.len(), STREAM_WS_MAX_QUEUED_FRAMES);
}

#[tokio::test]
async fn stream_socket_answers_upstream_ping_and_redials_on_awaiting_keyframe_stall() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let upstream_conns = Arc::new(AtomicUsize::new(0));
    let upstream_conns_srv = upstream_conns.clone();
    let saw_upstream_pong = Arc::new(AtomicBool::new(false));
    let saw_upstream_pong_srv = saw_upstream_pong.clone();

    let upstream_task = tokio::spawn(async move {
        // Connection 1: send Ping (verify Pong reply!), then flood > MAX_QUEUED_FRAMES deltas
        // without any keyframe to force awaiting_keyframe stall, then stay silent until redial.
        let (stream1, _) = upstream_listener.accept().await.unwrap();
        upstream_conns_srv.fetch_add(1, Ordering::AcqRel);
        let mut ws1 = tokio_tungstenite::accept_async(stream1).await.unwrap();
        ws1.send(UpMessage::Ping(b"up-ping-1".to_vec().into()))
            .await
            .unwrap();
        if let Ok(Some(Ok(UpMessage::Pong(p)))) =
            tokio::time::timeout(Duration::from_secs(2), ws1.next()).await
            && p.as_ref() == b"up-ping-1"
        {
            saw_upstream_pong_srv.store(true, Ordering::Release);
        }
        // Send a GHEV DISCONTINUITY delta (as emitted by agent-iphone on RecvError::Lagged)
        // followed by plain deltas without any keyframe to enter awaiting_keyframe deterministically.
        let disc_delta = hevc::encode_webcodecs_frame(
            2000,
            hevc::WEBCODECS_FLAG_DISCONTINUITY,
            b"lagged-delta-frame",
        );
        let _ = ws1.send(UpMessage::Binary(disc_delta.into())).await;
        let delta = hevc::encode_webcodecs_frame(2001, 0, b"plain-delta-frame");
        let _ = ws1.send(UpMessage::Binary(delta.into())).await;

        // Connection 2: stream_socket must re-dial automatically after keyframe_stall_timeout
        // and deliver this fresh keyframe to the same client WebSocket.
        let (stream2, _) = tokio::time::timeout(Duration::from_secs(5), upstream_listener.accept())
            .await
            .expect("stream_socket must re-dial upstream on awaiting_keyframe stall")
            .unwrap();
        upstream_conns_srv.fetch_add(1, Ordering::AcqRel);
        let mut ws2 = tokio_tungstenite::accept_async(stream2).await.unwrap();
        let recovered_key = hevc::encode_webcodecs_frame(
            9000,
            hevc::WEBCODECS_FLAG_KEYFRAME | hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
            b"recovered-idr-frame",
        );
        ws2.send(UpMessage::Binary(recovered_key.into()))
            .await
            .unwrap();
        ws2.send(UpMessage::Close(None)).await.unwrap();
        drop(ws1);
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let app = Router::new().route(
        "/ws",
        axum::routing::get(move |ws: WebSocketUpgrade| async move {
            ws.on_upgrade(move |socket| async move {
                let (_hub, mut revocations) = revocation::RevocationHub::for_test();
                let mut media_revocations = None;
                stream_socket_with_keyframe_timeout(
                    socket,
                    SidecarWsEndpoint {
                        url: format!("ws://{upstream_addr}/stream.hevc"),
                        bearer_token: "tok".into(),
                        wifi_host: None,
                        tailnet_port: None,
                    },
                    None,
                    &mut revocations,
                    &mut media_revocations,
                    Duration::from_millis(120),
                )
                .await;
            })
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(proxy_listener, app).await.unwrap();
    });

    let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{proxy_addr}/ws"))
        .await
        .unwrap();

    let mut saw_recovered_idr = false;
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(Duration::from_secs(3), client_ws.next()).await
    {
        match msg {
            UpMessage::Binary(b) if b.ends_with(b"recovered-idr-frame") => {
                saw_recovered_idr = true;
            }
            UpMessage::Close(_) => break,
            _ => {}
        }
    }
    server.abort();
    let _ = upstream_task.await;
    assert!(
        saw_upstream_pong.load(Ordering::Acquire),
        "stream_socket must answer upstream Ping with Pong on up_tx"
    );
    assert_eq!(
        upstream_conns.load(Ordering::Acquire),
        2,
        "stream_socket must transparently re-dial upstream when stuck awaiting_keyframe"
    );
    assert!(
        saw_recovered_idr,
        "client WS must receive the fresh IDR keyframe after upstream re-dial"
    );
}

fn wrap_pfws(version: u8, control_epoch: u64, payload: &[u8]) -> axum::body::Bytes {
    let mut buf = Vec::with_capacity(PFWS_HEADER_LEN + payload.len());
    buf.extend_from_slice(PFWS_MAGIC);
    buf.push(version);
    buf.push(0); // flags
    buf.extend_from_slice(&0u16.to_be_bytes()); // reserved
    buf.extend_from_slice(&control_epoch.to_be_bytes());
    buf.extend_from_slice(payload);
    buf.into()
}

#[test]
fn pfws_v1_unwraps_keyframe_and_delta_drops_malformed_and_preserves_raw_ghev() {
    let key = hevc::encode_webcodecs_frame(
        1000,
        hevc::WEBCODECS_FLAG_KEYFRAME | hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
        b"idr-bytes",
    );
    let delta = hevc::encode_webcodecs_frame(2000, 0, b"delta-bytes");

    let unwrapped_key =
        unwrap_pfws_video_frame(wrap_pfws(PFWS_VERSION, 7, &key)).expect("valid PFWS v1 keyframe");
    assert_eq!(unwrapped_key.as_ref(), key.as_slice());

    let unwrapped_delta =
        unwrap_pfws_video_frame(wrap_pfws(PFWS_VERSION, 7, &delta)).expect("valid PFWS v1 delta");
    assert_eq!(unwrapped_delta.as_ref(), delta.as_slice());

    // Raw GHEV passes through unchanged for backward compatibility.
    let raw = unwrap_pfws_video_frame(axum::body::Bytes::from(key.clone()))
        .expect("raw GHEV passes through");
    assert_eq!(raw.as_ref(), key.as_slice());

    // Malformed / unsupported PFWS headers are dropped cleanly.
    assert!(unwrap_pfws_video_frame(wrap_pfws(2, 7, &key)).is_none());
    assert!(unwrap_pfws_video_frame(wrap_pfws(PFWS_VERSION, 7, b"")).is_none());
    assert!(unwrap_pfws_video_frame(axum::body::Bytes::from_static(b"PFWS\x01\x00")).is_none());
}

#[tokio::test]
async fn outbound_queue_non_ghev_binary_clears_initial_keyframe_wait() {
    let mut q = StreamOutboundQueue::new_awaiting_initial_keyframe();
    assert!(
        q.awaiting_keyframe_deadline(Duration::from_secs(3))
            .is_some()
    );
    let jpeg = axum::body::Bytes::from_static(b"\xff\xd8\xff\xe0mjpeg-frame");
    assert!(q.push_video(jpeg.clone()));
    assert!(
        q.awaiting_keyframe_deadline(Duration::from_secs(3))
            .is_none(),
        "non-GHEV binary frame must clear initial keyframe wait"
    );
    assert!(matches!(
        q.pop_next(),
        OutboundAction::Send(Message::Binary(b)) if b == jpeg
    ));
}

#[tokio::test]
async fn stream_socket_unwraps_pfws_frames_and_bounds_consecutive_silent_keyframe_stalls() {
    // 1. PFWS v1 wrapped frames are unwrapped before forwarding; malformed PFWS v2 dropped.
    let key = hevc::encode_webcodecs_frame(
        1000,
        hevc::WEBCODECS_FLAG_KEYFRAME | hevc::WEBCODECS_FLAG_HAS_PARAM_SETS,
        b"pfws-idr",
    );
    let delta = hevc::encode_webcodecs_frame(2000, 0, b"pfws-delta");
    let pfws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pfws_addr = pfws_listener.local_addr().unwrap();
    let (key_send, delta_send) = (key.clone(), delta.clone());
    let pfws_upstream = tokio::spawn(async move {
        let (stream, _) = pfws_listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        ws.send(UpMessage::Binary(wrap_pfws(2, 1, b"bad-version")))
            .await
            .unwrap();
        ws.send(UpMessage::Binary(wrap_pfws(PFWS_VERSION, 9, &key_send)))
            .await
            .unwrap();
        ws.send(UpMessage::Binary(wrap_pfws(PFWS_VERSION, 9, &delta_send)))
            .await
            .unwrap();
        ws.send(UpMessage::Close(None)).await.unwrap();
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let app = Router::new().route(
        "/ws",
        axum::routing::get(move |ws: WebSocketUpgrade| async move {
            ws.on_upgrade(move |socket| async move {
                let (_hub, mut revocations) = revocation::RevocationHub::for_test();
                let mut media_revocations = None;
                stream_socket(
                    socket,
                    SidecarWsEndpoint {
                        url: format!("ws://{pfws_addr}/stream"),
                        bearer_token: "tok".into(),
                        wifi_host: None,
                        tailnet_port: None,
                    },
                    None,
                    &mut revocations,
                    &mut media_revocations,
                )
                .await;
            })
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(proxy_listener, app).await.unwrap();
    });
    let (mut client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{proxy_addr}/ws"))
        .await
        .unwrap();
    let mut received = Vec::new();
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(Duration::from_secs(2), client_ws.next()).await
    {
        match msg {
            UpMessage::Binary(b) => received.push(b.to_vec()),
            UpMessage::Close(_) => break,
            _ => {}
        }
    }
    server.abort();
    let _ = pfws_upstream.await;
    assert_eq!(received, vec![key, delta]);

    // 2. Silent upstream stalls initial keyframe wait, redials up to MAX_CONSECUTIVE_KEYFRAME_REDIALS
    //    times, then emits `stream_stalled` text and closes gracefully.
    let silent_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent_addr = silent_listener.local_addr().unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let conns_srv = conns.clone();
    let silent_upstream = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = silent_listener.accept().await {
            conns_srv.fetch_add(1, Ordering::AcqRel);
            if let Ok(ws) = tokio_tungstenite::accept_async(stream).await {
                held.push(ws);
            }
        }
    });
    let stall_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stall_addr = stall_listener.local_addr().unwrap();
    let stall_app = Router::new().route(
        "/ws",
        axum::routing::get(move |ws: WebSocketUpgrade| async move {
            ws.on_upgrade(move |socket| async move {
                let (_hub, mut revocations) = revocation::RevocationHub::for_test();
                let mut media_revocations = None;
                stream_socket_with_keyframe_timeout(
                    socket,
                    SidecarWsEndpoint {
                        url: format!("ws://{silent_addr}/stream"),
                        bearer_token: "tok".into(),
                        wifi_host: None,
                        tailnet_port: None,
                    },
                    None,
                    &mut revocations,
                    &mut media_revocations,
                    Duration::from_millis(50),
                )
                .await;
            })
        }),
    );
    let stall_server = tokio::spawn(async move {
        axum::serve(stall_listener, stall_app).await.unwrap();
    });
    let (mut stall_ws, _) = tokio_tungstenite::connect_async(format!("ws://{stall_addr}/ws"))
        .await
        .unwrap();
    let mut stalled_text = None;
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(Duration::from_secs(3), stall_ws.next()).await
    {
        match msg {
            UpMessage::Text(t) => stalled_text = Some(t.to_string()),
            UpMessage::Close(_) => break,
            _ => {}
        }
    }
    stall_server.abort();
    silent_upstream.abort();
    assert_eq!(
        conns.load(Ordering::Acquire),
        usize::from(MAX_CONSECUTIVE_KEYFRAME_REDIALS) + 1,
        "initial connect + 3 bounded consecutive redials"
    );
    let text = stalled_text.expect("stream_stalled JSON text frame must be delivered");
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["code"], "stream_stalled");
}
