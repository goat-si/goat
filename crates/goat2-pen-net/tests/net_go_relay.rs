//! P1-D gate against a real `goat2-pen-rust relay serve --plain` child: uplink authentication and 4403, replacement
//! 4409 (strict and with the 4409 backoff on the injected clock), acks over 10 MiB each way with no 4402, the 1 MiB
//! cap (1009), the pending first-message limit, v2 tunnels on and off with the socket fallback, and the dial race past
//! an offline relay.
#![cfg(unix)]

mod common;

use common::{Node, PenRelay, eventually, first_message, identity, recv};
use goat2_pen_net::clock::{ManualClock, fixed_jitter};
use goat2_pen_net::conn::{BoxConn, LinkError, close_code};
use goat2_pen_net::limits::{MAX_MESSAGE, MAX_QUEUED};
use goat2_pen_net::socket::{DialOptions, NetEnv, Racer, dial};
use goat2_pen_net::splice::splice;
use goat2_pen_net::tunnels::{TunnelOptions, Tunnels};
use goat2_pen_net::uplink::{UplinkError, UplinkOptions};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A session the node has answered: the client sent its first message and the node replied.
async fn answered(
    node: &Node,
    env: &NetEnv,
    relay: &str,
    opts: &DialOptions,
) -> (BoxConn, BoxConn) {
    let client = dial(env, relay, &node.node_id, opts)
        .await
        .expect("client dial");
    client
        .send(&first_message(b"hello"))
        .await
        .expect("first message");
    let session = node.accept().await;
    assert_eq!(
        recv(&session).await.expect("first message at the node"),
        first_message(b"hello")
    );
    session.send(b"answer").await.expect("node answers");
    assert_eq!(
        recv(&client).await.expect("answer at the client"),
        b"answer"
    );
    (client, session)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_uplink_authenticates_and_sessions_carry_messages_and_close_codes_both_ways() {
    let relay = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut node = Node::start(
        &relay.url(),
        identity(1),
        env.clone(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    let (client, session) = answered(&node, &env, &relay.url(), &DialOptions::default()).await;
    assert_eq!(session.relay().as_deref(), Some(relay.url().as_str()));
    assert!(session.sid().is_some());
    client.send(b"more").await.expect("client send");
    assert_eq!(recv(&session).await.expect("more"), b"more");
    // The node's close reaches the client with its code.
    session.close(close_code::NOT_ADMITTED).await;
    assert_eq!(
        recv(&client).await,
        Err(LinkError::closed(close_code::NOT_ADMITTED))
    );
    // The client's close reaches the node with its code.
    let (client, session) = answered(&node, &env, &relay.url(), &DialOptions::default()).await;
    client.close(close_code::NORMAL).await;
    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::NORMAL))
    );
    // A client to a node that has no uplink here is closed 4404.
    let other = identity(2).node_id();
    let c = dial(&env, &relay.url(), &other, &DialOptions::default())
        .await
        .expect("dial");
    let _ = c.send(&first_message(b"x")).await;
    assert_eq!(recv(&c).await, Err(LinkError::closed(close_code::OFFLINE)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_that_refuses_the_answer_closes_the_uplink_4403_and_the_node_asks_for_a_fresh_entitlement()
 {
    // The relay expects uplinks to sign another origin: the Rust uplink's answer is refused with 4403.
    let relay = PenRelay::spawn(&["--public-origin", "wss://other.example"]);
    let rejected = Arc::new(Mutex::new(Vec::new()));
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let (r2, l2) = (rejected.clone(), logs.clone());
    let opts = UplinkOptions {
        // The relay answers 421 to a request for another host; this one names the public host, so the upgrade passes
        // and the signed origin (the URL dialed) is what the relay refuses.
        headers: Some(Arc::new(|| {
            vec![("Host".to_owned(), "other.example".to_owned())]
        })),
        on_auth_rejected: Some(Arc::new(move |s| r2.lock().expect("rejected").push(s))),
        logf: Some(Arc::new(move |l| {
            l2.lock().expect("logs").push(l.to_owned())
        })),
        ..UplinkOptions::default()
    };
    let mut node = Node::start(&relay.url(), identity(3), NetEnv::system(), opts);
    // The relay closes after the answer; the socket was up (true) and drops (false).
    assert!(node.next_state().await);
    assert!(!node.next_state().await);
    eventually("the 4403 is logged", || {
        logs.lock()
            .expect("logs")
            .iter()
            .any(|l| l.contains("uplink closed 4403"))
    })
    .await;
    assert_eq!(rejected.lock().expect("rejected").first(), Some(&403));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_newer_uplink_replaces_the_older_one_4409_and_the_strict_one_stops() {
    let relay = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut old = Node::start(
        &relay.url(),
        identity(4),
        env.clone(),
        UplinkOptions::default(),
    );
    old.wait_authed().await;
    let mut newer = Node::start(
        &relay.url(),
        identity(4),
        env.clone(),
        UplinkOptions::default(),
    );
    newer.wait_authed().await;
    assert_eq!(old.ended().await, UplinkError::Replaced);
    // Sessions now reach the newer uplink.
    let (_c, s) = answered(&newer, &env, &relay.url(), &DialOptions::default()).await;
    assert!(s.sid().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replaced_uplink_waits_its_4409_step_on_the_clock_and_takes_over_again() {
    let relay = PenRelay::spawn(&[]);
    let clock = ManualClock::new();
    // The top of the jitter window: the first wait is the whole 10 s step.
    let env = NetEnv::system()
        .with_clock(clock.clone())
        .with_jitter(fixed_jitter(1000));
    let waits = Arc::new(Mutex::new(Vec::new()));
    let w2 = waits.clone();
    let opts = UplinkOptions {
        replaced_backoff: Duration::from_secs(10),
        replaced_max_backoff: Duration::from_secs(60),
        on_replaced: Some(Arc::new(move |d| w2.lock().expect("waits").push(d))),
        ..UplinkOptions::default()
    };
    let mut a = Node::start(&relay.url(), identity(5), env.clone(), opts);
    a.wait_authed().await;
    let mut b = Node::start(
        &relay.url(),
        identity(5),
        env.clone(),
        UplinkOptions::default(),
    );
    b.wait_authed().await;
    assert!(!a.next_state().await, "a lost its socket to b");
    eventually("a reports its 4409 wait", || {
        !waits.lock().expect("waits").is_empty()
    })
    .await;
    assert_eq!(waits.lock().expect("waits")[0], Duration::from_secs(10));
    // a waits on the injected clock: its 10 s step is the earliest timer, and nothing redials until it passes.
    eventually("a sleeps its step", || {
        clock.next_sleep() == Some(Duration::from_secs(10))
    })
    .await;
    clock.advance(Duration::from_secs(9));
    assert!(
        a.states.try_recv().is_err(),
        "a stays down before its step ends"
    );
    clock.advance(Duration::from_secs(1));
    a.wait_authed().await;
    assert_eq!(b.ended().await, UplinkError::Replaced);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_mib_cross_the_relay_each_way_with_acks_and_no_4402() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let relay = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut node = Node::start(
        &relay.url(),
        identity(6),
        env.clone(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    let (client, session) = answered(&node, &env, &relay.url(), &DialOptions::default()).await;
    client.set_queue_limit(MAX_QUEUED);
    session.set_queue_limit(MAX_QUEUED);
    // Streams run over the session as they do in production: the splice's credit window (512 KiB) paces each sender,
    // and every byte the relay sends is acked. A wrong ack ends the socket 4402; missing acks end it 4408.
    const TOTAL: usize = 10 << 20;
    let data: Vec<u8> = (0..TOTAL).map(|i| (i % 251) as u8).collect();
    let spliced = |link: BoxConn| {
        let (app, net) = tokio::io::duplex(64 << 10);
        let (r, w) = tokio::io::split(net);
        let task = tokio::spawn(async move { splice(&link, r, w, true).await });
        (app, task)
    };
    let (app_c, task_c) = spliced(client);
    let (app_s, task_s) = spliced(session);
    let run = |mut app: tokio::io::DuplexStream, data: Vec<u8>| async move {
        let (mut r, mut w) = tokio::io::split(&mut app);
        let send = async {
            w.write_all(&data).await.expect("write");
            w.shutdown().await.expect("shutdown");
        };
        let mut got = Vec::new();
        let recv = async { r.read_to_end(&mut got).await.expect("read") };
        tokio::join!(send, recv);
        got
    };
    let both = async { tokio::join!(run(app_c, data.clone()), run(app_s, data.clone())) };
    let (got_s, got_c) = tokio::time::timeout(Duration::from_secs(60), both)
        .await
        .expect("10 MiB each way within 60 s");
    assert!(
        got_s == data && got_c == data,
        "10 MiB arrive intact each way"
    );
    assert_eq!(
        task_c.await.expect("join"),
        Ok(()),
        "the client's splice ended cleanly"
    );
    assert_eq!(
        task_s.await.expect("join"),
        Ok(()),
        "the node's splice ended cleanly"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_message_over_one_mib_is_closed_1009() {
    let relay = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut node = Node::start(
        &relay.url(),
        identity(7),
        env.clone(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    let (client, session) = answered(&node, &env, &relay.url(), &DialOptions::default()).await;
    client
        .send(&vec![1u8; MAX_MESSAGE])
        .await
        .expect("exactly 1 MiB is allowed");
    session.set_queue_limit(MAX_QUEUED);
    assert_eq!(
        recv(&session).await.expect("1 MiB at the node").len(),
        MAX_MESSAGE
    );
    let _ = client.send(&vec![1u8; MAX_MESSAGE + 1]).await;
    assert_eq!(
        recv(&client).await,
        Err(LinkError::closed(close_code::MESSAGE_TOO_BIG))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn before_the_node_answers_a_client_may_send_one_message_of_at_most_4096_bytes() {
    let relay = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut node = Node::start(
        &relay.url(),
        identity(8),
        env.clone(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    // A second message before the answer ends the session 4408.
    let c = dial(&env, &relay.url(), &node.node_id, &DialOptions::default())
        .await
        .expect("dial");
    c.send(&first_message(b"one")).await.expect("first");
    let s = node.accept().await;
    assert_eq!(recv(&s).await.expect("first"), first_message(b"one"));
    let _ = c.send(&first_message(b"two")).await;
    assert_eq!(recv(&c).await, Err(LinkError::closed(close_code::TIMEOUT)));
    // A first message past 4096 bytes ends the session 4408 too.
    let c = dial(&env, &relay.url(), &node.node_id, &DialOptions::default())
        .await
        .expect("dial");
    let mut big = first_message(b"");
    big.resize(4097, 0);
    let _ = c.send(&big).await;
    assert_eq!(recv(&c).await, Err(LinkError::closed(close_code::TIMEOUT)));
    // Exactly 4096 bytes is a first message.
    let c = dial(&env, &relay.url(), &node.node_id, &DialOptions::default())
        .await
        .expect("dial");
    big.truncate(4096);
    c.send(&big).await.expect("4096 bytes");
    let mut s = node.accept().await;
    let mut m = recv(&s).await;
    if m.is_err() {
        // The two refused sessions may still be queued as OPENs: take the next one.
        s = node.accept().await;
        m = recv(&s).await;
    }
    assert_eq!(m.expect("4096-byte first message").len(), 4096);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v2_tunnels_carry_sessions_on_one_socket_once_probed_and_fall_back_to_sockets_where_off() {
    for v2 in [true, false] {
        let relay = if v2 {
            PenRelay::spawn(&["--enable-v2-tunnel"])
        } else {
            PenRelay::spawn(&[])
        };
        let env = NetEnv::system();
        let mut node = Node::start(
            &relay.url(),
            identity(9),
            env.clone(),
            UplinkOptions::default(),
        );
        node.wait_authed().await;
        let tunnels = Tunnels::new(env.clone(), TunnelOptions::default());
        let opts = DialOptions {
            tunnels: Some(tunnels.clone()),
            ..DialOptions::default()
        };
        // The first dial does not wait for the probe: it takes a socket of its own.
        let (c, _s) = answered(&node, &env, &relay.url(), &opts).await;
        assert_eq!(c.sid(), None, "the first session is a socket");
        if v2 {
            eventually("the probe finds the tunnel", || {
                tunnels.supported(&relay.url())
            })
            .await;
            let mut sessions = Vec::new();
            for i in 0..3u8 {
                let (c, s) = answered(&node, &env, &relay.url(), &opts).await;
                assert!(c.sid().is_some(), "session {i} rides the tunnel");
                sessions.push((c, s));
            }
            assert_eq!(
                tunnels.open_tunnels(),
                1,
                "one tunnel carries every session"
            );
            // Each session closes alone; the others keep running.
            sessions[0].0.close(close_code::NORMAL).await;
            assert_eq!(
                recv(&sessions[0].1).await,
                Err(LinkError::closed(close_code::NORMAL))
            );
            sessions[1].0.send(b"still").await.expect("send");
            assert_eq!(recv(&sessions[1].1).await.expect("still"), b"still");
            sessions[2].1.close(close_code::NOT_ADMITTED).await;
            assert_eq!(
                recv(&sessions[2].0).await,
                Err(LinkError::closed(close_code::NOT_ADMITTED))
            );
        } else {
            // The relay answers the probe 404: once the probe is over, the relay is marked for an hour (a refusal, not an
            // unreachable relay, which is retried after a ping interval) and sessions keep their own sockets.
            eventually("the probe is refused", || {
                let st = tunnels.support(&relay.url());
                !st.probing && st.retry_in.is_some()
            })
            .await;
            let st = tunnels.support(&relay.url());
            assert!(!st.supported);
            assert!(
                st.retry_in.is_some_and(|d| d > Duration::from_secs(3500)),
                "{st:?}"
            );
            let (c, _s) = answered(&node, &env, &relay.url(), &opts).await;
            assert_eq!(c.sid(), None);
            assert_eq!(tunnels.open_tunnels(), 0);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_dial_race_wins_on_the_relay_that_answers_and_closes_the_offline_one_4404() {
    let up = PenRelay::spawn(&[]);
    let empty = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut node = Node::start(
        &up.url(),
        identity(10),
        env.clone(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    let events = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let e2 = events.clone();
    let racer = Racer {
        trace: Some(Arc::new(move |ev: &str, relay: &str, _| {
            e2.lock()
                .expect("events")
                .push((ev.to_owned(), relay.to_owned()))
        })),
        ..Racer::default()
    };
    let (c, won) = racer
        .dial(
            &env,
            &[empty.url(), up.url()],
            &node.node_id,
            &DialOptions::default(),
        )
        .await
        .expect("race");
    assert_eq!(won, up.url());
    c.send(&first_message(b"race")).await.expect("send");
    let s = node.accept().await;
    assert_eq!(recv(&s).await.expect("race"), first_message(b"race"));
    let ev = events.lock().expect("events").clone();
    assert!(ev.contains(&("winner".to_owned(), up.url())), "{ev:?}");
    // With the node offline everywhere, the race reports 4404.
    let err = Racer::default()
        .dial(
            &env,
            &[empty.url()],
            &identity(11).node_id(),
            &DialOptions::default(),
        )
        .await
        .err();
    assert_eq!(err.map(|e| e.code()), Some(close_code::OFFLINE));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropping_a_running_uplink_fails_its_sessions_4404_and_reports_it_down() {
    let relay = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    let mut node = Node::start(
        &relay.url(),
        identity(12),
        env.clone(),
        UplinkOptions::default(),
    );
    node.wait_authed().await;
    let (client, session) = answered(&node, &env, &relay.url(), &DialOptions::default()).await;
    // The run future is dropped mid-socket (its task aborted), as a daemon slot that is cancelled by drop.
    node.ended.take().expect("run").abort();
    assert!(!node.next_state().await, "the uplink reports down");
    assert_eq!(
        recv(&session).await,
        Err(LinkError::closed(close_code::OFFLINE))
    );
    assert!(!node.uplink.auth_refresh_offered());
    // The relay saw the socket go: the client's session ends too.
    assert!(recv(&client).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_dial_race_closes_a_connected_loser_1000_and_settles_with_it() {
    let a = PenRelay::spawn(&[]);
    let b = PenRelay::spawn(&[]);
    let env = NetEnv::system();
    // The node is up on both relays.
    let mut on_a = Node::start(
        &a.url(),
        identity(13),
        env.clone(),
        UplinkOptions::default(),
    );
    let mut on_b = Node::start(
        &b.url(),
        identity(13),
        env.clone(),
        UplinkOptions::default(),
    );
    on_a.wait_authed().await;
    on_b.wait_authed().await;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    let racer = Racer {
        settled: Some(Arc::new(move |closed| {
            if let Some(tx) = tx.lock().expect("settled").take() {
                let _ = tx.send(closed);
            }
        })),
        ..Racer::default()
    };
    let (_c, won) = racer
        .dial(
            &env,
            &[a.url(), b.url()],
            &on_a.node_id,
            &DialOptions::default(),
        )
        .await
        .expect("race");
    let closed = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .expect("the race settles")
        .expect("settled");
    let loser = if won == a.url() { b.url() } else { a.url() };
    assert_eq!(
        closed,
        vec![loser.clone()],
        "the loser connected and was closed"
    );
    // The node's session on the losing relay ends with the client's 1000.
    let losing_node = if won == a.url() { &on_b } else { &on_a };
    let s = losing_node.accept().await;
    assert_eq!(recv(&s).await, Err(LinkError::closed(close_code::NORMAL)));
}
