use super::dial::decode_address_answer;
use super::magicdns::{DnsAnswer, query_dns_once};
use super::outer::{LinkRx, ack_gate, dial_outer_ws_with_write_timeout};
use super::*;
use crate::frame::{
    DecodeLimits, Frame as SbFrame, StreamId, decode as decode_sb, encode as encode_sb,
};
use crate::pen::noise::NoiseSession;
use crate::pen::pathrace::direct_ws_url;
use crate::pen::stream::StreamRecord;
use crate::pen::wire::{PING_INTERVAL, POST_CONFIRM_RECV_QUEUE_BYTES};
use crate::svc::Cancel;
use crate::svc::tunnel_v2::{RelayConn, Tunnels};
use futures_util::{SinkExt, StreamExt};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;

// Exercise the production WSS dial with a one-use test certificate. The
// positive case ensures the rejection cases are not just a broken server.
#[tokio::test]
async fn relay_tls_requires_trust_and_a_matching_host() {
    use tokio_rustls::{TlsAcceptor, rustls};
    for (name, trust, accept) in [
        ("127.0.0.1", true, true),
        ("127.0.0.1", false, false),
        ("wrong.invalid", true, false),
    ] {
        let keys = rcgen::generate_simple_self_signed(vec![name.to_owned()]).expect("certificate");
        let cert = keys.cert.der().clone();
        #[allow(deprecated)]
        // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(keys.signing_key.serialize_der())
                    .into(),
            )
            .expect("server config");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
        let url = format!(
            "wss://{}/v1/client/test",
            listener.local_addr().expect("addr")
        );
        let serve = async {
            let (socket, _) = listener.accept().await.expect("accept");
            if let Ok(tls) = TlsAcceptor::from(Arc::new(server)).accept(socket).await {
                let _ = tokio_tungstenite::accept_async(tls).await;
            }
        };
        let connector = if !trust {
            relay_connector().expect("production TLS")
        } else {
            #[cfg(target_vendor = "apple")]
            {
                let mut builder = apple_tls_builder();
                builder.add_root_certificate(
                    native_tls::Certificate::from_der(cert.as_ref()).expect("test root"),
                );
                Connector::NativeTls(builder.build().expect("test TLS"))
            }
            #[cfg(not(target_vendor = "apple"))]
            {
                let mut roots = rustls::RootCertStore::empty();
                roots.add(cert).expect("test root");
                Connector::Rustls(rustls_config(roots).expect("test TLS"))
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(dial_outer_ws(&url, false, connector), serve)
        })
        .await
        .expect("bounded loopback TLS");
        assert_eq!(
            result.is_ok(),
            accept,
            "name={name}, trusted={trust}, error={:?}",
            result.err()
        );
    }
}

async fn loopback_pair(bind: &str) -> (OuterLink, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind(bind).await.expect("loopback");
    let url = direct_ws_url(listener.local_addr().expect("listen address"), "node");
    let (link, peer) = tokio::join!(
        async {
            dial_outer_ws(&url, true, relay_connector().expect("tls"))
                .await
                .expect("direct ws")
        },
        async {
            tokio_tungstenite::accept_async(listener.accept().await.expect("accept").0)
                .await
                .expect("server ws")
        }
    );
    (link, peer)
}

#[tokio::test]
async fn ipv6_direct_uses_a_literal_socket_address() {
    let (link, _) = loopback_pair("[::1]:0").await;
    assert!(link.is_direct());
}

#[tokio::test]
async fn dropping_outer_link_stops_both_halves_even_when_peer_stays_alive() {
    let (link, mut peer) = loopback_pair("127.0.0.1:0").await;
    peer.send(WsMessage::Text("ping".into()))
        .await
        .expect("ping");
    assert_eq!(
        peer.next().await.expect("reply").expect("pong"),
        WsMessage::Text("pong".into())
    );
    drop(link);
    let next = tokio::time::timeout(Duration::from_secs(1), peer.next())
        .await
        .expect("orphan outer socket");
    assert!(matches!(
        next,
        None | Some(Err(_)) | Some(Ok(WsMessage::Close(_)))
    ));
}

#[tokio::test]
async fn terminal_error_preempts_queued_data() {
    let q = BoundedOutboundQueue::new();
    q.try_push(OutboundWsFrame::Text("stale".into()))
        .expect("queue");
    q.try_push(OutboundWsFrame::Close {
        code: 1003,
        reason: "protocol".into(),
    })
    .expect("close");
    assert!(matches!(
        q.pop().await,
        Some(OutboundWsFrame::Close { code: 1003, .. })
    ));
    assert_eq!(q.queued_bytes(), 0);
    assert!(q.pop().await.is_none());
}

