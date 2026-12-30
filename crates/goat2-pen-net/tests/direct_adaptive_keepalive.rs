//! Adaptive pings of a direct session: 1 s while a phone says that something runs, 15 s while nothing does, and what was
//! always there for a client that did not ask for them.
#![cfg(unix)]

mod common;

use common::{eventually, identity, recv};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_net::clock::{Cancel, ManualClock};
use goat2_pen_net::conn::{BoxConn, LinkError, close_code};
use goat2_pen_net::direct::{DirectOptions, DirectServer};
use goat2_pen_net::limits::{
    DIRECT_IDLE_PING_INTERVAL, DIRECT_IDLE_PONG_TIMEOUT, DIRECT_LIVENESS_TICK, DIRECT_PING_INTERVAL,
};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::AcceptQueue;
use goat2_pen_proto::wire::{
    DIRECT_KEEPALIVE_ADAPTIVE, DIRECT_KEEPALIVE_HEADER, DIRECT_LINK_ACTIVE, DIRECT_LINK_IDLE,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Phone = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Link {
    clock: Arc<ManualClock>,
    server: Arc<DirectServer>,
    phone: Phone,
    session: BoxConn,
    /// The node answered the header of the phone.
    agreed: bool,
    life: Cancel,
}

/// An answered session of a phone that sends the header, or of one that does not know it.
async fn link(asks: bool) -> Link {
    let clock = ManualClock::new();
    let accept = AcceptQueue::new();
    let life = Cancel::new();
    let node_id = identity(77).node_id();
    let opts = DirectOptions {
        node_id: node_id.clone(),
        noise_pub: identity(77).noise_pub_b64(),
        accept: accept.clone(),
        life: life.clone(),
        logf: None,
        private_peers_only: false,
        ping_interval: Duration::ZERO,
        pong_timeout: Duration::ZERO,
    };
    let server = DirectServer::new(NetEnv::system().with_clock(clock.clone()), opts);
    let ln = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = ln.local_addr().expect("addr");
    let s = server.clone();
    tokio::spawn(async move { s.serve(ln).await });
    let mut req = format!("ws://{addr}/v1/client/{node_id}")
        .into_client_request()
        .expect("request");
    if asks {
        req.headers_mut().insert(
            DIRECT_KEEPALIVE_HEADER,
            DIRECT_KEEPALIVE_ADAPTIVE.parse().expect("value"),
        );
    }
    let (mut phone, answer) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect");
    let agreed = answer
        .headers()
        .get(DIRECT_KEEPALIVE_HEADER)
        .is_some_and(|v| v == DIRECT_KEEPALIVE_ADAPTIVE);
    phone
        .send(Message::binary(b"hi".to_vec()))
        .await
        .expect("first");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"hi");
    session.send(b"m2").await.expect("answer");
    assert_eq!(next(&mut phone).await, Message::binary(b"m2".to_vec()));
    let link = Link {
        clock,
        server,
        phone,
        session,
        agreed,
        life,
    };
    link.sleeps(DIRECT_PING_INTERVAL).await;
    link
}

async fn next(phone: &mut Phone) -> Message {
    tokio::time::timeout(Duration::from_secs(10), phone.next())
        .await
        .expect("in time")
        .expect("open")
        .expect("ok")
}

impl Link {
    /// The next thing due on the node is this far away.
    async fn sleeps(&self, left: Duration) {
        eventually(&format!("something due in {left:?}"), || {
            self.clock.next_sleep() == Some(left)
        })
        .await;
    }

    async fn says(&mut self, text: &str) {
        self.phone.send(Message::text(text)).await.expect("text");
    }

    /// The node pings now, and the phone answers.
    async fn answers_a_ping(&mut self) {
        let ping = next(&mut self.phone).await;
        assert!(matches!(ping, Message::Ping(_)), "{ping:?}");
        self.phone.flush().await.expect("pong");
    }

