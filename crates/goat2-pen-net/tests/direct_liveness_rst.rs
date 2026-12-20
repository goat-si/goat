//! Deterministic virtual-clock tests for direct-link [`goat2_pen_net::liveness::LivenessClock`],
//! local-stall exemption (>= 1 s monotonic or macOS wall-sleep jumps), 3-4 s dead-link cutoff,
//! backward-compatible RFC 6455 Ping/Pong handling, and TCP RST (`SO_LINGER(on=1, 0)`) teardown.
#![cfg(unix)]

mod common;

use common::{eventually, identity, recv};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_net::clock::{Cancel, ManualClock};
use goat2_pen_net::conn::{LinkError, close_code};
use goat2_pen_net::direct::{DirectOptions, DirectServer};
use goat2_pen_net::limits::{
    DIRECT_LIVENESS_STALL_THRESHOLD, DIRECT_LIVENESS_TICK, DIRECT_PING_INTERVAL,
    DIRECT_PONG_TIMEOUT,
};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::AcceptQueue;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

fn direct_server(clock: &Arc<ManualClock>) -> (Arc<DirectServer>, Arc<AcceptQueue>, Cancel) {
    let accept = AcceptQueue::new();
    let life = Cancel::new();
    let opts = DirectOptions {
        node_id: identity(77).node_id(),
        noise_pub: identity(77).noise_pub_b64(),
        accept: accept.clone(),
        life: life.clone(),
        logf: None,
        private_peers_only: false,
        ping_interval: Duration::ZERO,
        pong_timeout: Duration::ZERO,
    };
    (
        DirectServer::new(NetEnv::system().with_clock(clock.clone()), opts),
        accept,
        life,
    )
}

async fn serve(server: &Arc<DirectServer>) -> std::net::SocketAddr {
    let ln = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = ln.local_addr().expect("addr");
    let s = server.clone();
    tokio::spawn(async move { s.serve(ln).await });
    addr
}

/// Minimal raw TCP RFC 6455 upgrade so the test observes the kernel TCP RST (`ConnectionReset`)
/// directly on the underlying `TcpStream` rather than a WebSocket wrapper's abstracted error.
async fn raw_ws_upgrade(addr: std::net::SocketAddr, path: &str) -> TcpStream {
    let mut tcp = TcpStream::connect(addr).await.expect("tcp connect");
    let req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: MDEyMzQ1Njc4OWFiY2RlZg==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    tcp.write_all(req.as_bytes()).await.expect("write upgrade");
    let mut resp = Vec::new();
    let mut byte = [0u8; 1];
    while !resp.ends_with(b"\r\n\r\n") {
        let n = tcp.read(&mut byte).await.expect("read upgrade resp");
        assert!(n > 0, "eof during upgrade");
        resp.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&resp);
    assert!(head.starts_with("HTTP/1.1 101"), "unexpected resp: {head}");
    tcp
}

