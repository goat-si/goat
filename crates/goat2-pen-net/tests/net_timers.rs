//! P1-D timers under the injected clock: every wait below fires only when the test moves a [`ManualClock`], so each
//! assertion pins one Go constant (see `src/limits.rs` for the `path:line` of each). The relays here are a scripted
//! Rust fake (uplink backoff and watchdog), the crate's own direct listener, and a `goat2-pen-rust relay serve --plain` child
//! (tunnel idle and sleep detection).
#![cfg(unix)]

mod common;

use common::{Node, PenRelay, eventually, first_message, identity, recv};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_net::clock::{Cancel, ManualClock, fixed_jitter};
use goat2_pen_net::conn::{LinkError, close_code};
use goat2_pen_net::direct::{DirectOptions, DirectServer};
use goat2_pen_net::limits::*;
use goat2_pen_net::socket::{DialOptions, NetEnv, dial, dial_direct};
use goat2_pen_net::tunnels::{TunnelOptions, Tunnels};
use goat2_pen_net::uplink::{AcceptQueue, UplinkOptions};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// What the fake relay does with one connection.
enum Script {
    /// Take the TCP connection and never answer on it.
    Silent,
    /// Drops the TCP connection at once.
    Refuse,
    /// Answers the WebSocket upgrade request with a raw HTTP status (e.g. 404, 410, 503) and closes.
    HttpStatus(u16),
    /// Upgrades, sends a challenge, reads the answer, then serves until `hold` fires (answering "ping" with "pong"
    /// when `pongs`), and ends with a 1000 close.
    Auth {
        hold: oneshot::Receiver<()>,
        pongs: bool,
    },
    /// Upgrades and authenticates, offers in-band renewal once `offer` fires, accepts the token "good" and refuses
    /// any other with the reason "expired", and holds the socket open.
    Renew { offer: oneshot::Receiver<()> },
    /// Upgrades, sends a WebSocket ping before the challenge, then authenticates and holds the socket open.
    PingFirst,
}

/// A fake relay that follows one script entry per connection.
async fn fake_relay(script: Vec<Script>) -> (String, mpsc::UnboundedReceiver<&'static str>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    let (tx, rx) = mpsc::unbounded_channel();
    let mut script: VecDeque<Script> = script.into();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Some(step) = script.pop_front() {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            match step {
                Script::Refuse => {
                    drop(tcp);
                    let _ = tx.send("refused");
                }
                Script::HttpStatus(status) => {
                    let mut tcp = tcp;
                    let reason = match status {
                        404 => "Not Found",
                        410 => "Gone",
                        503 => "Service Unavailable",
                        _ => "Error",
                    };
                    let body = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let mut buf = [0u8; 1024];
                    let _ = tcp.read(&mut buf).await;
                    let _ = tcp.write_all(body.as_bytes()).await;
                    let _ = tcp.shutdown().await;
                    let _ = tx.send(match status {
                        404 => "http-404",
                        410 => "http-410",
                        503 => "http-503",
                        _ => "http-other",
                    });
                }
                Script::Silent => {
                    held.push(tcp);
                    let _ = tx.send("silent");
                }
                Script::PingFirst => {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
                        ws.send(Message::Ping(b"early".to_vec().into()))
                            .await
                            .expect("ping");
                        ws.send(Message::binary(vec![7u8; 32]))
                            .await
                            .expect("challenge");
                        // The next message must be the answer (signPub and signature), not a pong to the early ping.
                        let answer = loop {
                            match ws.next().await {
                                Some(Ok(Message::Binary(b))) => break b,
                                Some(Ok(_)) => continue,
                                _ => return,
                            }
                        };
                        assert_eq!(answer.len(), 96, "the challenge answer");
                        let _ = tx.send("authed");
                        while let Some(Ok(_)) = ws.next().await {}
                    });
                }
                Script::Renew { offer } => {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
                        ws.send(Message::binary(vec![7u8; 32]))
                            .await
                            .expect("challenge");
                        let _answer = ws.next().await;
                        let _ = tx.send("authed");
                        let _ = offer.await;
                        ws.send(Message::text("cap:1:auth-refresh"))
                            .await
                            .expect("cap");
                        let _ = tx.send("offered");
                        while let Some(Ok(m)) = ws.next().await {
                            let Message::Text(t) = m else { continue };
                            let Some(rest) = t.as_str().strip_prefix("auth:") else {
                                continue;
                            };
                            let (seq, tok) = rest.split_once(':').expect("seq:token");
                            let reply = if tok == "good" {
                                format!("auth-ok:{seq}:1767225600")
                            } else {
                                format!("auth-no:{seq}:expired")
                            };
                            let _ = ws.send(Message::text(reply)).await;
                        }
                    });
                }
                Script::Auth { hold, pongs } => {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
                        ws.send(Message::binary(vec![7u8; 32]))
                            .await
                            .expect("challenge");
                        let _answer = ws.next().await;
                        let _ = tx.send("authed");
                        let mut hold = hold;
                        loop {
                            tokio::select! {
                                _ = &mut hold => break,
                                m = ws.next() => match m {
                                    Some(Ok(Message::Text(t))) if t.as_str() == "ping" && pongs => {
                                        let _ = ws.send(Message::text("pong")).await;
                                    }
                                    Some(Ok(_)) => {}
                                    _ => return,
                                },
                            }
                        }
                        let _ = ws.close(None).await;
                    });
                }
            }
        }
    });
    (url, rx)
}