async fn dns_case(fault: &str) -> Option<Vec<IpAddr>> {
    let sock = UdpSocket::bind("127.0.0.1:0").await.expect("udp");
    let addr = sock.local_addr().expect("dns");
    let serve = async {
        let mut packet = [0; 512];
        for _ in 0..2 {
            let (n, peer) = sock.recv_from(&mut packet).await.expect("query");
            let mut answer = packet[..n].to_vec();
            answer[2] = 0x81;
            if packet[n - 3] == 1 {
                answer[7] = 1;
                match fault {
                    "v6-only" => answer[3] = 2,
                    "question" => answer[13] = b'x',
                    "type" => answer[n - 3] = 28,
                    "class" => answer[n - 1] = 2,
                    "truncated" => answer[2] |= 2,
                    _ => {}
                }
                if fault == "owner" {
                    answer.extend_from_slice(b"\x05other\xc0\x0c");
                } else {
                    answer.extend_from_slice(&[0xc0, 12]);
                }
                answer.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 100, 64, 1, 9]);
            } else if fault == "family" {
                answer[3] = 2;
            } else if fault == "silent" {
                continue;
            } else if matches!(fault, "v6-only" | "outside") {
                answer[7] = 1;
                answer.extend_from_slice(&[0xc0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
                let ip = if fault == "outside" {
                    Ipv6Addr::LOCALHOST
                } else {
                    Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1)
                };
                answer.extend_from_slice(&ip.octets());
            }
            sock.send_to(&answer, peer).await.expect("answer");
        }
    };
    let (_, ips) = tokio::join!(
        serve,
        resolve_magicdns_quad100("mac.tail.ts.net", addr, Duration::from_secs(1))
    );
    ips
}

#[tokio::test]
async fn dns_binds_question_owner_and_both_families() {
    for case in ["valid", "family", "silent"] {
        assert_eq!(
            dns_case(case).await,
            Some(vec![IpAddr::V4(Ipv4Addr::new(100, 64, 1, 9))]),
            "{case}"
        );
    }
    assert_eq!(
        dns_case("v6-only").await,
        Some(vec![IpAddr::V6(Ipv6Addr::new(
            0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1
        ))])
    );
    let mut accepted = Vec::new();
    for case in ["question", "type", "class", "owner", "truncated", "outside"] {
        if dns_case(case).await.is_some() {
            accepted.push(case);
        }
    }
    assert!(accepted.is_empty(), "accepted {accepted:?}");
}

#[tokio::test]
async fn truncated_udp_retries_the_same_question_over_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("tcp");
    let server = listener.local_addr().expect("local");
    let udp = UdpSocket::bind(server).await.expect("udp");
    let serve = async {
        let mut query = [0; 512];
        let (n, peer) = udp.recv_from(&mut query).await.expect("udp query");
        let mut truncated = query[..n].to_vec();
        truncated[2] = 0x83;
        udp.send_to(&truncated, peer)
            .await
            .expect("truncated response");
        let (mut conn, _) = listener.accept().await.expect("tcp fallback");
        assert_eq!(usize::from(conn.read_u16().await.expect("length")), n);
        let mut answer = vec![0; n];
        conn.read_exact(&mut answer).await.expect("tcp query");
        assert_eq!(answer, query[..n]);
        answer[2] = 0x81;
        answer[7] = 1;
        answer.extend_from_slice(&[0xc0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
        let ip = "fd7a:115c:a1e0::1".parse::<Ipv6Addr>().expect("v6");
        answer.extend_from_slice(&ip.octets());
        conn.write_u16(answer.len() as u16).await.expect("length");
        conn.write_all(&answer).await.expect("tcp answer");
        ip
    };
    let (ip, res) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(serve, query_dns_once(server, "node.tail.ts.net", 28))
    })
    .await
    .expect("TCP retry");
    assert_eq!(res, Some(DnsAnswer::Addresses(vec![IpAddr::V6(ip)])));
}

