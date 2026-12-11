//! QUIC on loopback: the pinned TLS 1.3 handshake and priority streams, 0-RTT limited to idempotent
//! frames, migration to a new UDP socket, and the fallback to WebSocket when QUIC fails.

use goat2_mobile_transport::fallback::{FallbackReason, TransportKind, connect_with_fallback};
use goat2_mobile_transport::frame::{DecodeLimits, Frame, StreamId};
use goat2_mobile_transport::quic::{self, ZeroRtt};
use std::net::SocketAddr;
use std::time::Duration;

const CERT: &[u8] = include_bytes!("fixtures/test-host.cert.der");
const KEY: &[u8] = include_bytes!("fixtures/test-host.key.der");
const LOOPBACK: &str = "127.0.0.1:0";

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

/// A host that echoes every frame on the stream it came from and reports each connection's peer
/// address after every frame.
fn echo_host() -> (
    quinn::Endpoint,
    SocketAddr,
    tokio::sync::mpsc::UnboundedReceiver<SocketAddr>,
) {
    let config = quic::host_server_config(CERT.to_vec(), KEY.to_vec()).unwrap();
    let endpoint = quic::host_endpoint(config, addr(LOOPBACK)).unwrap();
    let local = endpoint.local_addr().unwrap();
    let (peers_tx, peers_rx) = tokio::sync::mpsc::unbounded_channel();
    let server = endpoint.clone();
    tokio::spawn(async move {
        while let Some(conn) = quic::accept(&server).await {
            let Ok(conn) = conn else { continue };
            let peers_tx = peers_tx.clone();
            tokio::spawn(async move {
                let Ok(streams) = quic::accept_priority_streams(&conn).await else {
                    return;
                };
                for (mut send, mut recv) in [streams.control, streams.vt, streams.bulk] {
                    let conn = conn.clone();
                    let peers_tx = peers_tx.clone();
                    tokio::spawn(async move {
                        while let Ok(Some(frame)) =
                            quic::read_frame(&mut recv, DecodeLimits::new(true)).await
                        {
                            let _ = peers_tx.send(conn.remote_address());
                            if quic::write_frame(&mut send, &frame, true).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            });
        }
    });
    (endpoint, local, peers_rx)
}

fn client(pin: [u8; 32]) -> quic::MobileQuicClient {
    quic::MobileQuicClient::bind(addr(LOOPBACK), quic::mobile_client_config(pin).unwrap()).unwrap()
}

async fn round_trip(streams: &mut quic::PriorityStreams, stream: StreamId, text: &str) -> Frame {
    let (send, recv) = match stream {
        StreamId::Control => &mut streams.control,
        StreamId::VtDelta => &mut streams.vt,
        StreamId::Bulk => &mut streams.bulk,
    };
    let frame = Frame::data(stream, 1, text);
    quic::write_frame(send, &frame, false).await.unwrap();
    let back = tokio::time::timeout(
        Duration::from_secs(5),
        quic::read_frame(recv, DecodeLimits::new(true)),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(back, frame);
    back
}

#[tokio::test]
async fn pinned_tls13_handshake_carries_frames_on_all_three_priority_streams() {
    let (_host, host_addr, _) = echo_host();
    let client = client(quic::cert_pin(CERT));
    let mut session = client.connect(host_addr, "goat-host").await.unwrap();
    assert_eq!(
        session.confirm().await,
        ZeroRtt::NotUsed,
        "first connection: full handshake"
    );
    let alpn = session
        .conn
        .handshake_data()
        .unwrap()
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .unwrap()
        .protocol;
    assert_eq!(alpn.as_deref(), Some(quic::ALPN));
    let mut streams = quic::open_priority_streams(&session.conn).await.unwrap();
    round_trip(&mut streams, StreamId::Control, r#"{"type":"ping"}"#).await;
    round_trip(&mut streams, StreamId::VtDelta, &"x".repeat(100_000)).await;
    round_trip(&mut streams, StreamId::Bulk, r#"{"type":"bulk"}"#).await;
    client.shutdown().await;
}

#[tokio::test]
async fn zero_rtt_sends_only_idempotent_frames_before_the_handshake() {
    let (_host, host_addr, _) = echo_host();
    let client = client(quic::cert_pin(CERT));
    // First connection: full handshake; one round trip so the session ticket arrives.
    let mut first = client.connect(host_addr, "goat-host").await.unwrap();
    assert_eq!(first.confirm().await, ZeroRtt::NotUsed);
    let mut streams = quic::open_priority_streams(&first.conn).await.unwrap();
    round_trip(&mut streams, StreamId::Control, "{}").await;
    first.conn.close(0u32.into(), b"done");

    let mut second = client.connect(host_addr, "goat-host").await.unwrap();
    assert!(second.is_early(), "resumed into 0-RTT");
    let read = Frame::data(StreamId::Control, 1, r#"{"type":"thread_list"}"#).idempotent();
    let write = Frame::data(StreamId::Control, 2, r#"{"type":"send_message"}"#);
    assert!(second.may_send(&read));
    assert!(
        !second.may_send(&write),
        "non-idempotent frames wait for the handshake"
    );
    let (mut send, mut recv) = second.conn.open_bi().await.unwrap();
    send.write_all(&[StreamId::Control as u8]).await.unwrap();
    second.send(&mut send, &read, false).await.unwrap();
    assert!(
        second.send(&mut send, &write, false).await.is_err(),
        "refused during 0-RTT"
    );
    assert_eq!(second.confirm().await, ZeroRtt::Accepted);
    assert!(second.may_send(&write));
    second.send(&mut send, &write, false).await.unwrap();
    // The host saw both, the early one first.
    let _ = second
        .conn
        .open_bi()
        .await
        .unwrap()
        .0
        .write_all(&[StreamId::VtDelta as u8])
        .await;
    let _ = second
        .conn
        .open_bi()
        .await
        .unwrap()
        .0
        .write_all(&[StreamId::Bulk as u8])
        .await;
    let limits = DecodeLimits::new(true);
    let echoed_read =
        tokio::time::timeout(Duration::from_secs(5), quic::read_frame(&mut recv, limits))
            .await
            .unwrap()
            .unwrap();
    let echoed_write =
        tokio::time::timeout(Duration::from_secs(5), quic::read_frame(&mut recv, limits))
            .await
            .unwrap()
            .unwrap();
    assert_eq!((echoed_read, echoed_write), (Some(read), Some(write)));
    client.shutdown().await;
}

#[tokio::test]
async fn rebind_migrates_the_connection_to_a_new_udp_socket() {
    let (_host, host_addr, mut peers) = echo_host();
    let client = client(quic::cert_pin(CERT));
    let mut session = client.connect(host_addr, "goat-host").await.unwrap();
    session.confirm().await;
    let mut streams = quic::open_priority_streams(&session.conn).await.unwrap();
    round_trip(&mut streams, StreamId::Control, "{\"n\":1}").await;
    let before = client.local_addr().unwrap();
    let mut seen = None;
    while let Ok(peer) = peers.try_recv() {
        seen = Some(peer);
    }
    assert_eq!(seen, Some(before));

    client
        .rebind(std::net::UdpSocket::bind(LOOPBACK).unwrap())
        .unwrap();
    let after = client.local_addr().unwrap();
    assert_ne!(before.port(), after.port());
    // The same connection and streams keep working; the host sees the new address.
    round_trip(&mut streams, StreamId::Control, "{\"n\":2}").await;
    round_trip(&mut streams, StreamId::VtDelta, "{\"n\":3}").await;
    let mut last = None;
    while let Ok(peer) = peers.try_recv() {
        last = Some(peer);
    }
    assert_eq!(last, Some(after), "the host follows the migrated path");
    client.shutdown().await;
}

#[tokio::test]
async fn a_wrong_pin_or_a_silent_udp_path_falls_back_to_websocket() {
    let (_host, host_addr, _) = echo_host();
    let wrong = client([7u8; 32]);
    let out = connect_with_fallback(
        true,
        Duration::from_secs(5),
        async { wrong.connect(host_addr, "goat-host").await.map(|_| "quic") },
        async { Ok::<_, String>("websocket") },
    )
    .await
    .unwrap();
    assert_eq!(
        (out.session, out.kind),
        ("websocket", TransportKind::WebSocket)
    );
    assert!(
        matches!(out.fallback, Some(FallbackReason::HandshakeFailed(_))),
        "{:?}",
        out.fallback
    );

    // A UDP socket that never answers stands in for a network that drops UDP.
    let silent = std::net::UdpSocket::bind(LOOPBACK).unwrap();
    let silent_addr = silent.local_addr().unwrap();
    let right = client(quic::cert_pin(CERT));
    let out = connect_with_fallback(
        true,
        Duration::from_millis(400),
        async {
            right
                .connect(silent_addr, "goat-host")
                .await
                .map(|_| "quic")
        },
        async { Ok::<_, String>("websocket") },
    )
    .await
    .unwrap();
    assert_eq!(
        (out.session, out.fallback),
        ("websocket", Some(FallbackReason::Timeout))
    );
    drop(silent);
}