/// An uplink on `clock` that reports each reconnect delay it logs.
fn logged_uplink(
    url: &str,
    clock: Arc<ManualClock>,
    per_mille: u64,
) -> (Node, mpsc::UnboundedReceiver<String>) {
    logged_uplink_with(url, clock, per_mille, UplinkOptions::default())
}

fn logged_uplink_with(
    url: &str,
    clock: Arc<ManualClock>,
    per_mille: u64,
    base: UplinkOptions,
) -> (Node, mpsc::UnboundedReceiver<String>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let opts = UplinkOptions {
        logf: Some(Arc::new(move |l| {
            let _ = tx.send(l.to_owned());
        })),
        ..base
    };
    let env = NetEnv::system()
        .with_clock(clock)
        .with_jitter(fixed_jitter(per_mille));
    (Node::start(url, identity(40), env, opts), rx)
}

async fn next_delay(logs: &mut mpsc::UnboundedReceiver<String>) -> String {
    loop {
        let l = tokio::time::timeout(Duration::from_secs(10), logs.recv())
            .await
            .expect("a log line within 10 s")
            .expect("logs open");
        if let Some((_, d)) = l.rsplit_once("reconnecting in ") {
            return d.to_owned();
        }
    }
}

async fn next_pong(p: &mut mpsc::UnboundedReceiver<Duration>) -> Duration {
    tokio::time::timeout(Duration::from_secs(10), p.recv())
        .await
        .expect("a pong within 10 s")
        .expect("pongs open")
}