#[tokio::test(start_paused = true)]
async fn staggered_links_ping_on_the_same_grid() {
    let anchor = tokio::time::Instant::now();
    let mut first = crate::liveness::grid_interval(anchor, PING_INTERVAL);
    tokio::time::advance(PING_INTERVAL / 3).await;
    let mut second = crate::liveness::grid_interval(anchor, PING_INTERVAL);
    for period in 1..=10 {
        let expected = anchor + PING_INTERVAL * period;
        assert_eq!(first.tick().await, expected);
        assert_eq!(second.tick().await, expected);
    }
}

#[test]
fn a_relay_4429_reads_as_gos_busy_answer_and_keeps_no_relay_text() {
    let err = relay_close_error(close_code::CAPS);
    assert_eq!(err.close_code(), Some(close_code::CAPS));
    assert!(err.to_string().contains("the node is busy (4429)"), "{err}");
    let tunnel = relay_conn_error(&TunnelError::Closed(close_code::CAPS));
    assert_eq!(tunnel.to_string(), err.to_string());
    assert!(matches!(
        relay_conn_error(&TunnelError::Closed(close_code::OFFLINE)),
        PenClientError::Offline
    ));
}

/// A dial cancelled while its confirmation is still awaited (its receiver alive): the socket writer reads the dial's
/// own gate and writes nothing (Go checks the dial's context right before the write).
#[tokio::test]
async fn a_relay_leg_writes_no_record_of_a_dial_whose_gate_closed() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, mut seen) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        while let Some(Ok(m)) = ws.next().await {
            if let WsMessage::Binary(b) = m {
                let _ = tx.send(Some(b.to_vec()));
            }
        }
        let _ = tx.send(None);
    });
    let conn = Tunnels::default()
        .socket(&format!("http://{addr}"), "n", false, &Cancel::new())
        .await
        .expect("socket");
    let mut link = OuterLink::from_relay_conn(RelayConn::Socket(conn));
    let canceled = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&canceled);
    link.dial_gate = Some(Arc::new(move || !flag.load(Ordering::Acquire)));
    assert!(
        link.send_binary_flushed(vec![1]).await.is_err(),
        "not written"
    );
    drop(link);
    assert_eq!(
        seen.recv().await.unwrap(),
        None,
        "the relay saw no record before the close"
    );
}

#[test]
fn a_relay_legs_write_gate_closes_when_its_dial_stops_waiting() {
    let (tx, rx) = oneshot::channel::<Result<(), PenClientError>>();
    let ack = Arc::new(std::sync::Mutex::new(Some(tx)));
    let gate = ack_gate(&ack);
    assert!(gate(), "the dial waits");
    drop(rx);
    assert!(
        !gate(),
        "the dial was dropped: the socket writer must not write"
    );
    let (tx, _rx) = oneshot::channel::<Result<(), PenClientError>>();
    let ack = Arc::new(std::sync::Mutex::new(Some(tx)));
    let gate = ack_gate(&ack);
    ack.lock().unwrap().take();
    assert!(!gate(), "answered already");
}

