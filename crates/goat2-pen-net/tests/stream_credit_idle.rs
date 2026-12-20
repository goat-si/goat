//! Deterministic tests for Pen 2 1s idle flow-control credit return and per-frame
//! credit-channel priority separation under outbound data backpressure.

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::ManualClock;
use goat2_pen_net::conn::{BoxConn, CONFIRMED_QUEUE_LIMIT, Link, LinkError, pipe};
use goat2_pen_net::limits::{STREAM_CREDIT_EVERY, STREAM_CREDIT_IDLE_FLUSH};
use goat2_pen_net::splice::{TYPE_CREDIT, TYPE_DATA, TYPE_FIN, splice_with_clock};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

#[tokio::test]
async fn idle_credit_flushes_at_1s_below_coalescing_threshold() {
    assert_eq!(STREAM_CREDIT_IDLE_FLUSH, Duration::from_secs(1));
    let clock = ManualClock::new();
    let (a, b) = pipe();
    a.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
    b.set_queue_limit(CONFIRMED_QUEUE_LIMIT);

    let (mut app_in_tx, app_in_rx) = tokio::io::duplex(64 << 10);
    let (app_out_tx, mut app_out_rx) = tokio::io::duplex(64 << 10);

    let b2 = b.clone();
    let c2 = clock.clone();
    let task =
        tokio::spawn(async move { splice_with_clock(&b2, app_in_rx, app_out_tx, true, c2).await });

    // Send 10 KiB (< STREAM_CREDIT_EVERY = 64 KiB) and go idle.
    let payload = vec![b'a'; 10 << 10];
    let mut rec = Vec::with_capacity(1 + payload.len());
    rec.push(TYPE_DATA);
    rec.extend_from_slice(&payload);
    a.send(&rec).await.expect("send data");

    // Read all 10 KiB from the spliced writer so writer has consumed it and goes idle.
    let mut buf = vec![0u8; payload.len()];
    app_out_rx
        .read_exact(&mut buf)
        .await
        .expect("read consumed");
    assert_eq!(buf, payload);

    // Wait until writer arms its 1s idle credit sleeper on ManualClock.
    clock.wait_for_sleepers(1).await;
    assert_eq!(clock.next_sleep(), Some(Duration::from_secs(1)));

    // A 0-byte DATA record must neither flush credit early nor reset/leak the timer.
    a.send(&[TYPE_DATA]).await.expect("send empty data");
    tokio::task::yield_now().await;
    assert_eq!(clock.sleepers(), 1);

    // Advance 999 ms -> still no credit.
    clock.advance(Duration::from_millis(999));
    tokio::task::yield_now().await;
    assert_eq!(clock.sleepers(), 1);

    // Advance final 1 ms -> idle credit flushes immediately!
    clock.advance(Duration::from_millis(1));
    let credit_rec = tokio::time::timeout(Duration::from_secs(5), a.recv())
        .await
        .expect("credit arrives")
        .expect("recv credit");
    assert_eq!(credit_rec.len(), 5);
    assert_eq!(credit_rec[0], TYPE_CREDIT);
    let credited = u32::from_le_bytes(credit_rec[1..5].try_into().expect("4 bytes")) as usize;
    assert_eq!(credited, payload.len());
    assert!(credited < STREAM_CREDIT_EVERY);

    // Finish cleanly.
    app_in_tx.shutdown().await.expect("shutdown input");
    a.send(&[TYPE_FIN]).await.expect("send fin");
    let fin = a.recv().await.expect("recv fin");
    assert_eq!(fin, vec![TYPE_FIN]);
    assert_eq!(task.await.expect("join"), Ok(()));
}

/// Wraps a Link and pauses the first outbound DATA send until `release` notifies.
struct BackpressuredLink {
    inner: BoxConn,
    first_data_entered: Notify,
    release: Notify,
    stalled_once: Mutex<bool>,
}

impl BackpressuredLink {
    fn new(inner: BoxConn) -> Arc<Self> {
        Arc::new(Self {
            inner,
            first_data_entered: Notify::new(),
            release: Notify::new(),
            stalled_once: Mutex::new(false),
        })
    }
}