async fn write_masked_binary(tcp: &mut TcpStream, payload: &[u8]) {
    assert!(payload.len() < 126);
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut frame = Vec::with_capacity(6 + payload.len());
    frame.push(0x82); // FIN | binary
    frame.push(0x80 | (payload.len() as u8));
    frame.extend_from_slice(&mask);
    for (i, b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    tcp.write_all(&frame).await.expect("write binary frame");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_liveness_exempts_local_stalls_and_tears_down_dead_link_with_tcp_rst() {
    assert!(
        DIRECT_PING_INTERVAL + DIRECT_PONG_TIMEOUT >= Duration::from_secs(3)
            && DIRECT_PING_INTERVAL + DIRECT_PONG_TIMEOUT <= Duration::from_secs(4),
        "dead-link window must be 3-4 s"
    );
    assert_eq!(DIRECT_LIVENESS_STALL_THRESHOLD, Duration::from_secs(1));

    let clock = ManualClock::new();
    let (s, accept, life) = direct_server(&clock);
    let addr = serve(&s).await;
    let node_id = identity(77).node_id();

    let mut raw = raw_ws_upgrade(addr, &format!("/v1/client/{node_id}")).await;
    write_masked_binary(&mut raw, b"\x01hi").await;

    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"m2").await.expect("answer");

    // Drain the 4-byte "m2" binary frame from raw TCP so subsequent reads observe ping + RST.
    let mut m2_frame = [0u8; 4];
    raw.read_exact(&mut m2_frame).await.expect("read m2");

    // Advance 1 s ping interval -> first probe sent and anchored.
    eventually("ping interval armed", || {
        clock.next_sleep() == Some(DIRECT_PING_INTERVAL)
    })
    .await;
    clock.advance(DIRECT_PING_INTERVAL);
    eventually("liveness tick armed", || {
        clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
    })
    .await;

    // Local stalls >= 1 s (5 s monotonic VM/GC pause + 15 s macOS sleep wall jump) are exempted!
    clock.advance(Duration::from_secs(5));
    eventually("tick rearmed after monotonic stall", || {
        clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
    })
    .await;
    clock.advance_wall(Duration::from_secs(15));
    clock.advance(DIRECT_LIVENESS_TICK);
    eventually("tick rearmed after macOS wall sleep", || {
        clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
    })
    .await;
    assert_eq!(s.counts(), (0, 1), "exempted stalls must not disconnect");

    // 5 normal 500 ms ticks (2.5 s) -> still alive.
    for _ in 0..5 {
        clock.advance(DIRECT_LIVENESS_TICK);
        eventually("tick rearmed before cutoff", || {
            clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
        })
        .await;
    }
    assert_eq!(s.counts(), (0, 1), "must remain alive at 2.5 s");

    // 6th 500 ms tick reaches 3.0 s cutoff -> confirmed dead link -> 4408 + TCP RST!
    clock.advance(DIRECT_LIVENESS_TICK);
    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::TIMEOUT))
    );
    eventually("slot and tcp connection released", || {
        s.counts() == (0, 0) && s.connections() == 0
    })
    .await;

    // Peer reading from raw TCP must observe ConnectionReset (TCP RST), not EOF (FIN).
    let mut buf = [0u8; 256];
    let peer_err = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match raw.read(&mut buf).await {
                Ok(0) => panic!("peer saw graceful EOF (FIN), expected TCP RST (ConnectionReset)"),
                Ok(_) => continue, // drain any buffered Ping control frame before RST
                Err(e) => return e,
            }
        }
    })
    .await
    .expect("peer read finished");
    assert_eq!(
        peer_err.kind(),
        ErrorKind::ConnectionReset,
        "expected TCP RST (ConnectionReset), got {peer_err:?}"
    );

    life.cancel();
    tokio::time::timeout(Duration::from_secs(5), s.wait())
        .await
        .expect("DirectServer::wait returns with zero leaked tasks");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_liveness_keeps_older_rfc6455_peer_alive_under_normal_latency() {
    let clock = ManualClock::new();
    let (s, accept, life) = direct_server(&clock);
    let addr = serve(&s).await;
    let node_id = identity(77).node_id();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/client/{node_id}"))
        .await
        .expect("ws connect");
    ws.send(Message::binary(b"\x01hi".to_vec()))
        .await
        .expect("first");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"m2").await.expect("answer");

    // Read the server's m2 frame.
    let m2 = ws.next().await.expect("m2").expect("ok");
    assert_eq!(m2, Message::binary(b"m2".to_vec()));

    // Run 3 keepalive rounds with 500 ms RTT: peer answers RFC 6455 Ping with matching Pong.
    for round in 0..3u8 {
        eventually("ping interval armed", || {
            clock.next_sleep() == Some(DIRECT_PING_INTERVAL)
        })
        .await;
        clock.advance(DIRECT_PING_INTERVAL);
        eventually("liveness tick armed", || {
            clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
        })
        .await;
        // Simulate 500 ms RTT before pong arrives.
        clock.advance(DIRECT_LIVENESS_TICK);
        let ping = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ping arrived")
            .expect("frame")
            .expect("ok");
        let Message::Ping(payload) = ping else {
            panic!("expected Ping, got {ping:?}");
        };
        ws.send(Message::Pong(payload)).await.expect("send pong");
        ws.send(Message::binary(vec![round]))
            .await
            .expect("send data");
        assert_eq!(recv(&session).await.expect("recv data"), vec![round]);
    }
    assert_eq!(s.counts(), (0, 1));

    session.close(close_code::NORMAL).await;
    life.cancel();
    tokio::time::timeout(Duration::from_secs(5), s.wait())
        .await
        .expect("clean wait");
}

