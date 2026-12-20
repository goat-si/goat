//! Unit tests of [`super`]: the relay's WebSocket reader and writer over an in-memory connection.

use tokio::io::DuplexStream;

use super::*;
use crate::budget::{BudgetConfig, Pool, Source};
use crate::contract::{ANSWER_LEN, MESSAGE_MAX};

fn budget(max_reading: usize) -> (Arc<Pool>, Budget) {
    let pool = Arc::new(Pool::new(&BudgetConfig {
        max_reading,
        ..BudgetConfig::default()
    }));
    (
        Arc::clone(&pool),
        Budget::new(pool, Arc::new(Source::default())),
    )
}

/// A relay socket on one end of an in-memory connection; the test speaks on the other.
fn pair(max_reading: usize) -> (Arc<Pool>, Arc<WsConn>, WsReader, DuplexStream, Arc<Abort>) {
    let (ours, theirs) = tokio::io::duplex(1 << 22);
    let (pool, b) = budget(max_reading);
    let abort = Abort::new();
    let (conn, reader) = split(ours, b, Arc::clone(&abort));
    (pool, conn, reader, theirs, abort)
}

/// A masked client frame.
fn frame(b0: u8, payload: &[u8]) -> Vec<u8> {
    let key = [1u8, 2, 3, 4];
    let mut f = vec![b0];
    let n = payload.len();
    if n < 126 {
        f.push(0x80 | n as u8);
    } else if n <= 0xffff {
        f.push(0x80 | 126);
        f.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        f.push(0x80 | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    f.extend_from_slice(&key);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
    f
}

/// The next server frame on the test's end: opcode and payload.
async fn server_frame(s: &mut DuplexStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 2];
    s.read_exact(&mut h).await.unwrap();
    let len = match h[1] {
        126 => {
            let mut e = [0u8; 2];
            s.read_exact(&mut e).await.unwrap();
            usize::from(u16::from_be_bytes(e))
        }
        127 => {
            let mut e = [0u8; 8];
            s.read_exact(&mut e).await.unwrap();
            u64::from_be_bytes(e) as usize
        }
        n => usize::from(n),
    };
    let mut p = vec![0u8; len];
    s.read_exact(&mut p).await.unwrap();
    (h[0] & 0x0f, p)
}

#[tokio::test]
async fn messages_arrive_whole_across_fragments_and_pings_are_answered_on_the_way() {
    let (pool, _conn, mut rd, mut peer, _) = pair(32 << 20);
    let mut bytes = frame(0x01, b"pi");
    bytes.extend(frame(0x80 | OP_PING, b"x"));
    bytes.extend(frame(0x80, b"ng"));
    peer.write_all(&bytes).await.unwrap();
    let got = rd.next_message(MESSAGE_MAX).await;
    assert_eq!(
        got,
        Read::Message {
            text: true,
            data: b"ping".to_vec(),
            charge: 0
        }
    );
    assert_eq!(server_frame(&mut peer).await, (OP_PONG, b"x".to_vec()));
    assert_eq!(pool.reading(), 0);
}

#[tokio::test]
async fn the_buffer_is_charged_on_go_s_schedule_and_its_charge_goes_back() {
    let (pool, _conn, mut rd, mut peer, _) = pair(1 << 30);
    peer.write_all(&frame(0x82, &vec![7; 300 << 10]))
        .await
        .unwrap();
    match rd.next_message(MESSAGE_MAX).await {
        Read::Message { data, charge, .. } => {
            assert_eq!(data.len(), 300 << 10);
            assert!(data.iter().all(|b| *b == 7));
            // 300 KiB sit in the 416 KiB buffer: 308 KiB past the allowance.
            assert_eq!(charge, 308 << 10);
            assert_eq!(pool.reading(), 308 << 10);
            assert!(data.capacity() >= 416 << 10);
            rd.release(charge);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(pool.reading(), 0);
}

#[tokio::test]
async fn a_declared_frame_allocates_only_what_arrived_and_was_charged() {
    // A frame declaring 1 MiB of which 200 KiB arrived holds the 208 KiB buffer Go would, charged.
    let (pool, _conn, mut rd, mut peer, abort) = pair(1 << 30);
    let full = frame(0x82, &vec![1; 1 << 20]);
    peer.write_all(&full[..14 + (200 << 10)]).await.unwrap();
    let read = tokio::spawn(async move { rd.next_message(MESSAGE_MAX).await });
    for _ in 0..5000 {
        if pool.reading() == 100 << 10 {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll (5 s) of a counter with no change notification
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        pool.reading(),
        100 << 10,
        "the 208 KiB buffer, charged past the allowance"
    );
    abort.abort();
    assert_eq!(read.await.unwrap(), Read::Gone);
    assert_eq!(pool.reading(), 0);
}

#[tokio::test]
async fn an_unauthenticated_uplink_s_long_message_is_read_to_97_bytes() {
    let (_, _conn, mut rd, mut peer, _) = pair(32 << 20);
    peer.write_all(&frame(0x82, &[5; 1000])).await.unwrap();
    match rd.next_message(ANSWER_LEN).await {
        Read::OverLimit { text, data, charge } => {
            assert!(!text);
            assert_eq!(data, vec![5; ANSWER_LEN + 1]);
            assert_eq!(charge, 0);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_message_past_the_pool_is_refused_with_nothing_charged() {
    // MaxReading 8 MiB: one source holds 1 MiB, so growing from 416 KiB to 832 KiB is refused.
    let (pool, _conn, mut rd, mut peer, _) = pair(8 << 20);
    peer.write_all(&frame(0x82, &vec![0; 900 << 10]))
        .await
        .unwrap();
    assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::OverBudget);
    assert_eq!(pool.reading(), 0);
}

#[tokio::test]
async fn a_peer_close_is_echoed_and_ends_the_connection() {
    let (_, _conn, mut rd, mut peer, abort) = pair(32 << 20);
    let mut p = 4000u16.to_be_bytes().to_vec();
    p.push(0xff);
    peer.write_all(&frame(0x80 | OP_CLOSE, &p)).await.unwrap();
    assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Closed(4000));
    let mut expected = 4000u16.to_be_bytes().to_vec();
    expected.extend_from_slice("\u{fffd}".as_bytes());
    assert_eq!(server_frame(&mut peer).await, (OP_CLOSE, expected));
    assert!(abort.is_aborted());
}

#[tokio::test]
async fn protocol_errors_write_coder_s_1002_and_nothing_after() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            frame(0xc2, &[0]),
            "received header with unexpected rsv bits set: true:false:false",
        ),
        (frame(0x83, &[]), "received unknown opcode opcode(3)"),
        (
            frame(0x89, &[0; 126]),
            "received control frame payload with invalid length: 126",
        ),
        (frame(0x09, &[]), "received fragmented control frame"),
        (
            frame(0x80, &[0]),
            "received continuation frame without text or binary frame",
        ),
        (
            [frame(0x02, &[0]), frame(0x82, &[0])].concat(),
            "received new data message without finishing the previous message",
        ),
        (
            frame(0x88, &[3]),
            "received invalid close payload: close payload \"\\x03\" too small, cannot even contain the 2 byte status code",
        ),
        (
            frame(0x88, &999u16.to_be_bytes()),
            "received invalid close payload: invalid close status code StatusCode(999)",
        ),
        (
            frame(0x88, &1005u16.to_be_bytes()),
            "received invalid close payload: invalid close status code StatusNoStatusRcvd",
        ),
    ];
    for (bytes, reason) in cases {
        let (_, conn, mut rd, mut peer, _) = pair(32 << 20);
        peer.write_all(&bytes).await.unwrap();
        assert_eq!(
            rd.next_message(MESSAGE_MAX).await,
            Read::Protocol,
            "{reason}"
        );
        let mut want = 1002u16.to_be_bytes().to_vec();
        want.extend_from_slice(reason.as_bytes());
        assert_eq!(server_frame(&mut peer).await, (OP_CLOSE, want), "{reason}");
        assert!(
            conn.write_frame(OP_BINARY, b"late").await.is_err(),
            "no frame after a close"
        );
    }
}

#[tokio::test]
async fn unmasked_frames_and_negative_lengths_end_the_read_without_a_close() {
    for bytes in [
        vec![0x82, 1, 0],
        vec![0x82, 0x80 | 127, 0x80, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4],
    ] {
        let (_, conn, mut rd, mut peer, _) = pair(32 << 20);
        peer.write_all(&bytes).await.unwrap();
        assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
        // Nothing was written: the next frame the peer sees is this one.
        conn.write_frame(OP_TEXT, b"x").await.unwrap();
        assert_eq!(server_frame(&mut peer).await, (OP_TEXT, b"x".to_vec()));
    }
}

#[tokio::test]
async fn the_close_handshake_waits_for_the_reader_then_ends() {
    let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
    let (done, mut done_rx) = watch::channel(false);
    let reader = tokio::spawn(async move {
        rd.drain().await;
        done.send_replace(true);
    });
    let closer = {
        let conn = Arc::clone(&conn);
        tokio::spawn(async move { conn.close_handshake(4404, b"", &mut done_rx).await })
    };
    assert_eq!(
        server_frame(&mut peer).await,
        (OP_CLOSE, 4404u16.to_be_bytes().to_vec())
    );
    // Data the peer still sends is drained, then its close ends the handshake.
    peer.write_all(&frame(0x82, &[1; 10])).await.unwrap();
    peer.write_all(&frame(0x88, &4404u16.to_be_bytes()))
        .await
        .unwrap();
    reader.await.unwrap();
    closer.await.unwrap();
    assert!(abort.is_aborted());
}

#[tokio::test]
async fn a_refusal_is_written_before_a_close_the_peer_already_sent() {
    let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
    peer.write_all(&frame(0x88, &4000u16.to_be_bytes()))
        .await
        .unwrap();
    refuse(&conn, &mut rd, 4401, b"relay entitlement required").await;
    let mut want = 4401u16.to_be_bytes().to_vec();
    want.extend_from_slice(b"relay entitlement required");
    assert_eq!(server_frame(&mut peer).await, (OP_CLOSE, want));
    assert!(abort.is_aborted());
}

#[tokio::test]
async fn the_drain_waits_for_this_side_s_close_frame() {
    let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
    peer.write_all(&frame(0x88, &4000u16.to_be_bytes()))
        .await
        .unwrap();
    let drain = tokio::spawn(async move { rd.drain_after_close().await });
    tokio::task::yield_now().await;
    conn.write_close(4404, b"").await.unwrap();
    drain.await.unwrap();
    // The relay's close went out, the peer's was not echoed, and the connection closed.
    assert_eq!(
        server_frame(&mut peer).await,
        (OP_CLOSE, 4404u16.to_be_bytes().to_vec())
    );
    assert!(abort.is_aborted());
}

#[tokio::test(start_paused = true)]
async fn a_stalled_control_payload_ends_the_connection_at_its_deadline() {
    let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
    let ping = frame(0x89, b"hello");
    peer.write_all(&ping[..ping.len() - 3]).await.unwrap();
    assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
    assert!(abort.is_aborted());
    assert!(conn.write_frame(OP_BINARY, b"x").await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_pong_stuck_past_the_deadline_ends_the_connection() {
    // The peer never reads and the pipe holds 16 bytes: the pong cannot be written whole.
    let (ours, mut theirs) = tokio::io::duplex(16);
    let (_, b) = budget(32 << 20);
    let abort = Abort::new();
    let (conn, mut rd) = split(ours, b, Arc::clone(&abort));
    let ping = frame(0x89, &[7; 100]);
    let writer = tokio::spawn(async move {
        let _ = theirs.write_all(&ping).await;
        theirs
    });
    assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
    assert!(abort.is_aborted());
    assert!(conn.write_frame(OP_BINARY, b"after").await.is_err());
    drop(writer.await.unwrap());
}

#[tokio::test(start_paused = true)]
async fn a_pong_that_cannot_get_the_write_lock_fails_alone() {
    // A 100-byte DATA frame is stuck in a 16-byte pipe the peer does not read: it holds the write lock. A pong
    // that times out waiting for the lock fails, the connection stays, and the DATA write finishes once the peer
    // reads (coder/websocket write.go:243-248: the lock wait fails before any I/O deadline is armed).
    let (ours, mut theirs) = tokio::io::duplex(16);
    let (_, b) = budget(32 << 20);
    let abort = Abort::new();
    let (conn, _rd) = split(ours, b, Arc::clone(&abort));
    let data = {
        let conn = Arc::clone(&conn);
        tokio::spawn(async move { conn.write_frame(OP_BINARY, &[9; 100]).await })
    };
    // Proceed once the DATA write holds the lock.
    while conn.w.try_lock().is_ok() {
        tokio::task::yield_now().await;
    }
    let pong = conn.write_control(OP_PONG, b"p").await;
    assert_eq!(pong.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(
        !abort.is_aborted(),
        "a lock wait past the deadline does not end the connection"
    );
    let (op, p) = server_frame(&mut theirs).await;
    assert_eq!((op, p.len()), (OP_BINARY, 100));
    data.await.unwrap().unwrap();
}

#[tokio::test]
async fn buffered_frames_are_not_read_after_an_abort() {
    let (_, _conn, mut rd, mut peer, abort) = pair(32 << 20);
    let mut bytes = frame(0x82, b"one");
    bytes.extend(frame(0x82, b"two"));
    peer.write_all(&bytes).await.unwrap();
    assert!(matches!(
        rd.next_message(MESSAGE_MAX).await,
        Read::Message { .. }
    ));
    abort.abort();
    assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
}

#[tokio::test]
async fn a_cancelled_read_gives_its_charge_back() {
    let (pool, _conn, mut rd, mut peer, _) = pair(1 << 30);
    let full = frame(0x82, &vec![1; 1 << 20]);
    peer.write_all(&full[..14 + (200 << 10)]).await.unwrap();
    {
        let read = rd.next_message(MESSAGE_MAX);
        tokio::pin!(read);
        let r = tokio::time::timeout(Duration::from_millis(200), read.as_mut()).await;
        assert!(r.is_err(), "the message is not whole");
        assert_eq!(pool.reading(), 100 << 10);
    }
    assert_eq!(pool.reading(), 0, "dropping the read gave its charge back");
}

#[test]
fn close_payloads_and_names_are_coder_s() {
    assert_eq!(close_payload(1005, b""), Vec::<u8>::new());
    assert_eq!(close_payload(4404, b""), 4404u16.to_be_bytes().to_vec());
    assert_eq!(
        close_payload(1002, &[b'x'; 124]),
        1011u16.to_be_bytes().to_vec()
    );
    assert_eq!(status_name(1000), "StatusNormalClosure");
    assert_eq!(status_name(1015), "StatusTLSHandshake");
    assert_eq!(status_name(1016), "StatusCode(1016)");
    assert!(valid_wire_close_code(1014) && valid_wire_close_code(4999));
    assert!(
        !valid_wire_close_code(1004)
            && !valid_wire_close_code(2999)
            && !valid_wire_close_code(5000)
    );
}
