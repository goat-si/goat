//! Timers in isolation: the MagicDNS UDP resend (`resolve.go` `DefaultRetry`), and the advertiser's re-announce at
//! TTL/2 with its one-second floor (`discovery.go` `effectiveReannounceInterval`). The resolver runs against a
//! loopback server and counts the queries it sees; the advertiser runs on Tokio's paused clock.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use goat2_pen_discovery::magicdns::{self, Family, Resolver};
use goat2_pen_discovery::mdns::{
    Advertiser, AdvertiserOptions, MemoryBus, MemoryTransport, PacketSource, Record,
};
use tokio::net::UdpSocket;

/// A resolver that drops the first `drop_first` queries and answers the rest with 100.64.0.1; returns its address
/// and the number of queries it saw.
async fn flaky_server(drop_first: usize) -> (SocketAddr, Arc<AtomicUsize>) {
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = udp.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&seen);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 512];
        while let Ok((n, from)) = udp.recv_from(&mut buf).await {
            if count.fetch_add(1, Ordering::SeqCst) < drop_first {
                continue;
            }
            // The answer: our header bits on the query's id and question, then one A record pointing at it.
            let mut b = buf[..n].to_vec();
            b[2] = 0x81;
            b[3] = 0x80;
            b[6..8].copy_from_slice(&1u16.to_be_bytes());
            b.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 100, 64, 0, 1]);
            let _ = udp.send_to(&b, from).await;
        }
    });
    (addr, seen)
}

#[tokio::test]
async fn an_unanswered_query_is_sent_again() {
    let (server, seen) = flaky_server(2).await;
    let r = Resolver {
        server: Some(server),
        timeout: Duration::from_secs(5),
        retry: Duration::from_millis(50),
    };
    let addrs = r.lookup("node.tailnet.ts.net", Family::V4).await.unwrap();
    assert_eq!(
        addrs,
        vec!["100.64.0.1".parse::<std::net::IpAddr>().unwrap()]
    );
    // Two dropped queries, answered from the third send on (a slow answer may cross one more resend).
    let sent = seen.load(Ordering::SeqCst);
    assert!(sent >= 3, "{sent} queries");
}

#[tokio::test]
async fn no_resend_before_the_retry_interval() {
    // A retry longer than the whole lookup: the one query goes unanswered and the lookup times out.
    let (server, seen) = flaky_server(1).await;
    let r = Resolver {
        server: Some(server),
        timeout: Duration::from_millis(300),
        retry: Duration::from_secs(30),
    };
    let err = r
        .lookup("node.tailnet.ts.net", Family::V4)
        .await
        .unwrap_err();
    assert!(matches!(err, magicdns::Error::Timeout), "{err:?}");
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}

/// Moves the paused clock by d in 10 ms steps, letting the advertiser's task run after each step.
async fn pass(d: Duration) {
    let step = Duration::from_millis(10);
    let mut left = d;
    while !left.is_zero() {
        let s = step.min(left);
        tokio::time::advance(s).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        left -= s;
    }
}

fn announcements(listener: &MemoryTransport) -> usize {
    std::iter::from_fn(|| listener.try_recv())
        .filter(|(_, from)| *from == PacketSource::Other("advertiser".into()))
        .count()
}

async fn advertiser(ttl: u32) -> (Advertiser<MemoryTransport>, MemoryTransport) {
    let bus = MemoryBus::new();
    let listener = bus.join("listener");
    let rec = Record {
        instance: "a".into(),
        node_id: "n-a".into(),
        port: 1,
        addresses: vec!["10.0.0.2".parse().unwrap()],
        ttl,
        ..Default::default()
    };
    let adv = Advertiser::new(
        rec,
        Arc::new(bus.join("advertiser")),
        AdvertiserOptions::default(),
    )
    .unwrap();
    adv.start().await.unwrap();
    (adv, listener)
}

#[tokio::test(start_paused = true)]
async fn reannounces_at_half_the_ttl() {
    let (adv, listener) = advertiser(120).await;
    assert_eq!(announcements(&listener), 1, "the start announcement");
    pass(Duration::from_millis(59_900)).await;
    assert_eq!(announcements(&listener), 0);
    pass(Duration::from_millis(200)).await;
    assert_eq!(announcements(&listener), 1, "at 60 s");
    pass(Duration::from_secs(60)).await;
    assert_eq!(announcements(&listener), 1, "at 120 s");
    adv.stop().await.unwrap();
    assert_eq!(announcements(&listener), 1, "the goodbye");
}

#[tokio::test(start_paused = true)]
async fn reannounce_has_a_one_second_floor() {
    let (adv, listener) = advertiser(1).await;
    assert_eq!(announcements(&listener), 1);
    pass(Duration::from_millis(900)).await;
    assert_eq!(
        announcements(&listener),
        0,
        "half of a 1 s TTL is raised to 1 s"
    );
    pass(Duration::from_millis(200)).await;
    assert_eq!(announcements(&listener), 1);
    adv.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn dropping_every_handle_ends_the_serve_loop() {
    let (adv, listener) = advertiser(120).await;
    assert_eq!(announcements(&listener), 1);
    // Let the serve loop start before the last handle goes.
    pass(Duration::from_secs(1)).await;
    drop(adv);
    pass(Duration::from_secs(120)).await;
    assert_eq!(
        announcements(&listener),
        0,
        "no re-announce from a dropped advertiser"
    );
}