#[test]
fn a_withdrawn_zstd_offer_can_be_made_again() {
    let mut neg = SocketNegotiationState::default();
    neg.record_zstd_offer("a".into(), false).unwrap();
    assert!(
        neg.record_zstd_offer("b".into(), false).is_err(),
        "one offer at a time"
    );
    neg.withdraw_offer("other");
    assert!(
        neg.record_zstd_offer("b".into(), false).is_err(),
        "only its own id withdraws it"
    );
    neg.withdraw_offer("a");
    neg.record_zstd_offer("b".into(), false).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_stalled_confirmation_is_bounded_and_cancelable() {
    for cancel_now in [false, true] {
        let (tx, mut writes) = mpsc::channel(1);
        let link = OuterLink {
            _workers: JoinSet::new(),
            rx: LinkRx::Ws(mpsc::channel(1).1),
            tx,
            queue_cap: Arc::new(AtomicUsize::new(0)),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            writer_close_code: Arc::new(AtomicU16::new(0)),
            relay_limit: None,
            dial_gate: None,
            is_direct: true,
            stats: None,
        };
        let cancel = Notify::new();
        let flag = AtomicBool::new(false);
        let mut write = None;
        let (result, ()) = tokio::join!(
            bounded_dial(
                tokio::time::Instant::now() + Duration::from_secs(5),
                &cancel,
                &flag,
                async move { link.send_binary_flushed(vec![1]).await }
            ),
            async {
                write = writes.recv().await;
                if cancel_now {
                    flag.store(true, Ordering::Release);
                    cancel.notify_waiters();
                }
            }
        );
        assert!(matches!(
            write,
            Some(OuterWrite::Binary { ack: Some(_), .. })
        ));
        assert!(matches!(
            (cancel_now, result),
            (true, Err(PenClientError::Canceled)) | (false, Err(PenClientError::Timeout))
        ));
        assert!(writes.is_closed());
    }
}

#[test]
fn address_record_is_atomic_and_bounded() {
    let good = b"{\"v\":1,\"addrs\":[\"10.0.0.1:98\"]}\n";
    assert_eq!(
        decode_address_answer(good, false).expect("answer").0,
        ["10.0.0.1:98"]
    );
    assert!(decode_address_answer(&good[..good.len() - 1], false).is_none());
    assert!(decode_address_answer(&[b'x'; 1025], false).is_none());
    for bad in [
        "10.0.0.1:98",
        "10.0.0.2:0",
        "[::ffff:10.0.0.2]:80",
        "not an address",
    ] {
        let s = format!("{{\"v\":1,\"addrs\":[\"10.0.0.1:98\",\"{bad}\"]}}\n");
        assert!(decode_address_answer(s.as_bytes(), false).is_none());
    }
}

#[tokio::test]
async fn abandoned_upgrade_closes_a_peer_that_ignores_fin() {
    use crate::pen::noise::CipherState;
    let (link, mut peer) = loopback_pair("127.0.0.1:0").await;
    let session = NoiseSession {
        send: CipherState::new([1; 32], 0, 65536),
        recv: CipherState::new([2; 32], 0, 65536),
        handshake_hash: [0; 32],
        remote_static: [0; 32],
        kind: crate::pen::noise::KIND_SESSION,
        hybrid: false,
        rekey_interval: 65536,
    };
    let (io, _closed) = splice_pen_stream(link, session);
    let cancel = Notify::new();
    let flag = AtomicBool::new(false);
    let (res, ()) = tokio::join!(
        upgrade_inner_websocket_with_cancel(
            io,
            "node",
            "/ws",
            Duration::from_millis(100),
            &cancel,
            &flag
        ),
        async {
            tokio::time::timeout(Duration::from_secs(2), async {
                while let Some(Ok(frame)) = peer.next().await {
                    if frame.is_close() {
                        return;
                    }
                    if frame.is_binary() {
                        let _ = peer.send(WsMessage::Text("ping".into())).await;
                    }
                }
            })
            .await
            .expect("splice leaked after upgrade timeout");
        }
    );
    assert!(matches!(res, Err(PenClientError::Timeout)));
}

#[tokio::test]
async fn outbound_queue_absorbs_20_host_burst_and_enforces_strict_bounds() {
    let q = BoundedOutboundQueue::new();
    // Realistic 20/21-machine hub burst: 8 subscribe_* + 120 mark_read + 64 S2 ACKs + 16 pings = 208 frames.
    for i in 0..8 {
        q.try_push(OutboundWsFrame::Text(format!(
            r#"{{"type":"subscribe","topic":"t{i}"}}"#
        )))
        .expect("subscribe burst must not hit backpressure");
    }
    for i in 0..120 {
        q.try_push(OutboundWsFrame::Text(format!(
            r#"{{"type":"rpc","method":"mark_read","threadId":"thr_{i}","seq":{i}}}"#
        )))
        .unwrap_or_else(|e| panic!("mark_read #{i} hit unexpected backpressure: {e}"));
    }
    for i in 0..64u8 {
        q.try_push(OutboundWsFrame::Binary(vec![b'G', b'S', b'B', b'1', i]))
            .unwrap_or_else(|e| panic!("s2 ack #{i} hit unexpected backpressure: {e}"));
    }
    for i in 0..16 {
        q.try_push(OutboundWsFrame::Text(format!(
            r#"{{"type":"ping","id":{i}}}"#
        )))
        .unwrap_or_else(|e| panic!("ping #{i} hit unexpected backpressure: {e}"));
    }
    assert_eq!(q.queued_frames(), 208);

    // Fill up to the exact frame ceiling and verify strict bounded enforcement (no unbounded growth).
    let remaining = MAX_OUTBOUND_QUEUE_FRAMES - 208;
    for i in 0..remaining {
        q.try_push(OutboundWsFrame::Text(format!("pad-{i}")))
            .expect("within frame cap");
    }
    assert_eq!(q.queued_frames(), MAX_OUTBOUND_QUEUE_FRAMES);
    assert!(matches!(
        q.try_push(OutboundWsFrame::Text("overflow".into())),
        Err(PenClientError::Backpressure)
    ));

    // Drain FIFO and verify accounting returns cleanly to zero.
    for _ in 0..MAX_OUTBOUND_QUEUE_FRAMES {
        assert!(q.pop().await.is_some());
    }
    assert_eq!(q.queued_frames(), 0);
    assert_eq!(q.queued_bytes(), 0);

    // Strict aggregate byte cap (8 MiB) must still reject once exceeded.
    let one_mib = vec![b'x'; 1024 * 1024];
    for _ in 0..8 {
        q.try_push(OutboundWsFrame::Binary(one_mib.clone()))
            .expect("within 8 MiB byte cap");
    }
    assert_eq!(q.queued_bytes(), MAX_OUTBOUND_QUEUE_BYTES);
    assert!(matches!(
        q.try_push(OutboundWsFrame::Text("a".into())),
        Err(PenClientError::Backpressure)
    ));
}

#[tokio::test]
async fn splice_pen_stream_credit_does_not_deadlock_when_outbound_data_fills() {
    use crate::pen::noise::CipherState;

    let (in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, PenClientError>>(16);
    // Tiny outer tx (capacity 1) that is NOT drained yet -> stalls encrypt_task and fills send_rec_rx.
    let (out_tx, mut out_rx) = mpsc::channel::<OuterWrite>(1);
    let link = OuterLink {
        _workers: JoinSet::new(),
        rx: LinkRx::Ws(in_rx),
        tx: out_tx,
        queue_cap: Arc::new(AtomicUsize::new(POST_CONFIRM_RECV_QUEUE_BYTES)),
        queued_bytes: Arc::new(AtomicUsize::new(0)),
        writer_close_code: Arc::new(AtomicU16::new(0)),
        relay_limit: None,
        dial_gate: None,
        is_direct: true,
        stats: None,
    };
    let session = NoiseSession {
        send: CipherState::new([11; 32], 0, 65536),
        recv: CipherState::new([22; 32], 0, 65536),
        handshake_hash: [0; 32],
        remote_static: [0; 32],
        kind: crate::pen::noise::KIND_SESSION,
        hybrid: false,
        rekey_interval: 65536,
    };
    let mut peer_send = CipherState::new([22; 32], 0, 65536);
    let mut peer_recv = CipherState::new([11; 32], 0, 65536);

    let (mut io, _close_rx) = splice_pen_stream(link, session);

    // Saturate encrypt_task + send_rec_rx with many small outbound writes while outer link is stalled.
    for _ in 0..200 {
        io.write_all(b"x").await.expect("write small frame");
        tokio::task::yield_now().await;
    }

    // Now deliver 64 KiB inbound DATA (triggers CREDIT_EVERY=64 KiB outbound CREDIT)
    // followed by a second DATA record. Even though outbound DATA is stalled, reader_task must
    // NOT block on the full outbound DATA channel and must deliver the second inbound record.
    let chunk1 = vec![b'A'; 32 * 1024];
    let chunk2 = vec![b'B'; 32 * 1024];
    let tail = b"after-credit".to_vec();
    for payload in [&chunk1, &chunk2, &tail] {
        let pt = StreamRecord::Data(payload.clone())
            .encode()
            .expect("encode");
        let ct = peer_send.encrypt_record(&pt).expect("encrypt");
        in_tx.send(Ok(ct)).await.expect("send inbound");
    }

    let mut got = vec![0u8; chunk1.len() + chunk2.len() + tail.len()];
    tokio::time::timeout(Duration::from_secs(2), io.read_exact(&mut got))
        .await
        .expect("reader_task deadlocked behind stalled outbound DATA")
        .expect("read inbound payload");
    assert_eq!(&got[chunk1.len() + chunk2.len()..], tail.as_slice());

    // Once the outer link resumes draining, CREDIT must be emitted promptly (not stuck behind all DATA).
    let mut saw_credit = false;
    for _ in 0..4 {
        let Some(OuterWrite::Binary { data, .. }) =
            tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
                .await
                .expect("outer write")
        else {
            break;
        };
        let pt = peer_recv.decrypt_record(&data).expect("decrypt");
        if let Ok(StreamRecord::Credit(n)) = StreamRecord::decode(&pt) {
            assert_eq!(n, 64 * 1024);
            saw_credit = true;
            break;
        }
    }
    assert!(
        saw_credit,
        "coalesced CREDIT should preempt queued outbound DATA once outer link drains"
    );
}

#[tokio::test]
async fn wedged_outer_ws_sink_trips_write_timeout_and_closes_reader() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = direct_ws_url(listener.local_addr().expect("addr"), "node");
    let (accepted_tx, accepted_rx) = oneshot::channel::<WebSocketStream<TcpStream>>();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let ws = tokio_tungstenite::accept_async(tcp)
            .await
            .expect("server ws");
        // Intentionally keep the peer socket open without ever reading from it so TCP
        // backpressure wedges the client's outer WebSocket sink.
        let _ = accepted_tx.send(ws);
    });

    let mut link = dial_outer_ws_with_write_timeout(
        &url,
        true,
        relay_connector().expect("tls"),
        Duration::from_millis(120),
    )
    .await
    .expect("direct dial");
    let _held_peer = accepted_rx.await.expect("server accepted");

    // Flood 64 KiB records until the OS loopback TCP buffer saturates and the writer trips its
    // write timeout (far before the 60s inbound silence watchdog).
    let payload = vec![b'z'; 64 * 1024];
    let mut send_err = None;
    for _ in 0..512 {
        match tokio::time::timeout(Duration::from_secs(2), link.send_binary(payload.clone())).await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                send_err = Some(e);
                break;
            }
            Err(_) => break,
        }
    }
    // Reader MUST wake immediately with PenClientError::Timeout (4408) instead of hanging 60s.
    let recv_res = tokio::time::timeout(Duration::from_secs(3), link.recv_binary())
        .await
        .expect("reader hung behind wedged outer writer");
    assert!(
        matches!(recv_res, Err(PenClientError::Timeout)),
        "expected Timeout (4408), got {recv_res:?} (send_err={send_err:?})"
    );
    if let Some(err) = send_err {
        assert!(
            matches!(err, PenClientError::Timeout),
            "expected send_binary to surface Timeout after writer timeout, got {err:?}"
        );
    }
}