    async fn ends(self) {
        self.life.cancel();
        tokio::time::timeout(Duration::from_secs(5), self.server.wait())
            .await
            .expect("no task is left");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_at_rest_gets_a_ping_every_15_s_and_an_active_one_every_second() {
    let mut l = link(true).await;
    assert!(l.agreed);
    for _ in 0..2 {
        l.clock.advance(DIRECT_PING_INTERVAL);
        l.answers_a_ping().await;
        l.sleeps(DIRECT_PING_INTERVAL).await;
    }
    l.says(DIRECT_LINK_IDLE).await;
    l.sleeps(DIRECT_IDLE_PING_INTERVAL).await;
    for _ in 0..2 {
        l.clock.advance(DIRECT_IDLE_PING_INTERVAL);
        l.answers_a_ping().await;
        l.sleeps(DIRECT_IDLE_PING_INTERVAL).await;
    }
    // Work starts in the middle of the rest: the node asks at once, and then every second again.
    l.clock.advance(Duration::from_secs(5));
    l.says(DIRECT_LINK_ACTIVE).await;
    l.answers_a_ping().await;
    l.sleeps(DIRECT_PING_INTERVAL).await;
    l.ends().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_at_rest_that_speaks_itself_needs_no_ping() {
    let mut l = link(true).await;
    l.says(DIRECT_LINK_IDLE).await;
    l.sleeps(DIRECT_IDLE_PING_INTERVAL).await;
    l.clock.advance(Duration::from_secs(5));
    for _ in 0..4 {
        // The phone's own keepalive in front, every 10 s.
        l.clock.advance(Duration::from_secs(5));
        l.says("ping").await;
        assert_eq!(next(&mut l.phone).await, Message::text("pong"));
        // The wait ends where the older deadline was, and starts again from what was heard.
        l.clock.advance(Duration::from_secs(5));
        l.sleeps(Duration::from_secs(10)).await;
    }
    l.ends().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_session_at_rest_ends_within_20_s() {
    let mut l = link(true).await;
    l.says(DIRECT_LINK_IDLE).await;
    l.sleeps(DIRECT_IDLE_PING_INTERVAL).await;
    // From here on the phone is gone: nothing reads its socket.
    let mut took = DIRECT_IDLE_PING_INTERVAL;
    l.clock.advance(took);
    while l.server.counts() == (0, 1) && took < Duration::from_secs(30) {
        l.sleeps(DIRECT_LIVENESS_TICK).await;
        l.clock.advance(DIRECT_LIVENESS_TICK);
        took += DIRECT_LIVENESS_TICK;
        if took >= DIRECT_IDLE_PING_INTERVAL + DIRECT_IDLE_PONG_TIMEOUT {
            break;
        }
        assert_eq!(
            l.server.counts(),
            (0, 1),
            "a late pong still counts at {took:?}"
        );
    }
    assert_eq!(
        recv(&l.session).await,
        Err(LinkError::closed(close_code::TIMEOUT))
    );
    assert_eq!(took, Duration::from_millis(19_500));
    l.ends().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_answer_keeps_a_session_at_rest() {
    let mut l = link(true).await;
    l.says(DIRECT_LINK_IDLE).await;
    l.sleeps(DIRECT_IDLE_PING_INTERVAL).await;
    l.clock.advance(DIRECT_IDLE_PING_INTERVAL);
    // Four seconds, which is too long for an active session.
    for _ in 0..8 {
        l.sleeps(DIRECT_LIVENESS_TICK).await;
        l.clock.advance(DIRECT_LIVENESS_TICK);
    }
    l.answers_a_ping().await;
    l.sleeps(DIRECT_IDLE_PING_INTERVAL).await;
    assert_eq!(l.server.counts(), (0, 1));
    l.ends().await;
}

/// A phone without the header (an older app) and every desktop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_did_not_ask_keeps_the_ping_of_every_second() {
    let mut l = link(false).await;
    assert!(!l.agreed);
    for _ in 0..20 {
        l.clock.advance(DIRECT_PING_INTERVAL);
        l.answers_a_ping().await;
        l.sleeps(DIRECT_PING_INTERVAL).await;
    }
    // It does not know these texts either: they end the socket, as any other text.
    l.says(DIRECT_LINK_IDLE).await;
    assert_eq!(
        recv(&l.session).await,
        Err(LinkError::closed(close_code::UNSUPPORTED_DATA))
    );
    l.ends().await;
}