/// Regression test for C-Gate P0: when the TCP send buffer is full/backpressured so `WsWriter::send(Ping)`
/// suspends while holding `WsWriter::sink`'s mutex, `LivenessClock` cutoff must drop the pinned probe
/// BEFORE calling `abort_dead()` -> `writer.cut().await`, avoiding self-deadlock, emitting TCP RST, and
/// allowing `DirectServer::wait()` to finish cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_liveness_stalled_send_buffer_does_not_deadlock_and_aborts_with_rst() {
    let clock = ManualClock::new();
    let (s, accept, life) = direct_server(&clock);
    let addr = serve(&s).await;
    let node_id = identity(77).node_id();

    // Connect raw TCP with a small SO_RCVBUF so the server's TCP send buffer fills quickly.
    let mut raw = raw_ws_upgrade(addr, &format!("/v1/client/{node_id}")).await;
    let _ = socket2::SockRef::from(&raw).set_recv_buffer_size(16 * 1024);
    write_masked_binary(&mut raw, b"\x01hi").await;

    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"m2").await.expect("answer");

    // Flood outbound binary messages without the peer reading until a send blocks on the full TCP buffer
    // (or holds the writer lock), then fire the liveness probe while the TCP write path is backpressured.
    let chunk = vec![0xABu8; 64 * 1024];
    let sess_flood = session.clone();
    let flood = tokio::spawn(async move {
        for _ in 0..256 {
            if sess_flood.send(&chunk).await.is_err() {
                break;
            }
        }
    });

    // Wait for the 1 s ping interval and fire the probe while writes are backpressured on the full buffer.
    eventually("ping interval armed", || {
        clock.next_sleep() == Some(DIRECT_PING_INTERVAL)
    })
    .await;
    clock.advance(DIRECT_PING_INTERVAL);

    // Advance 6 x 500 ms ticks = 3.0 s cutoff; pinger MUST drop `probe` before `abort_dead` -> `writer.cut()`.
    let ticks = (DIRECT_PONG_TIMEOUT.as_millis() / DIRECT_LIVENESS_TICK.as_millis()) as usize;
    for _ in 0..ticks {
        eventually("liveness tick armed under backpressure", || {
            clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
        })
        .await;
        clock.advance(DIRECT_LIVENESS_TICK);
    }

    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::TIMEOUT))
    );
    let _ = tokio::time::timeout(Duration::from_secs(5), flood)
        .await
        .expect("flood task unblocked");
    eventually(
        "slot and tcp connection released after backpressured RST",
        || s.counts() == (0, 0) && s.connections() == 0,
    )
    .await;

    let mut buf = [0u8; 4096];
    let peer_err = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match raw.read(&mut buf).await {
                Ok(0) => panic!("peer saw EOF (FIN), expected TCP RST (ConnectionReset)"),
                Ok(_) => continue,
                Err(e) => return e,
            }
        }
    })
    .await
    .expect("peer read finished");
    assert_eq!(peer_err.kind(), ErrorKind::ConnectionReset);

    life.cancel();
    tokio::time::timeout(Duration::from_secs(5), s.wait())
        .await
        .expect("DirectServer::wait must not deadlock after backpressured abort_dead");
}

/// Regression test for C-Gate P1: a peer that sends final data and a graceful Close(1000) while a
/// keepalive Ping is in flight preserves unread data and reports 1000 (never overwritten with 4408/RST).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_liveness_peer_graceful_close_during_in_flight_ping_preserves_data_and_code() {
    let clock = ManualClock::new();
    let (s, accept, life) = direct_server(&clock);
    let addr = serve(&s).await;
    let node_id = identity(77).node_id();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/client/{node_id}"))
        .await
        .expect("ws connect");
    ws.send(Message::binary(b"\x01hi".to_vec()))
        .await
        .expect("first");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"m2").await.expect("answer");

    // Fire keepalive Ping while peer is not answering pongs yet.
    eventually("ping interval armed", || {
        clock.next_sleep() == Some(DIRECT_PING_INTERVAL)
    })
    .await;
    clock.advance(DIRECT_PING_INTERVAL);
    eventually("liveness tick armed", || {
        clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
    })
    .await;

    // Peer sends final binary message followed by graceful Close(1000).
    ws.send(Message::binary(b"final-msg".to_vec()))
        .await
        .expect("send final");
    ws.close(Some(CloseFrame {
        code: CloseCode::Normal,
        reason: "".into(),
    }))
    .await
    .expect("graceful close");

    assert_eq!(recv(&session).await.expect("final msg"), b"final-msg");
    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::NORMAL))
    );

    life.cancel();
    tokio::time::timeout(Duration::from_secs(5), s.wait())
        .await
        .expect("clean wait");
}