/// Fires the uplink's backoff sleep once it is the only timer waiting.
async fn fire(clock: &ManualClock, expect: Duration) {
    // Event driven: a timer of the previous socket may still be going away when the backoff starts.
    let due =
        tokio::time::timeout(Duration::from_secs(10), clock.wait_for_next_sleep(expect)).await;
    assert!(
        due.is_ok(),
        "the next timer is the backoff of {expect:?}, not {:?}",
        clock.next_sleep()
    );
    clock.advance(expect);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uplink_backoff_doubles_from_500_ms_to_30_s_at_the_top_of_its_jitter() {
    let (url, mut events) = fake_relay((0..9).map(|_| Script::Refuse).collect()).await;
    let clock = ManualClock::new();
    let (_node, mut logs) = logged_uplink(&url, clock.clone(), 1000);
    let want = [500u64, 1000, 2000, 4000, 8000, 16000, 30000, 30000];
    for ms in want {
        assert_eq!(events.recv().await, Some("refused"));
        assert_eq!(
            next_delay(&mut logs).await,
            format!("{:?}", Duration::from_millis(ms))
        );
        // No redial happens until the injected clock passes the delay.
        assert!(events.try_recv().is_err());
        fire(&clock, Duration::from_millis(ms)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uplink_backoff_draws_from_the_upper_half_and_resets_after_an_uplink_that_lasted_10_s() {
    let (h1, h1rx) = oneshot::channel();
    let (h2, h2rx) = oneshot::channel();
    let script = vec![
        Script::Refuse,
        Script::Refuse,
        Script::Auth {
            hold: h1rx,
            pongs: true,
        },
        Script::Auth {
            hold: h2rx,
            pongs: true,
        },
        Script::Refuse,
    ];
    let (url, mut events) = fake_relay(script).await;
    let clock = ManualClock::new();
    // The bottom of the jitter window: each delay is half its step.
    let (mut node, mut logs) = logged_uplink(&url, clock.clone(), 0);
    assert_eq!(events.recv().await, Some("refused"));
    assert_eq!(next_delay(&mut logs).await, "250ms");
    fire(&clock, Duration::from_millis(250)).await;
    assert_eq!(events.recv().await, Some("refused"));
    assert_eq!(next_delay(&mut logs).await, "500ms");
    fire(&clock, Duration::from_millis(500)).await;
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
    // The uplink holds for more than BACKOFF_RESET_AFTER on the injected clock, then drops.
    clock.advance(BACKOFF_RESET_AFTER + Duration::from_millis(1));
    let _ = h1.send(());
    assert!(!node.next_state().await);
    assert_eq!(
        next_delay(&mut logs).await,
        "250ms",
        "the step went back to MIN_BACKOFF"
    );
    fire(&clock, Duration::from_millis(250)).await;
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
    // A short-lived uplink keeps doubling.
    let _ = h2.send(());
    assert!(!node.next_state().await);
    assert_eq!(next_delay(&mut logs).await, "500ms");
}

/// A relay that takes the socket and never sends its challenge ends each attempt at AUTH_TIMEOUT. That time
/// counted as an uplink that lasted, so the backoff started over on every attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uplink_backoff_keeps_doubling_when_the_relay_never_answers() {
    let (url, mut events) = fake_relay((0..6).map(|_| Script::Silent).collect()).await;
    let clock = ManualClock::new();
    let (_node, mut logs) = logged_uplink(&url, clock.clone(), 1000);
    for ms in [500u64, 1000, 2000, 4000, 8000] {
        assert_eq!(events.recv().await, Some("silent"));
        tokio::time::timeout(Duration::from_secs(10), clock.wait_for_sleepers(1))
            .await
            .expect("the attempt waits on its deadline");
        // Past AUTH_TIMEOUT, and so past BACKOFF_RESET_AFTER.
        clock.advance(BACKOFF_RESET_AFTER + Duration::from_millis(1));
        assert_eq!(
            next_delay(&mut logs).await,
            format!("{:?}", Duration::from_millis(ms))
        );
        fire(&clock, Duration::from_millis(ms)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uplink_that_hears_nothing_for_two_ping_intervals_redials_and_one_answered_with_pongs_stays()
 {
    let (_quiet_hold, quiet) = oneshot::channel();
    let (_live_hold, live) = oneshot::channel();
    let script = vec![
        Script::Auth {
            hold: quiet,
            pongs: false,
        },
        Script::Auth {
            hold: live,
            pongs: true,
        },
    ];
    let (url, mut events) = fake_relay(script).await;
    let clock = ManualClock::new();
    let (pong_tx, mut pongs) = mpsc::unbounded_channel();
    let base = UplinkOptions {
        on_pong: Some(Arc::new(move |rtt| {
            let _ = pong_tx.send(rtt);
        })),
        ..UplinkOptions::default()
    };
    let (mut node, mut logs) = logged_uplink_with(&url, clock.clone(), 1000, base);
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
    // The pinger (30 s) and the watchdog (60 s) wait on the clock.
    clock.wait_for_sleepers(2).await;
    clock.advance(PING_INTERVAL);
    clock.wait_for_sleepers(2).await;
    clock.advance(PING_INTERVAL - Duration::from_millis(1));
    assert!(
        node.states.try_recv().is_err(),
        "still up just before two intervals"
    );
    clock.advance(Duration::from_millis(1));
    assert!(!node.next_state().await, "silent for two ping intervals");
    let l = next_delay(&mut logs).await;
    assert_eq!(l, "500ms");
    fire(&clock, Duration::from_millis(500)).await;
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
    // This relay answers every ping: four intervals pass and the uplink stays. Each pong is in before the clock moves
    // on, and the round trip it reports is on the injected clock (zero: the clock stood still).
    assert_eq!(
        next_pong(&mut pongs).await,
        Duration::ZERO,
        "the first ping goes out at once"
    );
    for _ in 0..4 {
        clock.wait_for_sleepers(2).await;
        clock.advance(PING_INTERVAL);
        assert_eq!(next_pong(&mut pongs).await, Duration::ZERO);
    }
    assert!(
        node.states.try_recv().is_err(),
        "the answered uplink stayed up"
    );
}

fn direct(clock: &Arc<ManualClock>) -> (Arc<DirectServer>, Arc<AcceptQueue>, Cancel) {
    let accept = AcceptQueue::new();
    let life = Cancel::new();
    let opts = DirectOptions {
        node_id: identity(50).node_id(),
        noise_pub: identity(50).noise_pub_b64(),
        accept: accept.clone(),
        life: life.clone(),
        logf: None,
        private_peers_only: true,
        ping_interval: Duration::ZERO,
        pong_timeout: Duration::ZERO,
    };
    (
        DirectServer::new(NetEnv::system().with_clock(clock.clone()), opts),
        accept,
        life,
    )
}

async fn serve(server: &Arc<DirectServer>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("ws://{}", l.local_addr().expect("addr"));
    let s = server.clone();
    tokio::spawn(async move { s.serve(l).await });
    url
}

#[tokio::test]
async fn direct_handshake_buckets_refill_on_the_clock() {
    let clock = ManualClock::new();
    let (s, _accept, _life) = direct(&clock);
    for _ in 0..DIRECT_HANDSHAKE_BURST {
        assert!(s.take_handshake("10.0.0.1"));
    }
    assert!(
        !s.take_handshake("10.0.0.1"),
        "the address's burst is spent"
    );
    // One token per 1/16 s.
    clock.advance(Duration::from_millis(62));
    assert!(!s.take_handshake("10.0.0.1"));
    clock.advance(Duration::from_millis(1));
    assert!(s.take_handshake("10.0.0.1"));
    // The listener's own bucket: 256 in all, without time passing.
    let clock = ManualClock::new();
    let (s, _accept, _life) = direct(&clock);
    for a in 0..4 {
        for _ in 0..DIRECT_HANDSHAKE_BURST {
            assert!(s.take_handshake(&format!("10.0.0.{a}")));
        }
    }
    assert!(
        !s.take_handshake("10.9.9.9"),
        "the listener's burst is spent"
    );
    clock.advance(Duration::from_millis(16));
    assert!(s.take_handshake("10.9.9.9"), "64 per second in all");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_session_flows_and_the_listener_answers_node_and_health() {
    let clock = ManualClock::new();
    let (s, accept, life) = direct(&clock);
    let url = serve(&s).await;
    let env = NetEnv::system().with_clock(clock.clone());
    let node_id = identity(50).node_id();
    let c = dial_direct(&env, &url, &node_id)
        .await
        .expect("dial direct");
    assert_eq!(c.relay().as_deref(), Some("direct"));
    c.send(b"\x01first").await.expect("send");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("session");
    assert_eq!(recv(&session).await.expect("first"), b"\x01first");
    assert_eq!(s.counts(), (1, 0));
    session.send(b"answer").await.expect("answer");
    assert_eq!(s.counts(), (0, 1));
    assert_eq!(recv(&c).await.expect("answer"), b"answer");
    c.send(&vec![9u8; 100_000])
        .await
        .expect("an answered session takes large messages");
    assert_eq!(recv(&session).await.expect("large").len(), 100_000);
    session.close(close_code::NOT_ADMITTED).await;
    assert_eq!(
        recv(&c).await,
        Err(LinkError::closed(close_code::NOT_ADMITTED))
    );
    eventually("the slot is back", || s.counts() == (0, 0)).await;
    // Discovery and health, as Go's json.Encoder writes them.
    let http = |path: &'static str| {
        let addr = url.trim_start_matches("ws://").to_owned();
        async move {
            let mut t = tokio::net::TcpStream::connect(addr).await.expect("tcp");
            t.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                .await
                .expect("req");
            let mut out = String::new();
            t.read_to_string(&mut out).await.expect("resp");
            out
        }
    };
    let node = http("/v1/node").await;
    assert!(node.starts_with("HTTP/1.1 200"), "{node}");
    assert!(
        node.ends_with(&format!(
            "{{\"node\":\"{node_id}\",\"noisePub\":\"{}\"}}\n",
            identity(50).noise_pub_b64()
        )),
        "{node}"
    );
    assert!(
        http("/healthz")
            .await
            .ends_with("{\"direct\":true,\"ok\":true}\n")
    );
    assert!(http("/v1/client/other").await.starts_with("HTTP/1.1 404"));
    assert!(
        http(Box::leak(format!("/v1/client/{node_id}").into_boxed_str()))
            .await
            .starts_with("HTTP/1.1 426")
    );
    life.cancel();
    tokio::time::timeout(Duration::from_secs(10), s.wait())
        .await
        .expect("wait returns once sockets ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_first_message_pending_and_size_rules() {
    let clock = ManualClock::new();
    let (s, accept, _life) = direct(&clock);
    let url = serve(&s).await;
    let env = NetEnv::system().with_clock(clock.clone());
    let node_id = identity(50).node_id();
    // Silent for DIRECT_FIRST_MESSAGE_TIMEOUT: closed 4408, slot back.
    let silent = dial_direct(&env, &url, &node_id).await.expect("dial");
    let parked = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    eventually("one pending slot", || s.counts() == (1, 0)).await;
    clock.advance(DIRECT_FIRST_MESSAGE_TIMEOUT - Duration::from_millis(1));
    assert_eq!(s.counts(), (1, 0));
    clock.advance(Duration::from_millis(1));
    assert_eq!(
        recv(&silent).await,
        Err(LinkError::closed(close_code::TIMEOUT))
    );
    eventually("the slot is back", || s.counts() == (0, 0)).await;
    drop(parked);
    // A first message but no answer within DIRECT_PENDING_TIMEOUT: closed 4408. The message is in first, so the
    // first-message timer (3 s) is stopped and only the pending one can end it.
    let c = dial_direct(&env, &url, &node_id).await.expect("dial");
    c.send(b"\x01m1").await.expect("m1");
    let held = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&held).await.expect("m1"), b"\x01m1");
    clock.advance(DIRECT_FIRST_MESSAGE_TIMEOUT + Duration::from_millis(1));
    assert_eq!(s.counts(), (1, 0), "past 3 s the socket is still pending");
    clock.advance(DIRECT_PENDING_TIMEOUT - DIRECT_FIRST_MESSAGE_TIMEOUT - Duration::from_millis(2));
    assert_eq!(s.counts(), (1, 0), "just before 10 s it is still pending");
    clock.advance(Duration::from_millis(1));
    assert_eq!(recv(&c).await, Err(LinkError::closed(close_code::TIMEOUT)));
    // Two messages before the answer: 4408.
    let c = dial_direct(&env, &url, &node_id).await.expect("dial");
    c.send(b"\x01one").await.expect("one");
    c.send(b"\x01two").await.expect("two");
    assert_eq!(recv(&c).await, Err(LinkError::closed(close_code::TIMEOUT)));
    // An empty message: 4400. A first message past 4096 bytes: 1009.
    let c = dial_direct(&env, &url, &node_id).await.expect("dial");
    c.send(b"").await.expect("empty");
    assert_eq!(recv(&c).await, Err(LinkError::closed(close_code::CRYPTO)));
    let c = dial_direct(&env, &url, &node_id).await.expect("dial");
    c.send(&vec![1u8; DIRECT_FIRST_MESSAGE + 1])
        .await
        .expect("big");
    assert_eq!(
        recv(&c).await,
        Err(LinkError::closed(close_code::MESSAGE_TOO_BIG))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_client_that_stops_answering_pings_is_closed_4408_after_the_pong_timeout() {
    let clock = ManualClock::new();
    let (s, accept, _life) = direct(&clock);
    let url = serve(&s).await;
    let node_id = identity(50).node_id();
    // A raw client that never reads after the answer: its WebSocket layer never sends a pong.
    let ws_url = format!("{url}/v1/client/{node_id}");
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await.expect("ws");
    ws.send(Message::binary(b"\x01hi".to_vec()))
        .await
        .expect("first");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"answer").await.expect("answer");
    eventually("the keepalive waits", || {
        clock.next_sleep() == Some(DIRECT_PING_INTERVAL)
    })
    .await;
    clock.advance(DIRECT_PING_INTERVAL);
    let ticks = (DIRECT_PONG_TIMEOUT.as_millis() / DIRECT_LIVENESS_TICK.as_millis()) as usize;
    for _ in 0..ticks {
        eventually("the liveness tick arms", || {
            clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
        })
        .await;
        clock.advance(DIRECT_LIVENESS_TICK);
    }
    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::TIMEOUT))
    );
    eventually("the slot is back", || s.counts() == (0, 0)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tunnel_without_sessions_closes_after_30_s_and_a_device_sleep_takes_a_fresh_one() {
    let relay = PenRelay::spawn(&["--enable-v2-tunnel"]);
    // The tunnels run on the injected clock; client sockets (the first dial) on the system clock, so every timer on the
    // injected clock is a tunnel's.
    let clock = ManualClock::new();
    let env = NetEnv::system();
    let mut node = Node::start(
        &relay.url(),
        identity(60),
        NetEnv::system(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    let tunnels = Tunnels::new(
        env.clone().with_clock(clock.clone()),
        TunnelOptions::default(),
    );
    let opts = DialOptions {
        tunnels: Some(tunnels.clone()),
        ..DialOptions::default()
    };
    let c = dial(&env, &relay.url(), &node.node_id, &opts)
        .await
        .expect("first dial (a socket; the probe starts)");
    c.close(close_code::NORMAL).await;
    eventually("the probe finds the tunnel", || {
        tunnels.supported(&relay.url())
    })
    .await;
    assert_eq!(
        tunnels.open_tunnels(),
        1,
        "the probe's tunnel stays for its idle time"
    );
    // The probe's tunnel waits on two timers: its pinger and its idle close (both 30 s).
    let armed = tokio::time::timeout(Duration::from_secs(10), clock.wait_for_sleepers(2)).await;
    assert!(armed.is_ok(), "the idle close is armed");
    assert_eq!(clock.next_sleep(), Some(TUNNEL_IDLE_CLOSE));
    clock.advance(TUNNEL_IDLE_CLOSE - Duration::from_millis(1));
    assert_eq!(tunnels.open_tunnels(), 1);
    clock.advance(Duration::from_millis(1));
    eventually("the idle tunnel closes", || tunnels.open_tunnels() == 0).await;
    // A session on a fresh tunnel takes sid 1; a second on the same tunnel sid 2.
    let a = dial(&env, &relay.url(), &node.node_id, &opts)
        .await
        .expect("tunnel session");
    let b = dial(&env, &relay.url(), &node.node_id, &opts)
        .await
        .expect("tunnel session");
    assert_eq!((a.sid(), b.sid()), (Some(1), Some(2)));
    // The wall clock ran ahead of the monotonic one (the device slept): the next session takes a fresh tunnel.
    clock.advance_wall(TUNNEL_SLEEP_GAP + Duration::from_millis(1));
    let fresh = dial(&env, &relay.url(), &node.node_id, &opts)
        .await
        .expect("fresh tunnel");
    assert_eq!(fresh.sid(), Some(1), "a new tunnel");
    // The retired tunnel keeps carrying its sessions, and the fresh one carries its own: each sends a first message, and
    // the node's sessions (in whatever order the relay opened them, the earlier closed one included) are read together.
    a.send(&first_message(b"old"))
        .await
        .expect("the retired tunnel still carries a");
    b.send(&first_message(b"two"))
        .await
        .expect("the retired tunnel still carries b");
    fresh
        .send(&first_message(b"new"))
        .await
        .expect("the fresh tunnel carries its session");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let up = node.uplink.clone();
    let reading = tokio::spawn(async move {
        while let Some(s) = up.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                if let Ok(m) = s.recv().await {
                    let _ = tx.send(m);
                }
            });
        }
    });
    let mut want: std::collections::HashSet<Vec<u8>> = [
        first_message(b"old"),
        first_message(b"two"),
        first_message(b"new"),
    ]
    .into_iter()
    .collect();
    let all = tokio::time::timeout(Duration::from_secs(10), async {
        while !want.is_empty() {
            match rx.recv().await {
                Some(m) => {
                    want.remove(&m);
                }
                None => return,
            }
        }
    })
    .await;
    reading.abort();
    assert!(
        all.is_ok() && want.is_empty(),
        "every session's first message reached the node; missing {want:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uplink_renews_its_entitlement_in_band_once_the_relay_offers_it() {
    use goat2_pen_net::uplink::AuthRefreshError;
    let (offer, offer_rx) = oneshot::channel();
    let (url, mut events) = fake_relay(vec![Script::Renew { offer: offer_rx }]).await;
    let clock = ManualClock::new();
    let (mut node, _logs) = logged_uplink(&url, clock.clone(), 1000);
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
    // Before the relay's offer nothing is sent: the caller renews by replacing the socket.
    assert!(!node.uplink.auth_refresh_offered());
    assert_eq!(
        node.uplink.refresh_auth("good").await,
        Err(AuthRefreshError::Unsupported)
    );
    assert_eq!(
        node.uplink.refresh_auth("a:b").await,
        Err(AuthRefreshError::BadToken)
    );
    let _ = offer.send(());
    assert_eq!(events.recv().await, Some("offered"));
    eventually("the offer is seen", || node.uplink.auth_refresh_offered()).await;
    assert_eq!(node.uplink.refresh_auth(" good ").await, Ok(()));
    assert_eq!(
        node.uplink.refresh_auth("stale").await,
        Err(AuthRefreshError::Refused("expired".into()))
    );
    // The socket keeps running on its token.
    assert!(node.states.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_control_frames_before_the_challenge_do_not_end_the_authentication() {
    let (url, mut events) = fake_relay(vec![Script::PingFirst]).await;
    let clock = ManualClock::new();
    let (mut node, _logs) = logged_uplink(&url, clock.clone(), 1000);
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_keepalive_takes_only_the_pong_of_its_own_ping() {
    let clock = ManualClock::new();
    let (s, accept, _life) = direct(&clock);
    let url = serve(&s).await;
    let node_id = identity(50).node_id();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{url}/v1/client/{node_id}"))
        .await
        .expect("ws");
    ws.send(Message::binary(b"\x01hi".to_vec()))
        .await
        .expect("first");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"answer").await.expect("answer");
    // A pong nobody asked for, sent before the ping: it answers nothing. Each pong below is followed by a data message,
    // and the session reads that message before the clock moves, so the server has read the pong first.
    ws.send(Message::Pong(b"stale".to_vec().into()))
        .await
        .expect("stale pong");
    ws.send(Message::binary(b"after-stale".to_vec()))
        .await
        .expect("data");
    assert_eq!(recv(&session).await.expect("data"), b"after-stale");
    eventually("the keepalive waits", || {
        clock.next_sleep() == Some(DIRECT_PING_INTERVAL)
    })
    .await;
    clock.advance(DIRECT_PING_INTERVAL);
    eventually("the liveness tick starts", || {
        clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
    })
    .await;
    // A pong with another payload answers nothing either; the client never reads, so it never sends the real one.
    ws.send(Message::Pong(b"pen-999".to_vec().into()))
        .await
        .expect("wrong pong");
    ws.send(Message::binary(b"after-wrong".to_vec()))
        .await
        .expect("data");
    assert_eq!(recv(&session).await.expect("data"), b"after-wrong");
    let ticks = (DIRECT_PONG_TIMEOUT.as_millis() / DIRECT_LIVENESS_TICK.as_millis()) as usize;
    for _ in 0..ticks {
        eventually("the liveness tick arms", || {
            clock.next_sleep() == Some(DIRECT_LIVENESS_TICK)
        })
        .await;
        clock.advance(DIRECT_LIVENESS_TICK);
    }
    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::TIMEOUT))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_close_to_a_silent_client_gives_its_connection_back_within_2_s_and_wait_returns() {
    let clock = ManualClock::new();
    let (s, accept, life) = direct(&clock);
    let url = serve(&s).await;
    let node_id = identity(50).node_id();
    // A client that never reads again: it never answers the close.
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{url}/v1/client/{node_id}"))
        .await
        .expect("ws");
    ws.send(Message::binary(b"\x01hi".to_vec()))
        .await
        .expect("first");
    let session = tokio::time::timeout(Duration::from_secs(10), accept.accept())
        .await
        .expect("handoff")
        .expect("conn");
    assert_eq!(recv(&session).await.expect("hi"), b"\x01hi");
    session.send(b"answer").await.expect("answer");
    assert_eq!(s.connections(), 1);
    session.close(close_code::NOT_ADMITTED).await;
    assert_eq!(s.counts(), (0, 0), "the slot is given back at once");
    eventually("the close waits for the peer", || {
        clock.next_sleep() == Some(DIRECT_CLOSE_WAIT)
    })
    .await;
    clock.advance(DIRECT_CLOSE_WAIT);
    eventually("the connection is cut", || s.connections() == 0).await;
    life.cancel();
    tokio::time::timeout(Duration::from_secs(10), s.wait())
        .await
        .expect("wait returns once every socket ended");
    drop(ws);
}

/// A relay with a v2 tunnel that answers ping with pong and sends an OPEN back on every tunnel OPEN (a protocol error);
/// it reports the close code the client ends the tunnel with.
async fn tunnel_relay_sending_open() -> (String, mpsc::UnboundedReceiver<u16>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
                while let Some(Ok(m)) = ws.next().await {
                    match m {
                        Message::Text(t) if t.as_str() == "ping" => {
                            let _ = ws.send(Message::text("pong")).await;
                        }
                        Message::Binary(b) if b.first() == Some(&1) && b.len() == 5 => {
                            let _ = ws.send(Message::binary(b.to_vec())).await;
                        }
                        Message::Close(Some(f)) => {
                            let _ = tx.send(u16::from(f.code));
                            return;
                        }
                        _ => {}
                    }
                }
            });
        }
    });
    (url, rx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tunnel_that_receives_an_open_ends_4402_and_the_relay_sees_the_close() {
    let (url, mut closes) = tunnel_relay_sending_open().await;
    let env = NetEnv::system();
    let tunnels = Tunnels::new(env.clone(), TunnelOptions::default());
    let opts = DialOptions {
        tunnels: Some(tunnels.clone()),
        ..DialOptions::default()
    };
    let node = identity(70).node_id();
    let first = dial(&env, &url, &node, &opts)
        .await
        .expect("a socket while the probe runs");
    eventually("the probe finds the tunnel", || tunnels.supported(&url)).await;
    let s = dial(&env, &url, &node, &opts)
        .await
        .expect("a tunnel session");
    assert_eq!(s.sid(), Some(1));
    assert_eq!(
        recv(&s).await,
        Err(LinkError::closed(close_code::RELAY_PROTOCOL))
    );
    let code = tokio::time::timeout(Duration::from_secs(10), closes.recv())
        .await
        .expect("a close")
        .expect("code");
    assert_eq!(
        code,
        close_code::RELAY_PROTOCOL,
        "the 4402 reached the relay before the socket went"
    );
    drop(first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uplink_permanent_http_404_and_410_back_off_to_30_minutes_and_redial_wakes_immediately() {
    let (_hold_tx, hold_rx) = oneshot::channel();
    let script = vec![
        Script::HttpStatus(404),
        Script::HttpStatus(404),
        Script::HttpStatus(410),
        Script::HttpStatus(404),
        Script::HttpStatus(404),
        Script::HttpStatus(404),
        Script::HttpStatus(404),
        Script::HttpStatus(404),
        // Manual redial interrupts the 30-minute backoff and recovers immediately.
        Script::Auth {
            hold: hold_rx,
            pongs: true,
        },
    ];
    let (url, mut events) = fake_relay(script).await;
    let clock = ManualClock::new();
    let (mut node, mut logs) = logged_uplink(&url, clock.clone(), 1000);

    // 30s -> 60s -> 120s -> 240s -> 480s -> 960s -> 1800s -> 1800s (at top of jitter).
    let steps = [
        ("http-404", 30u64),
        ("http-404", 60),
        ("http-410", 120),
        ("http-404", 240),
        ("http-404", 480),
        ("http-404", 960),
        ("http-404", 1800),
    ];
    for (ev, secs) in steps {
        assert_eq!(events.recv().await, Some(ev));
        let delay = next_delay(&mut logs).await;
        assert_eq!(delay, format!("{:?}", Duration::from_secs(secs)));
        assert!(events.try_recv().is_err());
        fire(&clock, Duration::from_secs(secs)).await;
    }

    // Eighth failure stays clamped at 30 minutes (1800s), and redial() wakes it immediately
    // without advancing the clock.
    assert_eq!(events.recv().await, Some("http-404"));
    assert_eq!(
        next_delay(&mut logs).await,
        format!("{:?}", PERMANENT_HTTP_MAX_BACKOFF)
    );
    tokio::time::timeout(
        Duration::from_secs(10),
        clock.wait_for_next_sleep(PERMANENT_HTTP_MAX_BACKOFF),
    )
    .await
    .expect("waiting on permanent 30-minute backoff");

    node.uplink.redial();
    assert_eq!(events.recv().await, Some("authed"));
    node.wait_up().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uplink_transient_http_503_keeps_fast_500ms_to_30s_backoff() {
    let script = vec![Script::HttpStatus(503), Script::HttpStatus(503)];
    let (url, mut events) = fake_relay(script).await;
    let clock = ManualClock::new();
    let (_node, mut logs) = logged_uplink(&url, clock.clone(), 1000);

    assert_eq!(events.recv().await, Some("http-503"));
    assert_eq!(next_delay(&mut logs).await, "500ms");
    fire(&clock, Duration::from_millis(500)).await;

    assert_eq!(events.recv().await, Some("http-503"));
    assert_eq!(next_delay(&mut logs).await, "1s");
}