#[tokio::test]
async fn wedged_inner_ws_sink_trips_write_timeout_and_releases_queue() {
    struct WedgedSink;
    impl futures_util::Sink<WsMessage> for WedgedSink {
        type Error = tokio_tungstenite::tungstenite::Error;
        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Pending
        }
        fn start_send(self: Pin<&mut Self>, _item: WsMessage) -> Result<(), Self::Error> {
            Ok(())
        }
        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Pending
        }
        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Pending
        }
    }

    let q = Arc::new(BoundedOutboundQueue::new());
    q.try_push(OutboundWsFrame::Text(r#"{"type":"mark_read"}"#.into()))
        .expect("enqueue");
    let frame = q.pop().await.expect("popped frame");
    let OutboundWsFrame::Text(text) = frame else {
        panic!("expected text frame");
    };
    let mut sink = WedgedSink;
    let err = send_inner_ws_message(
        &mut sink,
        WsMessage::Text(text.into()),
        Duration::from_millis(50),
    )
    .await
    .expect_err("wedged sink must time out");
    assert!(err.to_string().contains("ws write timed out"), "{err}");

    // Verify close_now() cleanly wakes a concurrent pop() with zero lost wakeups.
    let q_wait = Arc::clone(&q);
    let waiter = tokio::spawn(async move { q_wait.pop().await });
    tokio::task::yield_now().await;
    q.close_now();
    let popped = tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("close_now must wake pop without lost wakeup")
        .expect("join");
    assert!(popped.is_none());
    assert!(matches!(
        q.try_push(OutboundWsFrame::Text("after-close".into())),
        Err(PenClientError::Closed { .. })
    ));
}

#[tokio::test]
async fn splice_pen_stream_propagates_outer_writer_timeout_code_4408() {
    use crate::pen::noise::CipherState;

    // Keep `in_tx` alive (reader has not errored yet) while dropping `out_rx` after recording
    // `close_code::TIMEOUT` on `writer_close_code`, matching the race where `encrypt_task`
    // observes writer teardown ahead of `reader_task`.
    let (_in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, PenClientError>>(1);
    let (out_tx, out_rx) = mpsc::channel::<OuterWrite>(1);
    drop(out_rx);
    let link = OuterLink {
        _workers: JoinSet::new(),
        rx: LinkRx::Ws(in_rx),
        tx: out_tx,
        queue_cap: Arc::new(AtomicUsize::new(POST_CONFIRM_RECV_QUEUE_BYTES)),
        queued_bytes: Arc::new(AtomicUsize::new(0)),
        writer_close_code: Arc::new(AtomicU16::new(close_code::TIMEOUT)),
        relay_limit: None,
        dial_gate: None,
        is_direct: true,
        stats: None,
    };
    let session = NoiseSession {
        send: CipherState::new([3; 32], 0, 65536),
        recv: CipherState::new([4; 32], 0, 65536),
        handshake_hash: [0; 32],
        remote_static: [0; 32],
        kind: crate::pen::noise::KIND_SESSION,
        hybrid: false,
        rekey_interval: 65536,
    };
    let (mut io, close_rx) = splice_pen_stream(link, session);
    io.write_all(b"trigger-encrypt").await.expect("write");
    let code = tokio::time::timeout(Duration::from_secs(2), close_rx)
        .await
        .expect("splice must exit promptly on outer writer timeout")
        .expect("close code channel");
    assert_eq!(code, Some(close_code::TIMEOUT));
}

#[test]
fn granted_vt_frames_are_acknowledged_once_per_window() {
    let mut neg = SocketNegotiationState::default();
    neg.record_schema_binary_offer("req".into()).expect("offer");
    neg.observe_text_grant(
        r#"{"type":"transport_negotiated","reqId":"req","granted":["codec/schema-binary-v1","flow/credit-window-v1"]}"#,
    );
    assert!(neg.schema_binary_granted());
    let mut acks = Vec::new();
    for seq in 0..8 {
        let bytes = encode_sb(&SbFrame::data(StreamId::VtDelta, seq, "{}"), false).expect("frame");
        let (outcome, ack) =
            neg.decode_inbound_binary("s", false, &bytes, &PassThroughBinaryProcessor);
        assert!(matches!(outcome, InboundBinaryOutcome::DecodedText(text) if text == "{}"));
        if let Some(ack) = ack {
            acks.push(decode_sb(&ack, DecodeLimits::new(false)).expect("ack").seq);
        }
    }
    assert_eq!(acks, [3, 7]);
}

/// The outer socket of a direct path: the same check as a relay link, and its end carries 4408.
#[tokio::test(start_paused = true)]
async fn a_check_ends_a_dead_direct_socket_with_4408() {
    use crate::liveness::{Liveness, LivenessMode, PROBE_ANSWER_MIN};
    let liveness = Liveness::new(Arc::new(crate::svc::SystemSvcClock::new()));
    liveness.set_mode(LivenessMode::Foreground);
    let (near, _far) = tokio::io::duplex(1 << 20);
    let ws = WebSocketStream::from_raw_socket(
        near,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    let began = tokio::time::Instant::now();
    let mut link = super::outer::start_outer_link(
        ws,
        true,
        super::outer::NodeKeepalive::EverySecond,
        Duration::from_secs(10),
        &liveness,
        began,
    );
    crate::liveness::tests::pass(Duration::from_secs(1)).await;
    assert_eq!(liveness.probe(PROBE_ANSWER_MIN), 1);
    let err = link.recv_binary().await.expect_err("dead");
    assert_eq!(err.close_code(), Some(close_code::TIMEOUT));
    assert_eq!(began.elapsed(), Duration::from_millis(4_500));
}

#[tokio::test]
async fn a_direct_dial_gives_up_before_its_tcp_connection_only() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/v1/client/n", listener.local_addr().unwrap());
    let gone = super::outer::dial_direct_ws(&url, relay_connector().expect("tls"), async {}).await;
    assert!(
        matches!(gone, Err(PenClientError::Timeout)),
        "no connection yet"
    );
    drop(gone);

    let (up_tx, up_rx) = tokio::sync::oneshot::channel::<()>();
    let serve = async {
        // The first dial may have left a connection behind.
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut byte = [0u8; 1];
            if tcp.peek(&mut byte).await.unwrap_or(0) == 0 {
                continue;
            }
            let _ = up_tx.send(());
            tokio::task::yield_now().await;
            return tokio_tungstenite::accept_async(tcp).await.unwrap();
        }
    };
    let dial = super::outer::dial_direct_ws(&url, relay_connector().expect("tls"), async {
        let _ = up_rx.await;
    });
    let (_ws, link) = tokio::join!(serve, dial);
    assert!(link.is_ok(), "connected in time: the dial goes on");
}