impl Link for BackpressuredLink {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let should_block = if p.first() == Some(&TYPE_DATA) {
                let mut guard = self.stalled_once.lock().expect("lock");
                if !*guard {
                    *guard = true;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if should_block {
                self.first_data_entered.notify_waiters();
                self.release.notified().await;
            }
            self.inner.send(p).await
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        self.inner.recv()
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.inner.close(code)
    }
}

#[tokio::test]
async fn credit_delivered_ahead_of_backpressured_outbound_data_queue() {
    let clock = ManualClock::new();
    let (a, b) = pipe();
    a.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
    b.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
    let gated = BackpressuredLink::new(b);

    let (mut app_in_tx, app_in_rx) = tokio::io::duplex(256 << 10);
    let (app_out_tx, mut app_out_rx) = tokio::io::duplex(64 << 10);

    let g2 = gated.clone();
    let c2 = clock.clone();
    let splice_task =
        tokio::spawn(async move { splice_with_clock(&*g2, app_in_rx, app_out_tx, true, c2).await });

    // Feed many 16 KiB outbound chunks so sender saturates the bounded outbound data channel.
    let entered = gated.first_data_entered.notified();
    let feed_task = tokio::spawn(async move {
        let chunk = vec![b'x'; 16 << 10];
        for _ in 0..12 {
            app_in_tx.write_all(&chunk).await.expect("write out");
        }
        app_in_tx.shutdown().await.expect("shutdown out");
    });

    // Wait until the first DATA frame is stalled inside BackpressuredLink::send.
    entered.await;
    // Let sender run to fill the bounded outbound data queue.
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    // Peer sends sub-threshold 8 KiB DATA and idles for 1s.
    let in_payload = vec![b'r'; 8 << 10];
    let mut rec = Vec::with_capacity(1 + in_payload.len());
    rec.push(TYPE_DATA);
    rec.extend_from_slice(&in_payload);
    a.send(&rec).await.expect("send in");

    let mut got = vec![0u8; in_payload.len()];
    app_out_rx.read_exact(&mut got).await.expect("read in");
    assert_eq!(got, in_payload);

    clock.wait_for_sleepers(1).await;
    clock.advance(Duration::from_secs(1));
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    // Release the stalled first DATA send: frame 0 is that DATA, frame 1 MUST be TYPE_CREDIT!
    gated.release.notify_waiters();

    let f0 = a.recv().await.expect("frame 0");
    assert_eq!(f0.first(), Some(&TYPE_DATA));
    let f1 = a.recv().await.expect("frame 1");
    assert_eq!(
        f1.first(),
        Some(&TYPE_CREDIT),
        "CREDIT must preempt queued outbound DATA frames"
    );
    let credited = u32::from_le_bytes(f1[1..5].try_into().expect("4 bytes")) as usize;
    assert_eq!(credited, in_payload.len());

    // Finish stream cleanly.
    a.send(&[TYPE_FIN]).await.expect("send fin");
    loop {
        let f = a.recv().await.expect("drain");
        if f == vec![TYPE_FIN] {
            break;
        }
    }
    feed_task.await.expect("feed join");
    assert_eq!(splice_task.await.expect("splice join"), Ok(()));
}

#[tokio::test]
async fn idle_credit_timer_cleaned_up_on_stream_close() {
    let clock = ManualClock::new();
    let (a, b) = pipe();
    a.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
    b.set_queue_limit(CONFIRMED_QUEUE_LIMIT);

    let (_keep_in, app_in_rx) = tokio::io::duplex(1024);
    let (app_out_tx, mut app_out_rx) = tokio::io::duplex(1024);

    let b2 = b.clone();
    let c2 = clock.clone();
    let task =
        tokio::spawn(async move { splice_with_clock(&b2, app_in_rx, app_out_tx, true, c2).await });

    a.send(&[TYPE_DATA, b'h', b'i']).await.expect("send");
    let mut got = [0u8; 2];
    app_out_rx.read_exact(&mut got).await.expect("read");
    assert_eq!(&got, b"hi");

    clock.wait_for_sleepers(1).await;
    assert_eq!(clock.sleepers(), 1);

    // Close the link before 1s elapses -> splice exits and drops the idle timer immediately.
    a.close(4404).await;
    let err = task.await.expect("join").expect_err("closed 4404");
    assert_eq!(err.err.code(), 4404);
    assert_eq!(clock.sleepers(), 0, "idle credit timer leaked on close");
}
